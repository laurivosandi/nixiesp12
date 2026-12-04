//! Shared bounded HTTP/1.1 requests and route handlers. One request per connection.
use crate::{App, Credentials, Rejection, Simulation};
use core::fmt::Write;
use display_core::{Config, Reading};
use embedded_io_async::{Read, Write as IoWrite};
use heapless::{String, Vec};
use serde::Serialize;

pub const HEADER_LIMIT: usize = 2048;
pub const BODY_LIMIT: usize = 3072;
pub const RESPONSE_LIMIT: usize = 6144;
#[derive(Debug)]
pub struct Request {
    pub method: String<8>,
    pub path: String<128>,
    pub body: Vec<u8, BODY_LIMIT>,
    pub authorization: String<80>,
    pub offset: Option<u32>,
    pub form: bool,
}

pub fn parse(bytes: &[u8]) -> Result<Option<Request>, &'static str> {
    let Some(end) = bytes.windows(4).position(|b| b == b"\r\n\r\n") else {
        return if bytes.len() >= HEADER_LIMIT {
            Err("headers too large")
        } else {
            Ok(None)
        };
    };
    if end + 4 > HEADER_LIMIT {
        return Err("headers too large");
    }
    let headers = core::str::from_utf8(&bytes[..end]).map_err(|_| "invalid headers")?;
    let mut lines = headers.split("\r\n");
    let first = lines.next().ok_or("missing request line")?;
    let mut fields = first.split(' ');
    let method = fields.next().ok_or("missing method")?;
    let path = fields.next().ok_or("missing path")?;
    if fields.next() != Some("HTTP/1.1") || fields.next().is_some() || !path.starts_with('/') {
        return Err("invalid request line");
    }
    let mut length = None;
    let mut json = false;
    let mut host = false;
    let mut authorization = String::new();
    let mut offset = None;
    let mut binary = false;
    let mut form = false;
    let mut origin = String::<160>::new();
    let mut hostname = String::<128>::new();
    for line in lines {
        let (name, value) = line.split_once(':').ok_or("invalid header")?;
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            if length.is_some() {
                return Err("duplicate content length");
            }
            length = Some(
                value
                    .parse::<usize>()
                    .map_err(|_| "invalid content length")?,
            );
        }
        if name.eq_ignore_ascii_case("transfer-encoding") {
            return Err("request transfer encoding unsupported");
        }
        if name.eq_ignore_ascii_case("host") {
            if host {
                return Err("duplicate Host");
            }
            host = !value.is_empty();
            hostname.push_str(value).map_err(|_| "Host too long")?;
        }
        if name.eq_ignore_ascii_case("origin") {
            if !origin.is_empty() {
                return Err("duplicate Origin");
            }
            origin.push_str(value).map_err(|_| "Origin too long")?;
        }
        if name.eq_ignore_ascii_case("authorization") {
            if !authorization.is_empty() {
                return Err("duplicate authorization");
            }
            authorization
                .push_str(value)
                .map_err(|_| "authorization too long")?;
        }
        if name.eq_ignore_ascii_case("x-ota-offset") {
            if offset.is_some() {
                return Err("duplicate offset");
            }
            offset = Some(value.parse::<u32>().map_err(|_| "invalid offset")?);
        }
        if name.eq_ignore_ascii_case("content-type") {
            binary = value == "application/octet-stream";
            form = value.split(';').next() == Some("application/x-www-form-urlencoded");
            json = value.split(';').next() == Some("application/json");
        }
    }
    if !host {
        return Err("Host required");
    }
    let length = length.unwrap_or(0);
    if length > BODY_LIMIT {
        return Err("body too large");
    }
    if method == "PUT" && !json && !(path == "/api/ota/chunk" && binary) {
        return Err("Content-Type must be application/json");
    }
    if method == "POST" && path == "/setup/wifi" {
        if !form {
            return Err("form Content-Type required");
        }
        if origin.strip_prefix("http://") != Some(hostname.as_str()) {
            return Err("cross-origin form rejected");
        }
    }
    if bytes.len() < end + 4 + length {
        return Ok(None);
    }
    Ok(Some(Request {
        method: String::try_from(method).map_err(|_| "method too long")?,
        path: String::try_from(path.split('?').next().unwrap()).map_err(|_| "path too long")?,
        authorization,
        offset,
        form,
        body: Vec::from_slice(&bytes[end + 4..end + 4 + length]).map_err(|_| "body too large")?,
    }))
}
pub async fn read_request<T: Read>(io: &mut T) -> Result<Request, &'static str> {
    let mut bytes = [0u8; HEADER_LIMIT + BODY_LIMIT];
    let mut n = 0;
    loop {
        if let Some(request) = parse(&bytes[..n])? {
            return Ok(request);
        }
        if n == bytes.len() {
            return Err("request too large");
        }
        let read = io
            .read(&mut bytes[n..])
            .await
            .map_err(|_| "request read failed")?;
        if read == 0 {
            return Err("incomplete request");
        }
        n += read;
    }
}

