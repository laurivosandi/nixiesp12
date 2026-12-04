use crate::{APP, CLOCK, now_ms};
use clock_app::{
    Credentials,
    captive::{self, ADDRESS},
    http,
};
use embassy_executor::Spawner;
use embassy_net::{
    Config, IpEndpoint, Ipv4Address, Ipv4Cidr, Runner, Stack, StackResources, StaticConfigV4,
    dns::DnsQueryType,
    tcp::TcpSocket,
    udp::{PacketMetadata, UdpSocket},
};
use embassy_time::{Duration, Timer, with_timeout};
use embedded_io_async::Write;
use esp_radio::wifi::{
    AuthenticationMethod, Interface, PowerSaveMode, WifiController, ap::AccessPointConfig,
    sta::StationConfig,
};
use portable_atomic::{AtomicUsize, Ordering};
use static_cell::StaticCell;

static STA_EVENTS: AtomicUsize = AtomicUsize::new(0);
static AP_EVENTS: AtomicUsize = AtomicUsize::new(0);
pub async fn start(spawner: Spawner, device: esp_hal::peripherals::WIFI<'static>) {
    let radio = esp_radio::wifi::ControllerConfig::default()
        .with_country_info(esp_radio::wifi::CountryInfo::from(*b"EE"))
        .with_static_rx_buf_num(4)
        .with_dynamic_rx_buf_num(8)
        .with_dynamic_tx_buf_num(8)
        .with_rx_ba_win(4);
    let (controller, interfaces) = esp_radio::wifi::new(device, radio).unwrap();
    let rng = esp_hal::rng::Rng::new();
    let seed = ((rng.random() as u64) << 32) | rng.random() as u64;
    static STATION: StaticCell<StackResources<12>> = StaticCell::new();
    static AP: StaticCell<StackResources<6>> = StaticCell::new();
    let (station, runner) = embassy_net::new(
        interfaces.station,
        Config::dhcpv4(Default::default()),
        STATION.init(StackResources::new()),
        seed,
    );
    let (ap, ap_runner) = embassy_net::new(
        interfaces.access_point,
        Config::ipv4_static(StaticConfigV4 {
            address: Ipv4Cidr::new(Ipv4Address::from(ADDRESS), 24),
            gateway: None,
            dns_servers: Default::default(),
        }),
        AP.init(StackResources::new()),
        seed ^ 0x12345678,
    );
    spawner.spawn(net_runner(runner).unwrap());
    spawner.spawn(net_runner(ap_runner).unwrap());
    for _ in 0..3 {
        spawner.spawn(http_worker(station, false).unwrap());
    }
    for _ in 0..2 {
        spawner.spawn(http_worker(ap, true).unwrap());
    }
    spawner.spawn(wifi(controller, station, seed as u32).unwrap());
    spawner.spawn(dhcp(ap).unwrap());
    spawner.spawn(captive_dns(ap).unwrap());
    spawner.spawn(sntp(station).unwrap());
    spawner.spawn(crate::weather::worker(station).unwrap());
}
#[embassy_executor::task(pool_size = 2)]
async fn net_runner(mut runner: Runner<'static, Interface<'static>>) -> ! {
    runner.run().await
}
fn configuration(credentials: &Credentials, ap: bool, seed: u32) -> esp_radio::wifi::Config {
    let access = AccessPointConfig::default()
        .with_ssid(captive::ap_ssid(seed).as_str())
        .with_password(captive::AP_PASSWORD.into())
        .with_auth_method(AuthenticationMethod::Wpa2Personal)
        .with_max_connections(4);
    if credentials.ssid.is_empty() {
        return esp_radio::wifi::Config::AccessPointStation(StationConfig::default(), access);
    }
    let station = StationConfig::default()
        .with_ssid(credentials.ssid.as_str())
        .with_password(credentials.password.as_str().into())
        .with_auth_method(if credentials.password.is_empty() {
            AuthenticationMethod::None
        } else {
            AuthenticationMethod::Wpa2Personal
        });
    if ap {
        esp_radio::wifi::Config::AccessPointStation(station, access)
    } else {
        esp_radio::wifi::Config::Station(station)
    }
}
#[embassy_executor::task]
async fn wifi(mut controller: WifiController<'static>, stack: Stack<'static>, seed: u32) {
    let mut applied: Option<Credentials> = None;
    let mut ap = false;
    let mut failures = 0u32;
    loop {
        crate::woke(crate::Task::Wifi);
        let credentials = APP
            .lock()
            .await
            .as_ref()
            .unwrap()
            .settings
            .credentials
            .clone();
        if applied.as_ref() != Some(&credentials) {
            ap = credentials.ssid.is_empty();
            if controller
                .set_config(&configuration(&credentials, ap, seed))
                .is_err()
            {
                Timer::after_secs(2).await;
                continue;
            }
            applied = Some(credentials.clone());
            failures = 0;
            if ap {
                log::info!("Setup AP {}, {}", captive::ap_ssid(seed), captive::URL);
            }
        }
        if crate::scan::requested() {
            let mut scan = clock_app::wifi::Scan::default();
            match with_timeout(
                Duration::from_secs(8),
                controller.scan_async(&esp_radio::wifi::scan::ScanConfig::default().with_max(24)),
            )
            .await
            {
                Ok(Ok(networks)) => {
                    for network in networks {
                        scan.add(
                            network.ssid.as_str(),
                            network.signal_strength,
                            network.channel,
                            network.auth_method != Some(AuthenticationMethod::None),
                        );
                    }
                }
                Ok(Err(_)) => {
                    let _ = scan
                        .error
                        .push_str("Scan failed. Try again or enter a hidden network name.");
                }
                Err(_) => {
                    let _ = scan.error.push_str("Scan timed out. Try again shortly.");
                }
            }
            log::info!("Wi-Fi scan: {} networks", scan.networks.len());
            crate::scan::complete(scan).await;
        }
        if credentials.ssid.is_empty() {
            Timer::after_secs(1).await;
            continue;
        }
        if !controller.is_connected() {
            {
                let mut g = APP.lock().await;
                let a = g.as_mut().unwrap();
                a.health.connected = false;
                a.health.ip.clear();
                a.health.reconnects += 1;
            }
            let result = with_timeout(Duration::from_secs(20), controller.connect_async()).await;
            if !matches!(result, Ok(Ok(_))) {
                failures += 1;
                if failures >= 3 && !ap {
                    ap = true;
                    let _ = controller.set_config(&configuration(&credentials, true, seed));
                    log::info!("Setup AP {}, {}", captive::ap_ssid(seed), captive::URL);
                }
                Timer::after_secs((1u64 << failures.min(5)).min(30)).await;
                continue;
            }
            failures = 0;
            if ap {
                ap = false;
                let _ = controller.set_config(&configuration(&credentials, false, seed));
                continue;
            }
            // Modem sleep: the radio wakes for each DTIM beacon instead of listening all the
            // time. Replies may wait up to a beacon interval (~100 ms); the radio runs cooler.
            if let Err(e) = controller.set_power_saving(PowerSaveMode::Minimum) {
                log::warn!("Wi-Fi power saving unavailable: {e:?}");
            }
        }
        if let Some(config) = stack.config_v4() {
            let mut g = APP.lock().await;
            let app = g.as_mut().unwrap();
            if !app.health.connected {
                log::info!("Wi-Fi connected: {}", config.address.address());
            }
            app.health.connected = true;
            use core::fmt::Write;
            app.health.ip.clear();
            let _ = write!(&mut app.health.ip, "{}", config.address.address());
        }
        Timer::after_secs(1).await;
    }
}
struct StreamPermit(&'static AtomicUsize);
impl Drop for StreamPermit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}
#[embassy_executor::task(pool_size = 5)]
async fn http_worker(stack: Stack<'static>, ap: bool) {
    let mut rx = [0u8; 2048];
    let mut tx = [0u8; 2048];
    let mut out = [0u8; http::RESPONSE_LIMIT];
    loop {
        let mut socket = TcpSocket::new(stack, &mut rx, &mut tx);
        socket.set_timeout(Some(Duration::from_secs(5)));
        if socket.accept(80).await.is_err() {
            Timer::after_millis(100).await;
            continue;
        }
        crate::woke(crate::Task::Http);
        let req = with_timeout(Duration::from_secs(3), http::read_request(&mut socket)).await;
        if let Ok(Ok(req)) = req {
            let counter = if ap { &AP_EVENTS } else { &STA_EVENTS };
            let mut permit = None;
            let mut rejected = false;
            let stream = http::Stream::for_path(&req.path);
            if stream.is_some() {
                if counter
                    .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                        (n < if ap { 1 } else { 2 }).then_some(n + 1)
                    })
                    .is_ok()
                {
                    permit = Some(StreamPermit(counter));
                } else {
                    rejected = true;
                }
            }
            let mut reboot = false;
            let response = if req.method == "GET" && req.path == "/api/wifi/scan" {
                crate::scan::route(&mut out).await
            } else if req.path.starts_with("/api/ota/") || req.path == "/api/reboot" {
                let result = crate::ota::route(&req, &mut out).await;
                reboot = result.1;
                result.0
            } else if rejected {
                http::error("live stream capacity reached", &mut out, 503)
            } else {
                let mut g = APP.lock().await;
                if ap {
                    http::route_ap(g.as_mut().unwrap(), &req, false, &mut out)
                } else {
                    http::route(g.as_mut().unwrap(), &req, false, &mut out)
                }
            };
            if req.method != "GET" {
                crate::app_changed();
            }
            let events = response.events;
            if matches!(
                with_timeout(
                    Duration::from_secs(3),
                    http::write_response(&mut socket, &response)
                )
                .await,
                Ok(Ok(()))
            ) && events
                && let Some(stream) = stream
            {
                let mut cursor = http::EventCursor::new(stream);
                loop {
                    crate::woke(crate::Task::Events);
                    let n = cursor.next(APP.lock().await.as_ref().unwrap(), false, &mut out);
                    if let Some(n) = n
                        && !matches!(
                            with_timeout(Duration::from_secs(2), socket.write_all(&out[..n])).await,
                            Ok(Ok(()))
                        )
                    {
                        break;
                    }
                    Timer::after_millis(200).await;
                }
            }
            drop(permit);
            if reboot {
                socket.close();
                let _ = with_timeout(Duration::from_secs(2), socket.flush()).await;
                Timer::after_millis(500).await;
                esp_hal::system::software_reset();
            }
        } else if let Ok(Err(error)) = req
            && http::malformed_request(error)
        {
            let response = http::error(error, &mut out, 400);
            let _ = with_timeout(
                Duration::from_secs(1),
                http::write_response(&mut socket, &response),
            )
            .await;
        }
        socket.close();
        let _ = with_timeout(Duration::from_millis(500), socket.flush()).await;
        socket.abort();
    }
}

