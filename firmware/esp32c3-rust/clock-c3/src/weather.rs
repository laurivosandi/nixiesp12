use crate::APP;
use clock_app::{
    tls::{Provider, Verifier},
    weather,
};
use core::fmt::Write as _;
use display_core::WeatherConfig;
use embassy_net::{Stack, dns::DnsQueryType, tcp::TcpSocket};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, signal::Signal};
use embassy_time::{Duration, with_timeout};
use embedded_io_async::Write;

/// Signalled when the application changes, so a new location is fetched promptly.
pub static WORK: Signal<CriticalSectionRawMutex, ()> = Signal::new();

struct RadioRng;
impl rand_core::RngCore for RadioRng {
    fn next_u32(&mut self) -> u32 {
        esp_hal::rng::Rng::new().random()
    }
    fn next_u64(&mut self) -> u64 {
        ((self.next_u32() as u64) << 32) | self.next_u32() as u64
    }
    fn fill_bytes(&mut self, dest: &mut [u8]) {
        esp_hal::rng::Rng::new().read(dest);
    }
    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), rand_core::Error> {
        self.fill_bytes(dest);
        Ok(())
    }
}
// Only used after station link-up, when RF continuously supplies hardware entropy.
impl rand_core::CryptoRng for RadioRng {}

struct Buffers {
    rx: [u8; 2048],
    tx: [u8; 1024],
    tls_rx: [u8; 16640],
    tls_tx: [u8; 2048],
    body: [u8; weather::BODY_LIMIT],
}

/// One HTTPS request to the weather API. Returns the body length within `buffers.body`.
async fn fetch(
    stack: Stack<'static>,
    config: &WeatherConfig,
    epoch: i64,
    buffers: &mut Buffers,
) -> Result<usize, &'static str> {
    let addresses = stack
        .dns_query(weather::HOST, DnsQueryType::A)
        .await
        .map_err(|_| "weather DNS failed")?;
    let address = *addresses.first().ok_or("weather DNS empty")?;
    let mut socket = TcpSocket::new(stack, &mut buffers.rx, &mut buffers.tx);
    socket.set_timeout(Some(Duration::from_secs(10)));
    socket
        .connect((address, 443))
        .await
        .map_err(|_| "weather TCP failed")?;
    let tls_config = embedded_tls::TlsConfig::new().with_server_name(weather::HOST);
    let mut tls = embedded_tls::TlsConnection::<_, embedded_tls::Aes128GcmSha256>::new(
        socket,
        &mut buffers.tls_rx,
        &mut buffers.tls_tx,
    );
    let provider = Provider {
        rng: RadioRng,
        verifier: Verifier::new(epoch as u64),
    };
    tls.open(embedded_tls::TlsContext::new(&tls_config, provider))
        .await
        .map_err(|_| "weather TLS validation/handshake failed")?;
    let mut request = heapless::String::<384>::new();
    write!(
        &mut request,
        "GET {} HTTP/1.1\r\nHost: {}\r\nAccept-Encoding: identity\r\n\
         User-Agent: nixiesp12/0.1\r\nConnection: close\r\n\r\n",
        weather::path(config),
        weather::HOST
    )
    .map_err(|_| "weather request too large")?;
    tls.write_all(request.as_bytes())
        .await
        .map_err(|_| "weather request failed")?;
    tls.flush().await.map_err(|_| "weather flush failed")?;
    let n = weather::read_response(&mut tls, &mut buffers.body).await?;
    let _ = tls.close().await;
    Ok(n)
}

#[embassy_executor::task]
pub async fn worker(stack: Stack<'static>) {
    let mut buffers = Buffers {
        rx: [0; 2048],
        tx: [0; 1024],
        tls_rx: [0; 16640],
        tls_tx: [0; 2048],
        body: [0; weather::BODY_LIMIT],
    };
    loop {
        let _ = with_timeout(Duration::from_secs(5), WORK.wait()).await;
        crate::woke(crate::Task::Weather);
        let Some((config, epoch)) = APP.lock().await.as_ref().unwrap().weather_job() else {
            continue;
        };
        let result = with_timeout(
            Duration::from_secs(25),
            fetch(stack, &config, epoch, &mut buffers),
        )
        .await
        .unwrap_or(Err("weather request timed out"));
        let body = result.map(|n| &buffers.body[..n]);
        APP.lock().await.as_mut().unwrap().weather_result(
            &config,
            body,
            esp_hal::rng::Rng::new().random(),
        );
        crate::app_changed();
    }
}