/// Transport EOF/timeouts are not malformed HTTP. Browsers may preconnect long
/// before sending headers; sending them a 400 queues an unsolicited response.
pub fn malformed_request(error: &str) -> bool {
    !matches!(error, "incomplete request" | "request read failed")
}

pub struct Response<'a> {
    pub status: u16,
    pub content_type: &'static str,
    pub body: &'a [u8],
    pub events: bool,
    pub location: Option<&'static str>,
}
pub fn json<'a, T: Serialize>(value: &T, out: &'a mut [u8], status: u16) -> Response<'a> {
    match serde_json_core::to_slice(value, out) {
        Ok(n) => Response {
            status,
            content_type: "application/json",
            body: &out[..n],
            events: false,
            location: None,
        },
        Err(_) => Response {
            status: 500,
            content_type: "application/json",
            body: b"{\"error\":\"response too large\"}",
            events: false,
            location: None,
        },
    }
}
pub fn reject(rejection: Rejection, out: &mut [u8]) -> Response<'_> {
    error(rejection.message, out, rejection.status)
}
pub fn error<'a>(message: &str, out: &'a mut [u8], status: u16) -> Response<'a> {
    #[derive(Serialize)]
    struct Error<'b> {
        error: &'b str,
    }
    json(&Error { error: message }, out, status)
}
fn body<T: for<'d> serde::Deserialize<'d>>(req: &Request) -> Result<T, &'static str> {
    let mut scratch = [0; 512];
    let (v, n) = serde_json_core::from_slice_escaped(&req.body, &mut scratch)
        .map_err(|_| "invalid or incomplete JSON")?;
    if !req.body[n..].iter().all(u8::is_ascii_whitespace) {
        return Err("trailing JSON data");
    }
    Ok(v)
}

const HTML: &str = "text/html; charset=utf-8";
const SCRIPT: &str = "application/javascript; charset=utf-8";
/// Static UI files and generated tables, served verbatim.
const ASSETS: &[(&str, &[u8], &str)] = &[
    ("/", include_bytes!("../../web/index.html"), HTML),
    ("/device", include_bytes!("../../web/device.html"), HTML),
    ("/app.js", include_bytes!("../../web/app.js"), SCRIPT),
    ("/device.js", include_bytes!("../../web/device.js"), SCRIPT),
    (
        "/location.js",
        include_bytes!("../../web/location.js"),
        SCRIPT,
    ),
    ("/wifi.js", include_bytes!("../../web/wifi.js"), SCRIPT),
    (
        "/style.css",
        include_bytes!("../../web/style.css"),
        "text/css; charset=utf-8",
    ),
    (
        "/api/timezones",
        display_core::timezone::NAMES_JSON,
        "application/json",
    ),
];
const WIFI_SAVED: &[u8] =
    b"<!doctype html><meta name=viewport content=\"width=device-width,initial-scale=1\">\
<title>Nixie Wi-Fi</title><h1>Saving Wi-Fi settings</h1>\
<p>The clock will connect to your network after saving. \
If setup Wi-Fi disconnects, reconnect your phone to your home network.</p>\
<a href=\"/\">Back to clock</a>";
const SETUP_LINK: &[u8] = concat!(
    "<!doctype html><a href=\"",
    crate::setup_url!(),
    "\">Open Nixie setup</a>"
)
.as_bytes();

