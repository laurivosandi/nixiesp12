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
/// Visit the last `n` log lines, oldest first. Skips quietly if the log is busy, as it may
/// be when called from a panic inside the logger.
pub fn recent(n: usize, mut visit: impl FnMut(&str)) {
    critical_section::with(|cs| {
        if let Ok(buffer) = LOGS.borrow(cs).try_borrow() {
            let skip = buffer.entries.len().saturating_sub(n);
            for entry in buffer.entries.iter().skip(skip) {
                visit(&entry.message);
            }
        }
    });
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
/// One boot from the device's boot history, newest first in reports.
#[derive(Clone, Debug, Serialize)]
pub struct Boot {
    /// Why it started: the chip's reset reason, such as `ChipPowerOn` or `SysBrownOut`.
    pub reason: String<16>,
    /// It ended in a panic.
    pub crashed: bool,
    /// How long it ran, to within the checkpoint interval.
    pub uptime_s: u32,
    /// The last wall time it knew, in Unix seconds, if it had synced.
    pub last_seen: Option<i64>,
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
    /// Boots since power-on and the last few, newest first. Empty on Linux.
    pub boot_count: u32,
    pub boots: &'a [Boot],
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
        boot_count: app.boot_count,
        boots: &app.boots,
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
        let boots: Vec<Boot, 8> = (0..8)
            .map(|_| Boot {
                // Reset reasons are plain names, at most 16 letters.
                reason: core::iter::repeat_n('A', 16).collect(),
                crashed: true,
                uptime_s: u32::MAX,
                last_seen: Some(i64::MAX),
            })
            .collect();
        report.boot_count = u32::MAX;
        report.boots = &boots;
        let mut bytes = [0; crate::http::RESPONSE_LIMIT];
        assert_eq!(crate::http::json(&report, &mut bytes, 200).status, 200);
    }
}
