mod ota;
use clock_app::{
    App, captive, http,
    storage::{PARTITION_SIZE, Storage, Store},
    weather,
};
use embedded_io_async::{ErrorKind, ErrorType, Read, Write};
use std::{
    env,
    fs::{File, OpenOptions},
    io::{self, Read as _, Seek, SeekFrom, Write as _},
    path::Path,
    sync::{Arc, Mutex},
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::Semaphore,
    time::{Duration, timeout},
};

type Shared = Arc<Mutex<App>>;
struct FileStorage(File);
impl FileStorage {
    fn open(path: &Path) -> io::Result<Self> {
        let existed = path.exists();
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)?;
        if !existed {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            }
            file.set_len(PARTITION_SIZE as u64)?;
            file.sync_all()?;
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                File::open(parent)?.sync_all()?;
            }
        }
        if file.metadata()?.len() != PARTITION_SIZE as u64 {
            return Err(io::Error::other(
                "settings file has an unexpected size; refusing to overwrite",
            ));
        }
        Ok(Self(file))
    }
}
impl Storage for FileStorage {
    type Error = io::Error;
    fn read(&mut self, offset: u32, b: &mut [u8]) -> io::Result<()> {
        self.0.seek(SeekFrom::Start(offset as u64))?;
        self.0.read_exact(b)
    }
    fn erase(&mut self, from: u32, to: u32) -> io::Result<()> {
        self.0.seek(SeekFrom::Start(from as u64))?;
        self.0.write_all(&vec![0xff; (to - from) as usize])?;
        self.0.sync_all()
    }
    fn write(&mut self, offset: u32, b: &[u8]) -> io::Result<()> {
        self.0.seek(SeekFrom::Start(offset as u64))?;
        self.0.write_all(b)?;
        self.0.sync_all()
    }
}
struct Socket(TcpStream);
impl ErrorType for Socket {
    type Error = ErrorKind;
}
impl Read for Socket {
    async fn read(&mut self, b: &mut [u8]) -> Result<usize, ErrorKind> {
        tokio::io::AsyncReadExt::read(&mut self.0, b)
            .await
            .map_err(|_| ErrorKind::Other)
    }
}
impl Write for Socket {
    async fn write(&mut self, b: &[u8]) -> Result<usize, ErrorKind> {
        tokio::io::AsyncWriteExt::write(&mut self.0, b)
            .await
            .map_err(|_| ErrorKind::Other)
    }
    async fn flush(&mut self) -> Result<(), ErrorKind> {
        tokio::io::AsyncWriteExt::flush(&mut self.0)
            .await
            .map_err(|_| ErrorKind::Other)
    }
}
fn wall_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

