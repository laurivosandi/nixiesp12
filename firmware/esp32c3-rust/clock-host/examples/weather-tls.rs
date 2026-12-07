//! Exercise the exact embedded TLS provider and weather decoder on Linux.
use clock_app::{
    tls::{Provider, Verifier},
    weather,
};
use embedded_io_async::{ErrorKind, Read, Write};
use std::{
    fs::File,
    io::{Read as _, Write as _},
    net::TcpStream,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Blocking std socket presented to embedded-tls.
struct Socket(TcpStream);
impl embedded_io_async::ErrorType for Socket {
    type Error = ErrorKind;
}
impl Read for Socket {
    async fn read(&mut self, b: &mut [u8]) -> Result<usize, ErrorKind> {
        self.0.read(b).map_err(|_| ErrorKind::Other)
    }
}
impl Write for Socket {
    async fn write(&mut self, b: &[u8]) -> Result<usize, ErrorKind> {
        self.0.write(b).map_err(|_| ErrorKind::Other)
    }
    async fn flush(&mut self) -> Result<(), ErrorKind> {
        self.0.flush().map_err(|_| ErrorKind::Other)
    }
}
struct Rng(File);
impl rand_core::RngCore for Rng {
    fn next_u32(&mut self) -> u32 {
        let mut b = [0; 4];
        self.fill_bytes(&mut b);
        u32::from_le_bytes(b)
    }
    fn next_u64(&mut self) -> u64 {
        let mut b = [0; 8];
        self.fill_bytes(&mut b);
        u64::from_le_bytes(b)
    }
    fn fill_bytes(&mut self, d: &mut [u8]) {
        self.0.read_exact(d).unwrap();
    }
    fn try_fill_bytes(&mut self, d: &mut [u8]) -> Result<(), rand_core::Error> {
        self.fill_bytes(d);
        Ok(())
    }
}
impl rand_core::CryptoRng for Rng {}
async fn expect_rejection(host: &str, epoch: u64) {
    let socket = TcpStream::connect((weather::HOST, 443)).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    socket
        .set_write_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let config = embedded_tls::TlsConfig::new().with_server_name(host);
    let mut rx = [0u8; 16640];
    let mut tx = [0u8; 2048];
    let mut tls = embedded_tls::TlsConnection::<_, embedded_tls::Aes128GcmSha256>::new(
        Socket(socket),
        &mut rx,
        &mut tx,
    );
    let result = tls
        .open(embedded_tls::TlsContext::new(
            &config,
            Provider {
                rng: Rng(File::open("/dev/urandom").unwrap()),
                verifier: Verifier::new(epoch),
            },
        ))
        .await;
    assert!(result.is_err(), "invalid hostname/time was accepted");
}

#[tokio::main]
async fn main() {
    let socket = TcpStream::connect((weather::HOST, 443)).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    socket
        .set_write_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let verification_epoch = std::env::var("NIXIE_TLS_EPOCH")
        .ok()
        .map(|v| v.parse().unwrap())
        .unwrap_or(epoch);
    let hostname = std::env::var("NIXIE_TLS_HOSTNAME").unwrap_or_else(|_| weather::HOST.into());
    let config = embedded_tls::TlsConfig::new().with_server_name(&hostname);
    let mut rx = [0u8; 16640];
    let mut tx = [0u8; 2048];
    let mut tls = embedded_tls::TlsConnection::<_, embedded_tls::Aes128GcmSha256>::new(
        Socket(socket),
        &mut rx,
        &mut tx,
    );
    tls.open(embedded_tls::TlsContext::new(
        &config,
        Provider {
            rng: Rng(File::open("/dev/urandom").unwrap()),
            verifier: Verifier::new(verification_epoch),
        },
    ))
    .await
    .expect("embedded certificate and handshake verification");
    let c = display_core::Config::default().weather;
    let request = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n",
        weather::path(&c),
        weather::HOST
    );
    tls.write_all(request.as_bytes()).await.unwrap();
    tls.flush().await.unwrap();
    let mut io = tls;
    let mut body = [0u8; weather::BODY_LIMIT];
    let n = weather::read_response(&mut io, &mut body).await.unwrap();
    let (reading, _) = weather::parse(&body[..n], &c, epoch as i64, 0).unwrap();
    println!(
        "Embedded TLS verified; body {n} bytes; Keila temperature {}.{:02} C",
        reading.value_centi / 100,
        reading.value_centi.unsigned_abs() % 100
    );
    expect_rejection(weather::HOST, 946684800).await;
    expect_rejection("unrelated.example.org", epoch).await;
    println!("Expired certificate and wrong server name rejected.");
}
