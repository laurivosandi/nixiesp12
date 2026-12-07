use core::fmt::Write;
use display_core::{HUMIDITY, OUTDOOR, Reading, WeatherConfig, text};
use heapless::String;
use serde::{Deserialize, Serialize};

pub const HOST: &str = "api.open-meteo.com";
pub const BODY_LIMIT: usize = 2048;
pub const PERIOD_MS: u64 = 15 * 60 * 1000;
#[derive(Clone, Debug, Default, Serialize)]
pub struct WeatherState {
    pub fetches: u32,
    pub failures: u32,
    pub consecutive_failures: u32,
    pub last_success: i64,
    pub next_fetch_ms: u64,
    pub error: String<96>,
    pub response_bytes: u32,
}
impl WeatherState {
    pub fn success(&mut self, epoch: i64, now: u64, bytes: usize, jitter: u32) {
        self.fetches += 1;
        self.last_success = epoch;
        self.consecutive_failures = 0;
        self.error.clear();
        self.response_bytes = bytes as u32;
        self.next_fetch_ms = now + PERIOD_MS + (jitter % 30000) as u64;
    }
    pub fn fail(&mut self, now: u64, error: &str) {
        self.fetches += 1;
        self.failures += 1;
        self.consecutive_failures += 1;
        self.error.clear();
        for ch in error.chars() {
            if self.error.push(ch).is_err() {
                break;
            }
        }
        self.next_fetch_ms =
            now + (30000u64.saturating_mul(1 << self.consecutive_failures.min(5))).min(PERIOD_MS);
    }
}
pub fn path(c: &WeatherConfig) -> String<192> {
    let mut s = String::new();
    write!(
        &mut s,
        "/v1/forecast?latitude={:.4}&longitude={:.4}&current=temperature_2m,relative_humidity_2m&timeformat=unixtime",
        c.latitude, c.longitude
    )
    .unwrap();
    s
}
/// The outdoor temperature, and the relative humidity when the response has it.
pub fn parse(
    body: &[u8],
    c: &WeatherConfig,
    epoch: i64,
    now_ms: u64,
) -> Result<(Reading, Option<Reading>), &'static str> {
    if body.len() > BODY_LIMIT {
        return Err("weather response too large");
    }
    #[derive(Deserialize)]
    struct Units {
        temperature_2m: String<12>,
        #[serde(default)]
        relative_humidity_2m: String<12>,
        time: String<12>,
    }
    #[derive(Deserialize)]
    struct Current {
        temperature_2m: Option<f32>,
        #[serde(default)]
        relative_humidity_2m: Option<f32>,
        time: i64,
    }
    #[derive(Deserialize)]
    struct Response {
        current_units: Units,
        current: Current,
    }
    let mut scratch = [0; 64];
    let (r, n) = serde_json_core::from_slice_escaped::<Response>(body, &mut scratch)
        .map_err(|_| "invalid weather JSON")?;
    if !body[n..].iter().all(u8::is_ascii_whitespace) {
        return Err("trailing weather data");
    }
    if r.current_units.temperature_2m != "°C" || r.current_units.time != "unixtime" {
        return Err("unexpected weather units");
    }
    let value = r.current.temperature_2m.ok_or("temperature unavailable")?;
    if !value.is_finite() || !(-100.0..=100.0).contains(&value) {
        return Err("invalid temperature");
    }
    if r.current.time > epoch + 120
        || epoch.saturating_sub(r.current.time) > c.max_age_minutes as i64 * 60
    {
        return Err("weather sample is stale or from the future");
    }
    let reading = |source: &str, value: f32, unit: &str| {
        let scaled = value * 100.;
        Reading {
            source: text(source),
            value_centi: (scaled + if scaled < 0. { -0.5 } else { 0.5 }) as i32,
            unit: text(unit),
            sampled_at: r.current.time,
            received_ms: now_ms,
            max_age_ms: c.max_age_minutes as u64 * 60000,
            valid: true,
        }
    };
    let humidity = r
        .current
        .relative_humidity_2m
        .filter(|h| r.current_units.relative_humidity_2m == "%" && (0.0..=100.0).contains(h))
        .map(|h| reading(HUMIDITY, h, "%"));
    Ok((reading(OUTDOOR, value, "C"), humidity))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn minimal_json_reordering_and_null() {
        let c = WeatherConfig {
            enabled: true,
            latitude: 59.303,
            longitude: 24.413,
            max_age_minutes: 60,
        };
        let body=br#"{"other":[1,2],"current":{"time":1000,"temperature_2m":-0.4},"current_units":{"time":"unixtime","temperature_2m":"\u00b0C"}}"#;
        let (temperature, humidity) = parse(body, &c, 1000, 0).unwrap();
        assert_eq!((temperature.value_centi, humidity), (-40, None));
        let body=br#"{"current":{"time":1000,"temperature_2m":5.2,"relative_humidity_2m":87},"current_units":{"time":"unixtime","temperature_2m":"\u00b0C","relative_humidity_2m":"%"}}"#;
        let humidity = parse(body, &c, 1000, 0).unwrap().1.unwrap();
        assert_eq!(
            (
                humidity.source.as_str(),
                humidity.value_centi,
                humidity.unit.as_str()
            ),
            ("humidity", 8700, "%")
        );
        assert!(parse(body, &c, 5000, 0).is_err());
        assert!(parse(br#"{"current":{"time":1000,"temperature_2m":null},"current_units":{"time":"unixtime","temperature_2m":"C"}}"#,&c,1000,0).is_err());
    }
}

/// Bounded HTTP response reader shared by embedded TLS and native fixture tests.
/// Supports Content-Length and chunked bodies, including arbitrary network splits.
pub async fn read_response<T: embedded_io_async::Read>(
    io: &mut T,
    out: &mut [u8; BODY_LIMIT],
) -> Result<usize, &'static str> {
    async fn line<T: embedded_io_async::Read, const N: usize>(
        io: &mut T,
    ) -> Result<String<N>, &'static str> {
        let mut line = String::new();
        let mut previous = 0;
        loop {
            let mut b = [0];
            io.read_exact(&mut b)
                .await
                .map_err(|_| "weather connection ended early")?;
            if previous == b'\r' && b[0] == b'\n' {
                line.pop();
                return Ok(line);
            }
            if !b[0].is_ascii() {
                return Err("non-ASCII weather header");
            }
            line.push(b[0] as char)
                .map_err(|_| "weather header too large")?;
            previous = b[0];
        }
    }
    let status = line::<T, 256>(io).await?;
    if !status.starts_with("HTTP/1.1 200 ") && !status.starts_with("HTTP/1.0 200 ") {
        return Err("weather HTTP status is not 200");
    }
    let mut total = status.len();
    let mut length = None;
    let mut chunked = false;
    loop {
        let header = line::<T, 512>(io).await?;
        total += header.len() + 2;
        if total > 2048 {
            return Err("weather headers too large");
        }
        if header.is_empty() {
            break;
        }
        let (name, value) = header.split_once(':').ok_or("invalid weather header")?;
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            if length.is_some() {
                return Err("duplicate response length");
            }
            length = Some(
                value
                    .parse::<usize>()
                    .map_err(|_| "invalid weather length")?,
            );
        }
        if name.eq_ignore_ascii_case("transfer-encoding") {
            if !value.eq_ignore_ascii_case("chunked") {
                return Err("unsupported weather transfer encoding");
            }
            chunked = true;
        }
        if name.eq_ignore_ascii_case("content-encoding") && value != "identity" {
            return Err("compressed weather response unsupported");
        }
    }
    if chunked && length.is_some() {
        return Err("ambiguous weather body length");
    }
    if !chunked {
        let n = length.ok_or("weather response needs length or chunked encoding")?;
        if n > BODY_LIMIT {
            return Err("weather response too large");
        }
        io.read_exact(&mut out[..n])
            .await
            .map_err(|_| "weather body truncated")?;
        return Ok(n);
    }
    let mut used = 0;
    let mut overhead = 0;
    loop {
        let header = line::<T, 128>(io).await?;
        overhead += header.len() + 2;
        if overhead > 4096 {
            return Err("weather chunk overhead too large");
        }
        let n = usize::from_str_radix(header.split(';').next().unwrap(), 16)
            .map_err(|_| "invalid weather chunk")?;
        if n == 0 {
            loop {
                let trailer = line::<T, 512>(io).await?;
                overhead += trailer.len() + 2;
                if overhead > 4096 {
                    return Err("weather trailers too large");
                }
                if trailer.is_empty() {
                    return Ok(used);
                }
            }
        }
        if n > BODY_LIMIT - used {
            return Err("weather response too large");
        }
        io.read_exact(&mut out[used..used + n])
            .await
            .map_err(|_| "weather chunk truncated")?;
        used += n;
        let mut crlf = [0; 2];
        io.read_exact(&mut crlf)
            .await
            .map_err(|_| "weather chunk truncated")?;
        if &crlf != b"\r\n" {
            return Err("invalid weather chunk terminator");
        }
    }
}