async fn connection(
    stream: TcpStream,
    shared: Shared,
    events: Arc<Semaphore>,
    update: Arc<Mutex<ota::Native>>,
    setup_ap: bool,
) {
    let mut io = Socket(stream);
    let mut buffer = [0u8; http::RESPONSE_LIMIT];
    let req = match timeout(Duration::from_secs(3), http::read_request(&mut io)).await {
        Ok(Ok(req)) => req,
        Ok(Err(error)) if http::malformed_request(error) => {
            let response = http::error(error, &mut buffer, 400);
            let _ = timeout(
                Duration::from_secs(2),
                http::write_response(&mut io, &response),
            )
            .await;
            return;
        }
        _ => return,
    };
    let stream = http::Stream::for_path(&req.path);
    let stream_permit = if stream.is_some() {
        match events.try_acquire_owned() {
            Ok(p) => Some(p),
            Err(_) => {
                let response = http::error("live stream capacity reached", &mut buffer, 503);
                let _ = http::write_response(&mut io, &response).await;
                return;
            }
        }
    } else {
        None
    };
    let response = {
        let mut app = shared.lock().unwrap();
        if req.path.starts_with("/api/ota/") || req.path == "/api/reboot" {
            update.lock().unwrap().route(&req, app.now_ms, &mut buffer)
        } else if setup_ap {
            http::route_ap(&mut app, &req, true, &mut buffer)
        } else {
            http::route(&mut app, &req, true, &mut buffer)
        }
    };
    if !matches!(
        timeout(
            Duration::from_secs(3),
            http::write_response(&mut io, &response)
        )
        .await,
        Ok(Ok(()))
    ) {
        return;
    }
    let Some(stream) = stream.filter(|_| response.events) else {
        return;
    };
    let _permit = stream_permit;
    let mut cursor = http::EventCursor::new(stream);
    loop {
        let n = cursor.next(&shared.lock().unwrap(), true, &mut buffer);
        if let Some(n) = n
            && !matches!(
                timeout(Duration::from_secs(2), io.write_all(&buffer[..n])).await,
                Ok(Ok(()))
            )
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = env::var("NIXIE_CONFIG").unwrap_or_else(|_| "nixie-rust.conf".into());
    let (store, settings) = Store::open(FileStorage::open(Path::new(&path))?)?;
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.set(Instant::now()).ok();
    static LOGGER: clock_app::debug::Logger = clock_app::debug::Logger {
        output: |line| eprintln!("{}", line),
        now: || START.get().unwrap().elapsed().as_millis() as u64,
    };
    clock_app::debug::init(&LOGGER);
    let update = Arc::new(Mutex::new(ota::Native::new()));
    let mut app = App::new(settings.unwrap_or_default(), store.version);
    app.health.connected = true;
    app.health.join = clock_app::Join::Joined;
    app.health.ip = display_core::text("127.0.0.1");
    app.health.time_synced = true;
    app.health.last_sync = wall_ms() / 1000;
    app.health.syncs = 1;
    app.tick(wall_ms(), 0);
    let shared = Arc::new(Mutex::new(app));
    let start = Instant::now();
    let app = shared.clone();
    let trace = if let Ok(path) = env::var("NIXIE_RECORD") {
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        let (send, receive) = std::sync::mpsc::sync_channel::<(u64, display_core::Plan)>(32);
        std::thread::spawn(move || {
            while let Ok((uptime_ms, plan)) = receive.recv() {
                let value =
                    serde_json::json!({"uptime_ms":uptime_ms,"phases":plan.phases,"len":plan.len});
                if writeln!(file, "{value}").is_err() {
                    break;
                }
            }
        });
        Some(send)
    } else {
        None
    };
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_millis(20));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut old = None;
        loop {
            timer.tick().await;
            let plan = {
                let mut app = app.lock().unwrap();
                app.tick(wall_ms(), start.elapsed().as_millis() as u64);
                app.plan
            };
            if old != Some(plan) {
                if let Some(send) = &trace {
                    let _ = send.try_send((start.elapsed().as_millis() as u64, plan));
                }
                old = Some(plan);
            }
        }
    });
    let app = shared.clone();
    std::thread::spawn(move || {
        let mut store = store;
        loop {
            let pending = app.lock().unwrap().pending.clone();
            if let Some((version, settings)) = pending {
                let result = store.save(version, &settings);
                if let Err(error) = result {
                    log::error!("Configuration save failed: {error}");
                }
                app.lock().unwrap().saved(version, result.is_ok());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    let app = shared.clone();
    let fixture = env::var("NIXIE_WEATHER_FIXTURE").ok();
    let offline = env::var("NIXIE_WEATHER").is_ok_and(|s| s == "off");
    std::thread::spawn(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(15)))
            .build()
            .into();
        loop {
            let job = app.lock().unwrap().weather_job().filter(|_| !offline);
            if let Some((config, _)) = job {
                let result = (|| -> Result<Vec<u8>, String> {
                    if let Some(path) = fixture.as_ref() {
                        let mut file = File::open(path).map_err(|e| e.to_string())?;
                        let mut bytes = Vec::new();
                        std::io::Read::by_ref(&mut file)
                            .take(weather::BODY_LIMIT as u64 + 1)
                            .read_to_end(&mut bytes)
                            .map_err(|e| e.to_string())?;
                        return Ok(bytes);
                    }
                    let url = format!("https://{}{}", weather::HOST, weather::path(&config));
                    let mut response = agent
                        .get(&url)
                        .header("User-Agent", "nixiesp12/0.1")
                        .call()
                        .map_err(|e| format!("weather fetch failed: {e}"))?;
                    response
                        .body_mut()
                        .with_config()
                        .limit(weather::BODY_LIMIT as u64)
                        .read_to_vec()
                        .map_err(|e| format!("weather fetch failed: {e}"))
                })();
                let mut app = app.lock().unwrap();
                let jitter = (app.now_ms % 30000) as u32;
                app.weather_result(&config, result.as_deref().map_err(String::as_str), jitter);
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    });
    let port = env::var("NIXIE_PORT")
        .unwrap_or_else(|_| "8080".into())
        .parse::<u16>()?;
    // Loopback by default; a container sets 0.0.0.0 so its published port reaches it.
    let bind = env::var("NIXIE_BIND").unwrap_or_else(|_| "127.0.0.1".into());
    let setup_ap = env::var("NIXIE_SETUP_AP").as_deref() == Ok("1");
    if setup_ap {
        let dns_port = env::var("NIXIE_DNS_PORT")
            .unwrap_or_else(|_| "5353".into())
            .parse::<u16>()?;
        let dns = tokio::net::UdpSocket::bind((bind.as_str(), dns_port)).await?;
        tokio::spawn(async move {
            let mut query = [0; captive::DNS_LIMIT];
            let mut response = [0; captive::DNS_LIMIT];
            loop {
                let Ok((size, peer)) = dns.recv_from(&mut query).await else {
                    continue;
                };
                if let Some(size) = captive::dns_response(&query[..size], &mut response) {
                    let _ = dns.send_to(&response[..size], peer).await;
                }
            }
        });
    }
    let listener = TcpListener::bind((bind.as_str(), port)).await?;
    log::info!("Nixie Rust: http://{bind}:{port} (settings: {path})");
    let clients = Arc::new(Semaphore::new(16));
    let events = Arc::new(Semaphore::new(2));
    loop {
        tokio::select! {
            result=listener.accept()=>{let (stream,_)=result?;let Ok(permit)=clients.clone().try_acquire_owned() else {drop(stream);continue;};let app=shared.clone();let events=events.clone();let update=update.clone();tokio::spawn(async move{let _permit=permit;connection(stream,app,events,update,setup_ap).await;});},
            _=tokio::signal::ctrl_c()=>break,
        }
    }
    Ok(())
}