#[embassy_executor::task]
async fn sntp(stack: Stack<'static>) {
    let mut rx = [0; 256];
    let mut tx = [0; 128];
    let mut rm = [PacketMetadata::EMPTY; 2];
    let mut tm = [PacketMetadata::EMPTY; 1];
    let mut socket = UdpSocket::new(stack, &mut rm, &mut rx, &mut tm, &mut tx);
    socket.bind(0).unwrap();
    let mut next = 0;
    let mut server = heapless::String::<95>::new();
    loop {
        Timer::after_secs(1).await;
        crate::woke(crate::Task::Sntp);
        let configured = APP
            .lock()
            .await
            .as_ref()
            .unwrap()
            .settings
            .config
            .ntp_server
            .clone();
        if configured != server {
            server = configured;
            next = 0;
        }
        if now_ms() < next || !stack.is_config_up() {
            continue;
        }
        let result = with_timeout(Duration::from_secs(10), async {
            let addresses = stack
                .dns_query(&server, DnsQueryType::A)
                .await
                .map_err(|_| ())?;
            let address = *addresses.first().ok_or(())?;
            let mut packet = [0u8; 48];
            packet[0] = 0x23;
            esp_hal::rng::Rng::new().read(&mut packet[40..48]);
            let mut nonce = [0; 8];
            nonce.copy_from_slice(&packet[40..]);
            socket
                .send_to(&packet, IpEndpoint::new(address, 123))
                .await
                .map_err(|_| ())?;
            let (n, metadata) = socket.recv_from(&mut packet).await.map_err(|_| ())?;
            if n < 48
                || metadata.endpoint.addr != address
                || metadata.endpoint.port != 123
                || packet[0] & 7 != 4
                || packet[0] >> 6 == 3
                || !(1..=15).contains(&packet[1])
                || packet[24..32] != nonce
            {
                return Err(());
            }
            let seconds = u32::from_be_bytes(packet[40..44].try_into().unwrap()) as i64;
            // NTP era 1 starts in 2036. Accept UTC years 2000..2100 only.
            let epoch = if seconds < 2_208_988_800 {
                seconds + (1i64 << 32) - 2_208_988_800
            } else {
                seconds - 2_208_988_800
            };
            if !display_core::VALID_EPOCH_SECONDS.contains(&epoch) {
                return Err(());
            }
            let fraction = u32::from_be_bytes(packet[44..48].try_into().unwrap());
            Ok(epoch * 1000 + ((fraction as u64 * 1000) >> 32) as i64)
        })
        .await;
        let now = now_ms();
        if let Ok(Ok(epoch_ms)) = result {
            {
                let mut c = CLOCK.lock().await;
                c.epoch_ms = epoch_ms;
                c.at_ms = now;
                c.last_sync_ms = now;
                c.valid = true;
            }
            {
                let mut g = APP.lock().await;
                let app = g.as_mut().unwrap();
                app.health.last_sync = epoch_ms / 1000;
                app.health.syncs += 1;
            }
            crate::app_changed();
            next = now + 3600 * 1000;
        } else {
            next = now + 30000;
        }
    }
}