#[cfg(test)]
mod response_tests {
    use super::*;
    struct Fragments<'a>(&'a [u8]);
    impl embedded_io_async::ErrorType for Fragments<'_> {
        type Error = embedded_io_async::ErrorKind;
    }
    impl embedded_io_async::Read for Fragments<'_> {
        async fn read(&mut self, b: &mut [u8]) -> Result<usize, Self::Error> {
            let n = b.len().min(self.0.len()).min(3);
            b[..n].copy_from_slice(&self.0[..n]);
            self.0 = &self.0[n..];
            Ok(n)
        }
    }
    #[tokio::test]
    async fn split_chunked_body_and_trailers() {
        let mut stream=Fragments(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3;x=y\r\nabc\r\n2\r\nde\r\n0\r\nX-Extra: yes\r\n\r\n");
        let mut out = [0; BODY_LIMIT];
        assert_eq!(read_response(&mut stream, &mut out).await.unwrap(), 5);
        assert_eq!(&out[..5], b"abcde");
    }
    #[tokio::test]
    async fn oversized_and_truncated_bodies_fail() {
        let mut out = [0; BODY_LIMIT];
        for response in [
            b"HTTP/1.1 200 OK\r\nContent-Length: 3000\r\n\r\n".as_slice(),
            b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nx".as_slice(),
            b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nTransfer-Encoding: chunked\r\n\r\n"
                .as_slice(),
        ] {
            assert!(
                read_response(&mut Fragments(response), &mut out)
                    .await
                    .is_err()
            );
        }
    }
}
