//! One logger fans out identical application log lines to serial/stderr and a bounded ring.
use crate::{App, Health, weather::WeatherState};
use core::{cell::RefCell, fmt::Write};
use heapless::{Deque, String, Vec};
use serde::Serialize;
#[derive(Clone, Serialize)]
pub struct Entry {
    pub id: u64,
    pub uptime_ms: u64,
    pub message: String<112>,
}
struct Buffer {
    entries: Deque<Entry, 16>,
    sequence: u64,
}
static LOGS: critical_section::Mutex<RefCell<Buffer>> =
    critical_section::Mutex::new(RefCell::new(Buffer {
        entries: Deque::new(),
        sequence: 0,
    }));
pub struct Logger {
    pub output: fn(&str),
    pub now: fn() -> u64,
}
impl log::Log for Logger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Info
    }
    fn log(&self, record: &log::Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let now = (self.now)();
        let mut line = String::<112>::new();
        let _ = write!(
            &mut line,
            "{now} {} {}: {}",
            record.level(),
            record.target(),
            record.args()
        );
        let mut clean = String::new();
        for c in line.chars() {
            let _ = clean.push(if c.is_control() { ' ' } else { c });
        }
        let line = clean;
        // Serialize both sinks so remote and serial ordering agree, including interrupts.
        critical_section::with(|cs| {
            (self.output)(&line);
            let mut buffer = LOGS.borrow_ref_mut(cs);
            buffer.sequence += 1;
            let id = buffer.sequence;
            if buffer.entries.is_full() {
                buffer.entries.pop_front();
            }
            let _ = buffer.entries.push_back(Entry {
                id,
                uptime_ms: now,
                message: line,
            });
        });
    }
    fn flush(&self) {}
}
pub fn init(logger: &'static Logger) {
    #[cfg(target_has_atomic = "ptr")]
    if log::set_logger(logger).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
    #[cfg(not(target_has_atomic = "ptr"))]
    critical_section::with(|_| {
        // Called once at startup, before spawning tasks; interrupts are masked here.
        unsafe {
            if log::set_logger_racy(logger).is_ok() {
                log::set_max_level_racy(log::LevelFilter::Info);
            }
        }
    });
}
#[derive(Serialize)]
pub struct Report<'a> {
    pub build: &'static str,
    pub platform: &'static str,
    pub uptime_ms: u64,
    pub boot_time_seconds: Option<i64>,
    pub epoch_seconds: i64,
    pub config_version: u32,
    pub health: &'a Health,
    pub weather: &'a WeatherState,
    pub logs: Vec<Entry, 16>,
}
pub fn report(app: &App, simulation: bool) -> Report<'_> {
    let logs = critical_section::with(|cs| LOGS.borrow_ref(cs).entries.iter().cloned().collect());
    Report {
        build: env!("NIXIE_BUILD_ID"),
        platform: if simulation { "linux" } else { "esp32c3" },
        uptime_ms: app.now_ms,
        boot_time_seconds: app.boot_time_seconds,
        epoch_seconds: app.epoch_seconds,
        config_version: app.version,
        health: &app.health,
        weather: &app.weather,
        logs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn full_log_ring_fits_http_buffer_even_with_json_escaping() {
        let app = App::new(crate::Settings::default(), 0);
        let mut report = report(&app, false);
        report.logs.clear();
        for _ in 0..16 {
            report
                .logs
                .push(Entry {
                    id: u64::MAX,
                    uptime_ms: u64::MAX,
                    message: core::iter::repeat_n('"', 112).collect(),
                })
                .ok()
                .unwrap();
        }
        let mut bytes = [0; crate::http::RESPONSE_LIMIT];
        assert_eq!(crate::http::json(&report, &mut bytes, 200).status, 200);
    }
}