pub fn route<'a>(
    app: &mut App,
    req: &Request,
    simulation: bool,
    out: &'a mut [u8],
) -> Response<'a> {
    if req.method == "GET" {
        if let Some(&(_, body, content_type)) = ASSETS.iter().find(|(path, ..)| *path == req.path) {
            return Response {
                status: 200,
                content_type,
                body,
                events: false,
                location: None,
            };
        }
        return match req.path.as_str() {
            "/api/wifi/scan" if simulation => json(&crate::wifi::Scan::simulated(), out, 200),
            "/api/debug" => json(&crate::debug::report(app, simulation), out, 200),
            "/api/state" => json(&app.snapshot(simulation), out, 200),
            "/api/config" => json(&app.settings.config, out, 200),
            "/api/events" | "/api/debug/events" => Response {
                status: 200,
                content_type: "text/event-stream",
                body: &[],
                events: true,
                location: None,
            },
            "/metrics" => {
                let mut s = String::new();
                app.metrics(&mut s, simulation);
                let n = s.len();
                let Some(body) = out.get_mut(..n) else {
                    return error("response too large", out, 500);
                };
                body.copy_from_slice(s.as_bytes());
                Response {
                    status: 200,
                    content_type: "text/plain; version=0.0.4; charset=utf-8",
                    body: &out[..n],
                    events: false,
                    location: None,
                }
            }
            _ => error("not found", out, 404),
        };
    }
    if req.method == "POST" && req.path == "/setup/wifi" && req.form {
        let result = wifi_form(&req.body).and_then(|credentials| {
            credentials.validate()?;
            let mut settings = app.settings.clone();
            settings.credentials = credentials;
            app.queue(settings)
        });
        return match result {
            Ok(_) => Response {
                status: 202,
                content_type: HTML,
                body: WIFI_SAVED,
                events: false,
                location: None,
            },
            Err(rejection) => reject(rejection, out),
        };
    }
    if req.method != "PUT" {
        return error("method not allowed", out, 405);
    }
    let outcome: Result<Option<u32>, Rejection> = (|| match req.path.as_str() {
        "/api/config" => {
            let config = body::<Config>(req)?;
            config.validate()?;
            let mut s = app.settings.clone();
            s.config = config;
            app.queue(s).map(Some)
        }
        "/api/wifi" => {
            let credentials = body::<Credentials>(req)?;
            credentials.validate()?;
            let mut s = app.settings.clone();
            s.credentials = credentials;
            app.queue(s).map(Some)
        }
        "/api/simulation" if simulation => {
            let sim = body::<Simulation>(req)?;
            if sim.epoch_seconds != 0
                && !display_core::VALID_EPOCH_SECONDS.contains(&sim.epoch_seconds)
            {
                return Err("simulation time must be in 2000..2100".into());
            }
            app.simulation = sim;
            app.event_id += 1;
            Ok(None)
        }
        "/api/reading" if simulation => {
            let mut r = body::<Reading>(req)?;
            if r.source.is_empty()
                || r.source == "time"
                || r.source == "date"
                || r.max_age_ms == 0
                || r.max_age_ms > 86400000
            {
                return Err("invalid reading".into());
            }
            r.received_ms = app.now_ms;
            app.reading(r)?;
            Ok(None)
        }
        _ => Err(Rejection::new(404, "not found")),
    })();
    match outcome {
        Ok(Some(version)) => {
            #[derive(Serialize)]
            struct Accepted {
                version: u32,
            }
            json(&Accepted { version }, out, 202)
        }
        Ok(None) => json(&true, out, 200),
        Err(rejection) => reject(rejection, out),
    }
}

// Native HTML form fallback: bounded UTF-8 URL decoding, no allocation or credential reflection.
fn wifi_form(bytes: &[u8]) -> Result<Credentials, Rejection> {
    fn decode<const N: usize>(value: &[u8]) -> Result<String<N>, &'static str> {
        let mut bytes = Vec::<u8, N>::new();
        let mut at = 0;
        while at < value.len() {
            let b = match value[at] {
                b'+' => b' ',
                b'%' => {
                    let pair = value.get(at + 1..at + 3).ok_or("invalid form encoding")?;
                    at += 2;
                    crate::hex_byte(pair[0], pair[1]).ok_or("invalid form encoding")?
                }
                byte => byte,
            };
            bytes.push(b).map_err(|_| "form field too long")?;
            at += 1;
        }
        String::try_from(core::str::from_utf8(&bytes).map_err(|_| "invalid form UTF-8")?)
            .map_err(|_| "form field too long")
    }
    let mut ssid = None;
    let mut password = None;
    for field in bytes.split(|b| *b == b'&') {
        let equal = field
            .iter()
            .position(|b| *b == b'=')
            .ok_or("invalid form")?;
        match &field[..equal] {
            b"ssid" if ssid.is_none() => ssid = Some(decode::<32>(&field[equal + 1..])?),
            b"password" if password.is_none() => {
                password = Some(decode::<64>(&field[equal + 1..])?)
            }
            _ => return Err("invalid or duplicate form field".into()),
        }
    }
    Ok(Credentials {
        ssid: ssid.ok_or("SSID required")?,
        password: password.ok_or("password field required")?,
    })
}