#[embassy_executor::task]
async fn dhcp(stack: Stack<'static>) {
    let mut rx = [0; 1200];
    let mut tx = [0; 1200];
    let mut rm = [PacketMetadata::EMPTY; 2];
    let mut tm = [PacketMetadata::EMPTY; 2];
    let mut socket = UdpSocket::new(stack, &mut rm, &mut rx, &mut tm, &mut tx);
    socket.bind(67).unwrap();
    let mut leases: [[u8; 6]; 4] = [[0; 6]; 4];
    let mut packet = [0u8; 576];
    loop {
        let Ok((n, _)) = socket.recv_from(&mut packet).await else {
            continue;
        };
        crate::woke(crate::Task::Dhcp);
        if n < 240
            || packet[0] != 1
            || packet[1] != 1
            || packet[2] != 6
            || packet[236..240] != [99, 130, 83, 99]
        {
            continue;
        }
        let mac: [u8; 6] = packet[28..34].try_into().unwrap();
        let mut kind = 0;
        let mut other_server = false;
        let mut p = 240;
        while p < n {
            let tag = packet[p];
            p += 1;
            if tag == 255 {
                break;
            }
            if tag == 0 {
                continue;
            }
            if p >= n {
                break;
            }
            let len = packet[p] as usize;
            p += 1;
            if p + len > n {
                break;
            }
            if tag == 53 && len == 1 {
                kind = packet[p];
            }
            if tag == 54 && len == 4 && packet[p..p + 4] != ADDRESS {
                other_server = true;
            }
            p += len;
        }
        if !matches!(kind, 1 | 3) || other_server {
            continue;
        }
        let slot = leases
            .iter()
            .position(|m| m == &mac)
            .or_else(|| leases.iter().position(|m| m == &[0; 6]));
        let Some(slot) = slot else {
            continue;
        };
        leases[slot] = mac;
        packet[0] = 2;
        packet[3] = 0;
        packet[8..12].fill(0);
        packet[12..16].fill(0);
        let [a, b, c, _] = ADDRESS;
        packet[16..20].copy_from_slice(&[a, b, c, slot as u8 + 2]);
        packet[20..24].copy_from_slice(&ADDRESS);
        packet[24..28].fill(0);
        packet[34..236].fill(0);
        packet[240..].fill(0);
        let options = captive::dhcp_options(kind == 1);
        packet[240..240 + options.len()].copy_from_slice(&options);
        let _ = socket
            .send_to(
                &packet[..300],
                IpEndpoint::new(Ipv4Address::BROADCAST.into(), 68),
            )
            .await;
    }
}

#[embassy_executor::task]
async fn captive_dns(stack: Stack<'static>) {
    let mut rx = [0; 1024];
    let mut tx = [0; 1024];
    let mut rm = [PacketMetadata::EMPTY; 2];
    let mut tm = [PacketMetadata::EMPTY; 2];
    let mut socket = UdpSocket::new(stack, &mut rm, &mut rx, &mut tm, &mut tx);
    socket.bind(53).unwrap();
    let mut query = [0; captive::DNS_LIMIT];
    let mut response = [0; captive::DNS_LIMIT];
    loop {
        let Ok((n, peer)) = socket.recv_from(&mut query).await else {
            continue;
        };
        crate::woke(crate::Task::Dns);
        if let Some(size) = captive::dns_response(&query[..n], &mut response) {
            let _ = socket.send_to(&response[..size], peer).await;
        }
    }
}
