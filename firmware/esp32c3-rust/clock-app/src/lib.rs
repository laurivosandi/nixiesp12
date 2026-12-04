#![no_std]

pub mod captive;
pub mod debug;
pub mod http;
pub mod ota;
pub mod storage;
pub mod telemetry;
#[cfg(feature = "tls")]
pub mod tls;
pub mod weather;
pub mod wifi;
use display_core::{
    Config, Engine, Frame, MAX_SOURCES, OUTDOOR, Plan, Reading, Scene, WeatherConfig, render_local,
};
use heapless::{String, Vec};
use serde::{Deserialize, Serialize};

/// A refused request: the HTTP status to answer with and a client-facing reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rejection {
    pub status: u16,
    pub message: &'static str,
}
impl Rejection {
    pub const fn new(status: u16, message: &'static str) -> Self {
        Self { status, message }
    }
}
/// Plain validation errors are client errors.
impl From<&'static str> for Rejection {
    fn from(message: &'static str) -> Self {
        Self::new(400, message)
    }
}

/// Decode two hexadecimal digits (either case) into a byte.
pub(crate) fn hex_byte(high: u8, low: u8) -> Option<u8> {
    let nibble = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    Some(nibble(high)? << 4 | nibble(low)?)
}

#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Credentials {
    pub ssid: String<32>,
    pub password: String<64>,
}
impl Credentials {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.ssid.is_empty() || self.ssid.bytes().any(|b| b.is_ascii_control()) {
            return Err("SSID is required");
        }
        if !self.password.is_empty() && !(8..=63).contains(&self.password.len()) {
            return Err("Wi-Fi password must be empty or 8..63 bytes");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[derive(Default)]
pub struct Settings {
    pub config: Config,
    pub credentials: Credentials,
}

#[derive(Clone, Debug, Serialize)]
pub struct Display {
    pub frame: Frame,
    pub previous: Frame,
    pub mix: u16,
    pub blend_ms: u16,
    pub plan: Plan,
    pub fixed_time: bool,
}
#[derive(Clone, Debug, Default, Serialize)]
pub struct Health {
    pub connected: bool,
    pub ip: String<40>,
    pub time_synced: bool,
    pub last_sync: i64,
    pub syncs: u32,
    pub reconnects: u32,
    pub free_heap: u32,
    pub chip_temperature_celsius: Option<f32>,
    pub firmware_slot: Option<u8>,
    /// Device output: frame buffers encoded, and the longest encode.
    pub frame_rebuilds: u64,
    pub max_rebuild_us: u32,
    /// Device task wakeups by task name, besides the application's own ticks.
    #[serde(skip)]
    pub wakeups: Vec<(&'static str, u32), 12>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Snapshot {
    pub config: Config,
    pub display: Display,
    pub readings: Vec<Reading, MAX_SOURCES>,
    pub weather: weather::WeatherState,
    pub health: Health,
    pub version: u32,
    pub event_id: u64,
    pub save_pending: bool,
    pub save_failed: bool,
    pub uptime_ms: u64,
    pub epoch_seconds: i64,
    pub ticks: u64,
    pub simulation: bool,
}
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Simulation {
    pub epoch_seconds: i64,
    pub stale: bool,
}

pub struct App {
    pub boot_time_seconds: Option<i64>,
    pub settings: Settings,
    pub version: u32,
    pub pending: Option<(u32, Settings)>,
    committed: Option<(u32, Settings)>,
    pub save_failed: bool,
    pub engine: Engine,
    timezone_cache: display_core::timezone::Cache,
    pub mix: u16,
    pub plan: Plan,
    /// The transition the device output plans its own frames from.
    pub scene: Scene,
    pub readings: Vec<Reading, MAX_SOURCES>,
    pub weather: weather::WeatherState,
    pub health: Health,
    pub simulation: Simulation,
    pub epoch_seconds: i64,
    pub now_ms: u64,
    pub ticks: u64,
    pub event_id: u64,
    event_bucket: u64,
}
/// Milliseconds until the rendered frame can next change by itself: the colon and stale
/// blinks switch on half seconds of wall time, and rotations advance on whole seconds of
/// monotonic time (see `display_core::render_local`). Crossfades are planned by the output.
pub fn next_tick_ms(epoch_ms: i64, now_ms: u64) -> u64 {
    (500 - epoch_ms.rem_euclid(500) as u64).min(1000 - now_ms % 1000)
}

impl App {
    pub fn new(settings: Settings, version: u32) -> Self {
        let engine = Engine::default();
        let scene = engine.scene(0);
        Self {
            boot_time_seconds: None,
            settings,
            version,
            pending: None,
            committed: None,
            save_failed: false,
            engine,
            timezone_cache: Default::default(),
            mix: 1000,
            plan: scene.plan(0),
            scene,
            readings: Vec::new(),
            weather: weather::WeatherState::default(),
            health: Health::default(),
            simulation: Simulation::default(),
            epoch_seconds: 0,
            now_ms: 0,
            ticks: 0,
            event_id: 0,
            event_bucket: u64::MAX,
        }
    }
    pub fn tick(&mut self, epoch_ms: i64, now_ms: u64) {
        if let Some((version, settings)) = self.committed.take() {
            if settings.config.weather != self.settings.config.weather {
                self.readings.retain(|r| r.source != OUTDOOR);
                self.weather = weather::WeatherState::default();
            }
            self.settings = settings;
            self.version = version;
            self.event_id += 1;
        }
        self.now_ms = now_ms;
        if self.boot_time_seconds.is_none() && self.health.time_synced && epoch_ms >= 946684800000 {
            self.boot_time_seconds = Some(
                epoch_ms
                    .saturating_sub(now_ms.min(i64::MAX as u64) as i64)
                    .div_euclid(1000),
            );
        }
        let epoch_ms = if self.simulation.epoch_seconds != 0 {
            self.simulation.epoch_seconds.saturating_mul(1000)
        } else {
            epoch_ms
        };
        self.epoch_seconds = epoch_ms.div_euclid(1000);
        let stale = self.simulation.stale || !self.health.time_synced;
        let local = self.timezone_cache.local(
            &self.settings.config.timezone,
            self.settings.config.dst,
            self.epoch_seconds,
        );
        let f = render_local(
            &self.settings.config,
            &self.readings,
            local,
            epoch_ms,
            now_ms,
            stale,
        );
        self.mix = self.engine.update(f, now_ms, self.settings.config.blend_ms);
        self.scene = self.engine.scene(self.settings.config.blend_ms);
        self.plan = self.scene.plan(now_ms);
        self.ticks += 1;
        if self.event_bucket != now_ms / 200 {
            self.event_bucket = now_ms / 200;
            self.event_id += 1;
        }
    }
    pub fn queue(&mut self, settings: Settings) -> Result<u32, Rejection> {
        settings.config.validate()?;
        if self.pending.is_some() || self.committed.is_some() {
            return Err(Rejection::new(409, "a save is already pending"));
        }
        let version = self
            .version
            .checked_add(1)
            .ok_or("configuration version exhausted")?;
        self.pending = Some((version, settings));
        self.save_failed = false;
        self.event_id += 1;
        Ok(version)
    }
    /// Only called by the storage owner after durable write and read-back verification.
    pub fn saved(&mut self, version: u32, success: bool) {
        if self.pending.as_ref().is_some_and(|p| p.0 == version) {
            let (_, settings) = self.pending.take().unwrap();
            if success {
                self.committed = Some((version, settings));
            }
            log::info!(
                "{}",
                if success {
                    "Settings saved"
                } else {
                    "Settings save failed"
                }
            );
            self.save_failed = !success;
            self.event_id += 1;
        }
    }
    pub fn reading(&mut self, reading: Reading) -> Result<(), &'static str> {
        if let Some(existing) = self
            .readings
            .iter_mut()
            .find(|r| r.source == reading.source)
        {
            *existing = reading;
        } else {
            self.readings
                .push(reading)
                .map_err(|_| "too many reading sources")?;
        }
        self.event_id += 1;
        Ok(())
    }
    /// The weather location to fetch now, with the epoch to validate the certificate against.
    pub fn weather_job(&self) -> Option<(WeatherConfig, i64)> {
        let config = &self.settings.config.weather;
        (config.enabled
            && self.health.time_synced
            && self.health.connected
            && self.now_ms >= self.weather.next_fetch_ms)
            .then(|| (config.clone(), self.epoch_seconds))
    }
    /// Apply a fetched weather body (or the fetch error) for the location in `config`.
    /// A response for an old location never enters the new location's cache.
    pub fn weather_result(
        &mut self,
        config: &WeatherConfig,
        body: Result<&[u8], &str>,
        jitter: u32,
    ) {
        if self.settings.config.weather != *config {
            return;
        }
        let (now, epoch) = (self.now_ms, self.epoch_seconds);
        let reading = body.and_then(|body| {
            weather::parse(body, config, epoch, now).map(|reading| (reading, body.len()))
        });
        match reading {
            Ok((reading, bytes)) => {
                log::info!("Weather received: {bytes} bytes");
                let _ = self.reading(reading);
                self.weather.success(epoch, now, bytes, jitter);
            }
            Err(error) => {
                log::warn!("{error}");
                self.weather.fail(now, error);
            }
        }
        self.event_id += 1;
    }
    pub fn snapshot(&self, simulation: bool) -> Snapshot {
        Snapshot {
            config: self.settings.config.clone(),
            display: Display {
                frame: self.engine.current.clone(),
                previous: self.engine.previous.clone(),
                mix: self.mix,
                blend_ms: self.settings.config.blend_ms,
                plan: self.plan,
                fixed_time: self.simulation.epoch_seconds != 0,
            },
            readings: self.readings.clone(),
            weather: self.weather.clone(),
            health: self.health.clone(),
            version: self.version,
            event_id: self.event_id,
            save_pending: self.pending.is_some() || self.committed.is_some(),
            save_failed: self.save_failed,
            uptime_ms: self.now_ms,
            epoch_seconds: self.epoch_seconds,
            ticks: self.ticks,
            simulation,
        }
    }
    pub fn metrics(&self, out: &mut String<4096>, simulation: bool) {
        use core::fmt::Write;
        macro_rules! metric {
            ($name:literal,$kind:literal,$value:expr) => {
                let _ = writeln!(
                    out,
                    concat!("# TYPE ", $name, " ", $kind, "\n", $name, " {}"),
                    $value
                );
            };
        }
        let _ = writeln!(
            out,
            "# TYPE nixie_build_info gauge\nnixie_build_info{{build=\"{}\",platform=\"{}\"}} 1",
            env!("NIXIE_BUILD_ID"),
            if simulation { "linux" } else { "esp32c3" }
        );
        if let Some(slot) = self.health.firmware_slot {
            let _ = writeln!(
                out,
                "# TYPE nixie_firmware_slot_info gauge\nnixie_firmware_slot_info{{slot=\"ota_{slot}\"}} 1"
            );
        }
        if let Some(boot) = self.boot_time_seconds {
            metric!("nixie_boot_time_seconds", "gauge", boot);
        }
        metric!("nixie_time_seconds", "gauge", self.epoch_seconds);
        metric!("nixie_wifi_connected", "gauge", self.health.connected as u8);
        metric!("nixie_time_synced", "gauge", self.health.time_synced as u8);
        metric!(
            "nixie_wifi_reconnects_total",
            "counter",
            self.health.reconnects
        );
        metric!(
            "nixie_display_brightness_percent",
            "gauge",
            self.engine.current.brightness
        );
        metric!(
            "nixie_display_night",
            "gauge",
            self.engine.current.dimmed as u8
        );
        let _ = writeln!(
            out,
            "# TYPE nixie_task_wakeups_total counter\nnixie_task_wakeups_total{{task=\"application\"}} {}",
            self.ticks
        );
        for (task, count) in &self.health.wakeups {
            let _ = writeln!(out, "nixie_task_wakeups_total{{task=\"{task}\"}} {count}");
        }
        if !simulation {
            metric!(
                "nixie_display_frame_rebuilds_total",
                "counter",
                self.health.frame_rebuilds
            );
            metric!(
                "nixie_display_max_rebuild_seconds",
                "gauge",
                self.health.max_rebuild_us as f64 / 1_000_000.0
            );
        }
        metric!("nixie_ntp_sync_count_total", "counter", self.health.syncs);
        metric!(
            "nixie_last_ntp_sync_timestamp_seconds",
            "gauge",
            self.health.last_sync
        );
        metric!("nixie_free_heap_bytes", "gauge", self.health.free_heap);
        if let Some(temperature) = self.health.chip_temperature_celsius {
            metric!("nixie_chip_temperature_celsius", "gauge", temperature);
        }
        metric!("nixie_config_version", "gauge", self.version);
        metric!("nixie_config_save_failed", "gauge", self.save_failed as u8);
        metric!(
            "nixie_weather_fetches_total",
            "counter",
            self.weather.fetches
        );
        metric!(
            "nixie_weather_failures_total",
            "counter",
            self.weather.failures
        );
        metric!(
            "nixie_weather_consecutive_failures",
            "gauge",
            self.weather.consecutive_failures
        );
        metric!(
            "nixie_weather_last_success_timestamp_seconds",
            "gauge",
            self.weather.last_success
        );
        let due = if self.weather.next_fetch_ms == 0 {
            0
        } else {
            self.epoch_seconds.saturating_add(
                (self.weather.next_fetch_ms as i64).saturating_sub(self.now_ms as i64) / 1000,
            )
        };
        metric!("nixie_weather_next_fetch_timestamp_seconds", "gauge", due);
        metric!(
            "nixie_weather_response_bytes",
            "gauge",
            self.weather.response_bytes
        );
        let _ = out
            .push_str("# TYPE nixie_weather_status_info gauge\nnixie_weather_status_info{error=\"");
        for c in self.weather.error.chars() {
            match c {
                '\\' => {
                    let _ = out.push_str("\\\\");
                }
                '"' => {
                    let _ = out.push_str("\\\"");
                }
                '\n' => {
                    let _ = out.push_str("\\n");
                }
                c => {
                    let _ = out.push(c);
                }
            }
        }
        let _ = out.push_str("\"} 1\n");
        if let Some(r) = self.readings.iter().find(|r| r.source == OUTDOOR) {
            let n = r.value_centi.unsigned_abs();
            let _ = write!(
                out,
                "nixie_weather_temperature_celsius {}{}.{:02}\nnixie_weather_sample_timestamp_seconds {}\nnixie_weather_fresh {}\n",
                if r.value_centi < 0 { "-" } else { "" },
                n / 100,
                n % 100,
                r.sampled_at,
                r.fresh(self.epoch_seconds, self.now_ms) as u8
            );
        }
    }
}

#[cfg(test)]
mod transaction_tests {
    use super::*;
    #[test]
    fn durable_settings_publish_with_the_next_rendered_frame() {
        let mut app = App::new(Settings::default(), 0);
        let mut settings = app.settings.clone();
        settings.config.brightness = 40;
        settings.config.night_start = 0;
        settings.config.night_end = 0;
        let version = app.queue(settings).unwrap();
        app.saved(version, true);
        assert_eq!(app.version, 0);
        assert!(app.snapshot(true).save_pending);
        app.tick(1_000_000, 20);
        assert_eq!(app.version, version);
        assert_eq!(app.engine.current.brightness, 40);
        assert!(!app.snapshot(true).save_pending);
    }
    #[test]
    fn failed_save_keeps_the_entire_previous_configuration() {
        let mut app = App::new(Settings::default(), 3);
        let old = app.settings.clone();
        let mut changed = old.clone();
        changed.config.brightness = 25;
        let version = app.queue(changed).unwrap();
        app.saved(version, false);
        app.tick(1_000_000, 20);
        assert_eq!(app.version, 3);
        assert_eq!(app.settings, old);
        assert!(app.save_failed);
    }
}

#[cfg(test)]
mod tick_tests {
    use super::*;
    #[test]
    fn frames_change_only_at_tick_boundaries() {
        let config = display_core::Config::default();
        for stale in [false, true] {
            // Wall time deliberately unaligned with monotonic time.
            let (offset, mut now) = (1_796_000_000_123i64, 0u64);
            while now < 30_000 {
                let wait = next_tick_ms(offset + now as i64, now);
                assert!((1..=500).contains(&wait));
                let frame =
                    |t: u64| display_core::render(&config, &[], offset + t as i64, t, stale);
                let shown = frame(now);
                for t in now + 1..now + wait {
                    assert_eq!(
                        frame(t),
                        shown,
                        "frame changed at {t} before tick at {}",
                        now + wait
                    );
                }
                now += wait;
            }
        }
    }
}

#[cfg(test)]
mod capacity_tests {
    use super::*;
    #[test]
    fn maximum_snapshot_fits_the_production_response_buffer() {
        let mut settings = Settings::default();
        settings.config.rotations.clear();
        for _ in 0..8 {
            settings
                .config
                .rotations
                .push(display_core::Rotation {
                    source: display_core::text("abcdefghijklmnopqrstuvwx"),
                    format: display_core::Format::Number,
                    seconds: 3600,
                    enabled: true,
                })
                .unwrap();
        }
        let mut app = App::new(settings, u32::MAX);
        for i in 0..8 {
            let mut source = display_core::text::<24>("abcdefghijklmnopqrstuvw");
            source.push(char::from(b'0' + i)).unwrap();
            app.reading(Reading {
                source,
                value_centi: i32::MIN,
                unit: display_core::text("abcdefghijkl"),
                sampled_at: i64::MAX,
                received_ms: u64::MAX,
                max_age_ms: u64::MAX,
                valid: true,
            })
            .unwrap();
        }
        app.weather.error = display_core::text(
            "abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyzabcdefghijklmnopqr",
        );
        let mut out = [0u8; http::RESPONSE_LIMIT];
        let mut events = http::EventCursor::new(http::Stream::State);
        assert!(events.next(&app, true, &mut out).is_some());
    }
}