/// Captive interception belongs only to the setup AP. Normal assets/API responses
/// retain their status, type and body, including JSON errors for unknown APIs.
pub fn route_ap<'a>(
    app: &mut App,
    req: &Request,
    simulation: bool,
    out: &'a mut [u8],
) -> Response<'a> {
    let mut response = route(app, req, simulation, out);
    if !req.path.starts_with("/api/")
        && ((req.method == "GET" && response.status == 404) || req.method == "HEAD")
    {
        response.status = 302;
        response.location = Some(crate::captive::URL);
        response.content_type = HTML;
        response.body = if req.method == "HEAD" {
            b""
        } else {
            SETUP_LINK
        };
    }
    response
}

pub fn headers(response: &Response<'_>) -> String<512> {
    let mut s = String::new();
    let reason = match response.status {
        200 => "OK",
        202 => "Accepted",
        302 => "Found",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    };
    write!(&mut s,"HTTP/1.1 {} {}\r\nContent-Type: {}\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\n",response.status,reason,response.content_type).unwrap();
    if let Some(location) = response.location {
        write!(&mut s, "Location: {location}\r\n").unwrap();
    }
    if response.events {
        s.push_str("Connection: close\r\nX-Accel-Buffering: no\r\n\r\n")
            .unwrap();
    } else {
        write!(
            &mut s,
            "Content-Length: {}\r\nConnection: close\r\n\r\n",
            response.body.len()
        )
        .unwrap();
    }
    s
}
pub async fn write_response<T: IoWrite>(
    io: &mut T,
    response: &Response<'_>,
) -> Result<(), T::Error> {
    io.write_all(headers(response).as_bytes()).await?;
    io.write_all(response.body).await?;
    io.flush().await
}
/// Server-sent event streams. Each connection keeps a cursor and polls it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    /// Application snapshot whenever `App::event_id` changes.
    State,
    /// Diagnostics report once per second.
    Debug,
}
impl Stream {
    pub fn for_path(path: &str) -> Option<Self> {
        match path {
            "/api/events" => Some(Self::State),
            "/api/debug/events" => Some(Self::Debug),
            _ => None,
        }
    }
}
pub struct EventCursor {
    stream: Stream,
    last: u64,
}
impl EventCursor {
    pub fn new(stream: Stream) -> Self {
        Self {
            stream,
            last: u64::MAX,
        }
    }
    /// Encode the next event into `out` if anything changed since the previous one.
    pub fn next(&mut self, app: &App, simulation: bool, out: &mut [u8]) -> Option<usize> {
        let id = match self.stream {
            Stream::State => app.event_id,
            Stream::Debug => app.now_ms / 1000,
        };
        if id == self.last {
            return None;
        }
        self.last = id;
        let mut prefix = String::<80>::new();
        match self.stream {
            Stream::State => {
                write!(&mut prefix, "id: {id}\nevent: state\ndata: ").ok()?;
                sse(&prefix, &app.snapshot(simulation), out)
            }
            Stream::Debug => sse(
                "event: debug\ndata: ",
                &crate::debug::report(app, simulation),
                out,
            ),
        }
    }
}
fn sse<T: Serialize>(prefix: &str, value: &T, out: &mut [u8]) -> Option<usize> {
    let start = prefix.len();
    out.get_mut(..start)?.copy_from_slice(prefix.as_bytes());
    let end = out.len().checked_sub(2)?;
    let n = start + serde_json_core::to_slice(value, out.get_mut(start..end)?).ok()?;
    out[n..n + 2].copy_from_slice(b"\n\n");
    Some(n + 2)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_ambiguous_and_oversized_requests() {
        assert!(parse(b"PUT /api/config HTTP/1.1\r\nHost: x\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\nx").is_err());
        assert!(parse(b"GET / HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n").is_err());
        assert!(
            parse(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n")
                .unwrap()
                .is_some()
        );
    }
    #[test]
    fn captive_probes_redirect_only_on_setup_ap() {
        let mut app = App::new(crate::Settings::default(), 0);
        let mut out = [0; RESPONSE_LIMIT];
        for path in [
            "/generate_204",
            "/gen_204",
            "/hotspot-detect.html",
            "/connecttest.txt",
            "/ncsi.txt",
            "/redirect",
            "/unfamiliar-vendor-probe",
        ] {
            let mut raw = String::<256>::new();
            write!(
                &mut raw,
                "GET {path} HTTP/1.1\r\nHost: connectivitycheck.gstatic.com\r\n\r\n"
            )
            .unwrap();
            let req = parse(raw.as_bytes()).unwrap().unwrap();
            let response = route_ap(&mut app, &req, false, &mut out);
            assert_eq!(response.status, 302);
            assert!(headers(&response).contains("Location: http://192.168.4.1/\r\n"));
            assert_eq!(route(&mut app, &req, false, &mut out).status, 404);
        }
        for path in [
            "/",
            "/app.js",
            "/location.js",
            "/style.css",
            "/api/state",
            "/api/timezones",
        ] {
            let mut raw = String::<256>::new();
            write!(&mut raw, "GET {path} HTTP/1.1\r\nHost: 192.168.4.1\r\n\r\n").unwrap();
            let req = parse(raw.as_bytes()).unwrap().unwrap();
            let response = route_ap(&mut app, &req, false, &mut out);
            assert_eq!(response.status, 200);
            assert!(response.location.is_none());
        }
        let req = parse(b"GET /api/nonexistent HTTP/1.1\r\nHost: x\r\n\r\n")
            .unwrap()
            .unwrap();
        let response = route_ap(&mut app, &req, false, &mut out);
        assert_eq!(response.status, 404);
        assert_eq!(response.content_type, "application/json");
    }
    #[test]
    fn native_wifi_form_saves_without_scripts() {
        let mut app = App::new(crate::Settings::default(), 0);
        let config = app.settings.config.clone();
        let mut out = [0; RESPONSE_LIMIT];
        let credentials =
            wifi_form(b"ssid=Kodune+%26+%C3%B5hk&password=hello%2Bworld%2521").unwrap();
        assert_eq!(credentials.ssid, "Kodune & õhk");
        assert_eq!(credentials.password, "hello+world%21");
        assert!(wifi_form(b"ssid=x&ssid=y&password=hello123").is_err());
        assert!(wifi_form(b"ssid=%ff&password=hello123").is_err());
        assert!(wifi_form(b"ssid=%&password=hello123").is_err());
        let payload = "ssid=My+WiFi&password=secret-pass";
        let mut raw = String::<512>::new();
        write!(&mut raw,"POST /setup/wifi HTTP/1.1\r\nHost: 192.168.4.1\r\nOrigin: http://192.168.4.1\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{}",payload.len(),payload).unwrap();
        let req = parse(raw.as_bytes()).unwrap().unwrap();
        let response = route_ap(&mut app, &req, false, &mut out);
        assert_eq!(response.status, 202);
        assert!(
            !core::str::from_utf8(response.body)
                .unwrap()
                .contains("secret-pass")
        );
        let pending = app.pending.as_ref().unwrap();
        assert_eq!(pending.1.credentials.ssid, "My WiFi");
        assert_eq!(pending.1.credentials.password, "secret-pass");
        assert_eq!(pending.1.config, config);
        extern crate std;
        let cross_origin = std::string::String::from(raw.as_str())
            .replace("Origin: http://192.168.4.1", "Origin: http://example.com");
        assert!(parse(cross_origin.as_bytes()).is_err());
    }
    #[test]
    fn credentials_never_appear_in_snapshot() {
        let mut app = App::new(crate::Settings::default(), 0);
        app.settings.credentials.password = display_core::text("secret-test");
        let request = parse(b"GET /api/state HTTP/1.1\r\nHost: x\r\n\r\n")
            .unwrap()
            .unwrap();
        let mut out = [0; 8192];
        let response = route(&mut app, &request, false, &mut out);
        let body = core::str::from_utf8(response.body).unwrap();
        assert!(!body.contains("secret-test"));
        assert!(!body.contains("password"));
    }
}
