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
/// Commit and build time of this firmware, as `nixie_build_info` reports it.
pub const BUILD_ID: &str = env!("NIXIE_BUILD_ID");
use display_core::{
    Config, Engine, Frame, HUMIDITY, MAX_SOURCES, OUTDOOR, Plan, Reading, Scene, WeatherConfig,
    render_local,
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
    /// Settings saved before this existed ran at full power, so they keep it.
    #[serde(default = "Radio::full")]
    pub radio: Radio,
    /// The saved network has given the clock internet time at least once. Until then the
    /// setup network comes up at every boot too, so wrong credentials stay fixable after a
    /// power cycle. New credentials clear it; settings from before it existed count as proven.
    #[serde(default = "enabled")]
    pub wifi_verified: bool,
}
/// Radio and network service settings. Each change goes on trial (`RadioTrial`): it is kept
/// only if the page can still reach the clock afterwards.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Radio {
    /// Transmit power cap, in 0.25 dBm (8 to 80: 2 to 20 dBm). Many small ESP32-C3 boards
    /// distort at full power: slow broadcasts still get through, fast unicast frames do not.
    pub tx_power_qdbm: u8,
    /// Modem sleep while no web requests come in: the radio wakes for beacons only. Cooler,
    /// but replies wait for the next beacon, and a missed wake-up makes the clock unreachable.
    #[serde(default)]
    pub power_save: bool,
    /// Serve Prometheus metrics at /metrics.
    #[serde(default = "enabled")]
    pub metrics: bool,
}
fn enabled() -> bool {
    true
}
impl Default for Radio {
    /// A new clock starts low (8.5 dBm), which these boards handle; raise it for range.
    fn default() -> Self {
        Self {
            tx_power_qdbm: 34,
            power_save: false,
            metrics: true,
        }
    }
}
impl Radio {
    pub const RANGE: core::ops::RangeInclusive<u8> = 8..=80;
    /// Settings saved before the radio settings existed: the full power they ran at.
    pub fn full() -> Self {
        Self {
            tx_power_qdbm: 80,
            ..Self::default()
        }
    }
}
/// Quarter-dBm shown as dBm, e.g. 34 as 8.5.
pub struct Dbm(pub u8);
impl core::fmt::Display for Dbm {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let q = self.0 as u32;
        match q % 4 {
            0 => write!(f, "{}", q / 4),
            r => write!(f, "{}.{}", q / 4, [0, 25, 5, 75][r as usize]),
        }
    }
}
/// Radio settings on trial. The clock sends a new probe over the live stream every two
/// seconds; the page answers each. Enough answers keep the settings, so a change that cuts
/// the browser off reverts by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct PowerTrial {
    pub radio: Radio,
    pub previous: Radio,
    pub probe: u32,
    pub answered: u8,
    #[serde(skip)]
    started_ms: u64,
    #[serde(skip)]
    probed_ms: u64,
}
impl PowerTrial {
    pub const ANSWERS: u8 = 3;
    pub const PROBE_MS: u64 = 2_000;
    pub const LIMIT_MS: u64 = 15_000;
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
    /// Progress joining the saved network, for the setup page and diagnostics.
    pub join: Join,
    /// Attempts since the credentials last changed or the clock last joined.
    pub join_attempts: u32,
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
    /// Frames the display DMA has sent to the shift registers (about 109 a second). Metrics
    /// only: the debug report's worst case has no room left in the response buffer.
    #[serde(skip)]
    pub frames_sent: u64,
    /// DHCP hostname in use, from the clock's name or its MAC address.
    pub hostname: String<32>,
    pub max_rebuild_us: u32,
    /// Latest signal strength of the joined network, and every once-a-second sample of it.
    pub rssi_dbm: Option<i8>,
    /// Channel of the access point in use.
    pub channel: Option<u8>,
    #[serde(skip)]
    pub rssi: RssiHistogram,
    /// Device task wakeups by task name, besides the application's own ticks.
    #[serde(skip)]
    pub wakeups: Vec<(&'static str, u32), 12>,
}
/// Where joining the saved Wi-Fi network stands. A failed attempt keeps its reason until the
/// next attempt ends, so the setup page can show why while the clock retries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Join {
    /// No network saved.
    #[default]
    Idle,
    Connecting,
    /// Associated, waiting for an address from DHCP.
    Addressing,
    Joined,
    /// The network did not answer: out of range, wrong name, or 5 GHz only.
    NotFound,
    /// The network rejected the password (or the handshake never completed).
    WrongPassword,
    /// The network uses security the clock does not support, such as WPA3 only.
    Unsupported,
    /// No answer within the attempt's time limit.
    Timeout,
    Failed,
}
impl Join {
    pub fn label(self) -> &'static str {
        match self {
            Join::Idle => "idle",
            Join::Connecting => "connecting",
            Join::Addressing => "addressing",
            Join::Joined => "joined",
            Join::NotFound => "not_found",
            Join::WrongPassword => "wrong_password",
            Join::Unsupported => "unsupported",
            Join::Timeout => "timeout",
            Join::Failed => "failed",
        }
    }
}
/// Seconds to wait before the next attempt to join. New credentials are tried every few
/// seconds at first, so a typo shows up quickly; after that the clock backs off, and while
/// its setup network is up it retries rarely, since each attempt scans every channel and
/// takes the setup network off its own.
pub fn join_retry_seconds(attempts_with_these_credentials: u32, setup_network: bool) -> u64 {
    const QUICK: u32 = 5;
    if attempts_with_these_credentials < QUICK {
        return 3;
    }
    if setup_network {
        return 60;
    }
    (1u64 << (attempts_with_these_credentials - QUICK + 1).min(5)).min(30)
}
/// Received signal strength samples, as a Prometheus histogram in 5 dB steps. Negative
/// bucket bounds rule out `_sum` and `_count` in OpenMetrics 1.0 (a sum of negative values
/// only ever falls, which Prometheus would read as counter resets): the `+Inf` bucket is
/// the sample count.
#[derive(Clone, Debug, Default)]
pub struct RssiHistogram {
    /// Samples at or below each bound in `RSSI_BUCKETS`; the last counts everything.
    pub counts: [u32; RSSI_BUCKETS.len() + 1],
}
/// From the edge of reception to a clock beside its access point.
pub const RSSI_BUCKETS: [i8; 13] = [
    -90, -85, -80, -75, -70, -65, -60, -55, -50, -45, -40, -35, -30,
];
impl RssiHistogram {
    pub fn record(&mut self, dbm: i8) {
        for (count, bound) in self.counts.iter_mut().zip(RSSI_BUCKETS) {
            if dbm <= bound {
                *count += 1;
            }
        }
        self.counts[RSSI_BUCKETS.len()] += 1;
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct Snapshot {
    pub config: Config,
    pub display: Display,
    pub readings: Vec<Reading, MAX_SOURCES>,
    pub weather: weather::WeatherState,
    pub health: Health,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wifi_scan: Option<wifi::Streamed>,
    pub version: u32,
    pub event_id: u64,
    pub save_pending: bool,
    pub save_failed: bool,
    pub uptime_ms: u64,
    pub epoch_seconds: i64,
    pub ticks: u64,
    pub simulation: bool,
    /// Saved transmit power cap, and the one on trial if any.
    pub radio: Radio,
    pub radio_trial: Option<PowerTrial>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cathode_test: Option<CathodeTest>,
}
/// The manual anti-poisoning program, started from the page: the cycle through every
/// cathode, or one digit held on every tube (every cathode, including the IN-15B's
/// internal connections, to see what each lights). Runs until stopped or a restart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct CathodeTest {
    pub hold: Option<u8>,
    pub started_ms: u64,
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
    pub power_trial: Option<PowerTrial>,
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
    /// Wall time in ms a browser offered while the clock was unsynced, for example on the
    /// setup AP without internet. The device applies it once; SNTP still overrides it.
    pub browser_time_ms: Option<i64>,
    pub cathode_test: Option<CathodeTest>,
    /// The latest Wi-Fi scan, pushed with the state so a page sees it even if its scan
    /// request fails; set with `wifi::Scan::streamed` to bound the event size.
    pub wifi_scan: Option<wifi::Streamed>,
    /// Device boot history (see `debug::Boot`), set once at startup.
    pub boot_count: u32,
    pub boots: Vec<debug::Boot, 8>,
    /// Since power-on: boots by reset reason, and panics. Exported as counters.
    pub resets: Vec<(String<16>, u32), 8>,
    pub panics: u32,
    pub epoch_seconds: i64,
    pub now_ms: u64,
    pub ticks: u64,
    pub event_id: u64,
    event_bucket: u64,
}
/// The DHCP hostname for a clock name: a DNS label of lowercase letters, digits and
/// hyphens, at most 32 characters. Common accented letters are transliterated, apostrophes
/// dropped and other runs of characters become one hyphen, so "Lauri's bedroom" becomes
/// `lauris-bedroom`. Without a usable name it is `nixie-` and the MAC's last three bytes.
pub fn hostname(name: &str, mac: [u8; 3]) -> String<32> {
    let mut label = String::<32>::new();
    let mut gap = false;
    for c in name.chars() {
        let c = match c.to_lowercase().next().unwrap_or(c) {
            'á' | 'à' | 'â' | 'ä' | 'å' | 'ã' | 'ā' | 'ą' => 'a',
            'é' | 'è' | 'ê' | 'ë' | 'ē' | 'ę' | 'ė' => 'e',
            'í' | 'ì' | 'î' | 'ï' | 'ī' | 'į' => 'i',
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' | 'ō' => 'o',
            'ú' | 'ù' | 'û' | 'ü' | 'ū' | 'ų' => 'u',
            'š' | 'ś' => 's',
            'ž' | 'ź' | 'ż' => 'z',
            'č' | 'ć' | 'ç' => 'c',
            'ñ' | 'ń' => 'n',
            'ł' => 'l',
            'ý' | 'ÿ' => 'y',
            c => c,
        };
        if c.is_ascii_alphanumeric() {
            if gap && !label.is_empty() && label.push('-').is_err() {
                break;
            }
            gap = false;
            if label.push(c).is_err() {
                break;
            }
        } else if !matches!(c, '\'' | '’' | '`') {
            gap = true;
        }
    }
    while label.ends_with('-') {
        label.pop();
    }
    if label.is_empty() {
        let _ = core::fmt::Write::write_fmt(
            &mut label,
            format_args!("nixie-{:02x}{:02x}{:02x}", mac[0], mac[1], mac[2]),
        );
    }
    label
}

#[cfg(test)]
mod hostname_tests {
    use super::hostname;
    const MAC: [u8; 3] = [0x0b, 0xa1, 0x68];
    #[test]
    fn names_become_dns_labels() {
        assert_eq!(hostname("Livingroom", MAC), "livingroom");
        assert_eq!(hostname("Lauri's bedroom", MAC), "lauris-bedroom");
        assert_eq!(hostname("Lauri’s  bedroom!", MAC), "lauris-bedroom");
        assert_eq!(hostname("  Õue / Köök 2 ", MAC), "oue-kook-2");
        assert_eq!(hostname("", MAC), "nixie-0ba168");
        assert_eq!(hostname("!!!", MAC), "nixie-0ba168");
        assert_eq!(hostname("日本", MAC), "nixie-0ba168");
        let long = hostname("abcdefghij abcdefghij abcdefghij abcdefghij", MAC);
        assert!(long.len() <= 32 && !long.ends_with('-'), "{long}");
    }
}

/// Whether the display blinks its warning under the configured mode.
pub fn warns(blink: display_core::Blink, synced: bool, connected: bool) -> bool {
    match blink {
        display_core::Blink::NoLink => !synced || !connected,
        display_core::Blink::NoSync => !synced,
        display_core::Blink::Never => false,
    }
}

#[cfg(test)]
mod blink_tests {
    use super::{join_retry_seconds, warns};
    use display_core::Blink;
    #[test]
    fn new_credentials_retry_quickly_then_back_off() {
        let waits: [u64; 12] = core::array::from_fn(|n| join_retry_seconds(n as u32, false));
        assert_eq!(waits, [3, 3, 3, 3, 3, 2, 4, 8, 16, 30, 30, 30]);
        assert_eq!(join_retry_seconds(2, true), 3);
        assert_eq!(join_retry_seconds(5, true), 60);
        assert_eq!(join_retry_seconds(500, true), 60);
    }
    #[test]
    fn blink_modes() {
        // (synced, connected) -> NoLink, NoSync, Never
        for (synced, connected, link, sync) in [
            (true, true, false, false),
            (true, false, true, false),
            (false, true, true, true),
            (false, false, true, true),
        ] {
            assert_eq!(warns(Blink::NoLink, synced, connected), link);
            assert_eq!(warns(Blink::NoSync, synced, connected), sync);
            assert!(!warns(Blink::Never, synced, connected));
        }
    }
}

/// Unix seconds when this firmware was built: the clock's starting time before it syncs,
/// so an unsynced clock never shows a date before its own firmware.
pub const BUILD_TIME: i64 = {
    let digits = env!("NIXIE_BUILD_TIME").as_bytes();
    let mut value = 0i64;
    let mut i = 0;
    while i < digits.len() {
        value = value * 10 + (digits[i] - b'0') as i64;
        i += 1;
    }
    value
};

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
            power_trial: None,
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
            browser_time_ms: None,
            cathode_test: None,
            wifi_scan: None,
            boot_count: 0,
            boots: Vec::new(),
            resets: Vec::new(),
            panics: 0,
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
                self.readings
                    .retain(|r| r.source != OUTDOOR && r.source != HUMIDITY);
                self.weather = weather::WeatherState::default();
            }
            self.settings = settings;
            self.version = version;
            self.event_id += 1;
        }
        self.now_ms = now_ms;
        self.power_tick(now_ms);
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
        let stale = self.simulation.stale
            || warns(
                self.settings.config.blink,
                self.health.time_synced,
                self.health.connected,
            );
        let local = self.timezone_cache.local(
            &self.settings.config.timezone,
            self.settings.config.dst,
            self.epoch_seconds,
        );
        let mut f = render_local(
            &self.settings.config,
            &self.readings,
            local,
            epoch_ms,
            now_ms,
            stale,
        );
        if let Some(test) = self.cathode_test {
            let sweep = display_core::Sweep {
                tubes: self.settings.config.tubes,
                one_tube: self.settings.config.cathode_one_tube,
                hold: test.hold,
            };
            f = display_core::sweep_frame(f, sweep, "cathode_test");
        }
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
    /// Start the manual anti-poisoning cycle, or hold `digit` on every tube; `None` with
    /// `run` false stops either.
    pub fn cathode_test(&mut self, run: bool, hold: Option<u8>) -> Result<(), Rejection> {
        if hold.is_some_and(|d| d > 9) {
            return Err("hold must be a digit 0..9".into());
        }
        self.cathode_test = run.then_some(CathodeTest {
            hold,
            started_ms: self.now_ms,
        });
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
            Ok(((reading, humidity), bytes)) => {
                log::info!("Weather received: {bytes} bytes");
                let _ = self.reading(reading);
                if let Some(humidity) = humidity {
                    let _ = self.reading(humidity);
                }
                self.weather.success(epoch, now, bytes, jitter);
            }
            Err(error) => {
                log::warn!("{error}");
                self.weather.fail(now, error);
            }
        }
        self.event_id += 1;
    }
    /// Record how joining Wi-Fi stands; open pages see it on the live stream.
    pub fn set_join(&mut self, join: Join, attempts: Option<u32>) {
        let attempts = attempts.unwrap_or(self.health.join_attempts);
        if (join, attempts) != (self.health.join, self.health.join_attempts) {
            self.health.join = join;
            self.health.join_attempts = attempts;
            self.event_id += 1;
        }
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
            wifi_scan: self.wifi_scan.clone(),
            version: self.version,
            event_id: self.event_id,
            save_pending: self.pending.is_some() || self.committed.is_some(),
            save_failed: self.save_failed,
            uptime_ms: self.now_ms,
            epoch_seconds: self.epoch_seconds,
            ticks: self.ticks,
            simulation,
            radio: self.saved_settings().radio,
            radio_trial: self.power_trial,
            cathode_test: self.cathode_test,
        }
    }
    /// The newest settings, including any still being saved.
    fn saved_settings(&self) -> &Settings {
        self.committed
            .as_ref()
            .or(self.pending.as_ref())
            .map_or(&self.settings, |(_, s)| s)
    }
    /// The saved network gave the clock internet time: remember that its credentials work.
    pub fn wifi_verified(&mut self) -> Result<Option<u32>, Rejection> {
        let settings = self.saved_settings();
        if settings.wifi_verified || settings.credentials.ssid.is_empty() {
            return Ok(None);
        }
        let mut settings = settings.clone();
        settings.wifi_verified = true;
        log::info!(
            "Wi-Fi: \"{}\" verified by a time sync",
            settings.credentials.ssid
        );
        self.queue(settings).map(Some)
    }
    /// New credentials, saved unverified (see `Settings::wifi_verified`).
    pub fn set_credentials(&mut self, credentials: Credentials) -> Result<u32, Rejection> {
        credentials.validate()?;
        let mut settings = self.settings.clone();
        settings.credentials = credentials;
        settings.wifi_verified = false;
        self.queue(settings)
    }
    /// The radio settings in effect now: those on trial, else the saved ones.
    pub fn radio(&self) -> Radio {
        match &self.power_trial {
            Some(trial) => trial.radio,
            None => self.saved_settings().radio,
        }
    }
    /// The transmit power cap the radio should use now.
    pub fn tx_power_qdbm(&self) -> u8 {
        self.radio().tx_power_qdbm
    }
    /// Put radio settings on trial; they are kept only once the page answers its probes.
    pub fn try_radio(&mut self, radio: Radio, now_ms: u64) -> Result<(), Rejection> {
        if !Radio::RANGE.contains(&radio.tx_power_qdbm) {
            return Err("transmit power must be 2 to 20 dBm".into());
        }
        let previous = self.saved_settings().radio;
        self.power_trial = (radio != previous).then_some(PowerTrial {
            radio,
            previous,
            probe: 1,
            answered: 0,
            started_ms: now_ms,
            probed_ms: now_ms,
        });
        self.event_id += 1;
        Ok(())
    }
    /// The page answered a probe. Only the current probe counts, once.
    pub fn answer_probe(&mut self, probe: u32) -> Result<Option<u32>, Rejection> {
        let Some(trial) = &mut self.power_trial else {
            return Err(Rejection::new(409, "no radio settings on trial"));
        };
        if probe != trial.probe {
            return Ok(None);
        }
        trial.answered += 1;
        trial.probe += 1;
        trial.probed_ms = self.now_ms;
        self.event_id += 1;
        if trial.answered < PowerTrial::ANSWERS {
            return Ok(None);
        }
        let radio = trial.radio;
        self.power_trial = None;
        let mut settings = self.saved_settings().clone();
        settings.radio = radio;
        log::info!(
            "Wi-Fi: kept transmit power {} dBm, power save {}, metrics {}",
            Dbm(radio.tx_power_qdbm),
            radio.power_save,
            radio.metrics
        );
        self.queue(settings).map(Some)
    }
    /// Probe again every two seconds, and give up after fifteen.
    fn power_tick(&mut self, now_ms: u64) {
        let Some(trial) = &mut self.power_trial else {
            return;
        };
        if now_ms.saturating_sub(trial.started_ms) >= PowerTrial::LIMIT_MS {
            log::warn!(
                "Wi-Fi: radio settings reverted (transmit power {} dBm, power save {}): {} of {} probes answered",
                Dbm(trial.previous.tx_power_qdbm),
                trial.previous.power_save,
                trial.answered,
                PowerTrial::ANSWERS
            );
            self.power_trial = None;
            self.event_id += 1;
        } else if now_ms.saturating_sub(trial.probed_ms) >= PowerTrial::PROBE_MS {
            trial.probe += 1;
            trial.probed_ms = now_ms;
            self.event_id += 1;
        }
    }
    pub fn metrics(&self, out: &mut impl core::fmt::Write, simulation: bool) {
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
            "# TYPE nixie_build_info gauge\nnixie_build_info{{build=\"{}\",platform=\"{}\"{}{}{}}} 1",
            env!("NIXIE_BUILD_ID"),
            if simulation { "linux" } else { "esp32c3" },
            // Release builds from a tag on GitHub Actions only.
            if option_env!("NIXIE_BUILD_TAG").is_some() {
                ",tag=\""
            } else {
                ""
            },
            option_env!("NIXIE_BUILD_TAG").unwrap_or(""),
            if option_env!("NIXIE_BUILD_TAG").is_some() {
                "\""
            } else {
                ""
            }
        );
        // Local builds only (not GitHub Actions): when this firmware was built, Unix seconds.
        if let Some(seconds) = option_env!("NIXIE_BUILD_TIMESTAMP") {
            metric!("nixie_build_timestamp_seconds", "gauge", seconds);
        }
        // The clock's name as typed, and the DHCP/AP name derived from it.
        let _ = write!(out, "# TYPE nixie_info gauge\nnixie_info{{name=\"");
        for c in self.settings.config.name.chars() {
            let _ = match c {
                '\\' => out.write_str("\\\\"),
                '"' => out.write_str("\\\""),
                '\n' => out.write_str("\\n"),
                c => out.write_char(c),
            };
        }
        let _ = writeln!(out, "\",hostname=\"{}\"}} 1", self.health.hostname);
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
        let _ = writeln!(
            out,
            "# TYPE nixie_wifi_join_info gauge\nnixie_wifi_join_info{{status=\"{}\"}} 1",
            self.health.join.label()
        );
        metric!(
            "nixie_wifi_join_attempts",
            "gauge",
            self.health.join_attempts
        );
        metric!("nixie_time_synced", "gauge", self.health.time_synced as u8);
        // Since power-on, from the device's RTC memory; absent on Linux.
        if !self.resets.is_empty() {
            let _ = writeln!(out, "# TYPE nixie_resets_total counter");
            for (reason, count) in &self.resets {
                let _ = writeln!(out, "nixie_resets_total{{reason=\"{reason}\"}} {count}");
            }
            metric!("nixie_panics_total", "counter", self.panics);
        }
        if let Some(dbm) = self.health.rssi_dbm {
            metric!("nixie_wifi_rssi_dbm", "gauge", dbm);
        }
        if let Some(channel) = self.health.channel {
            metric!("nixie_wifi_channel", "gauge", channel);
        }
        let rssi = &self.health.rssi;
        let total = rssi.counts[RSSI_BUCKETS.len()];
        if total > 0 {
            let _ = writeln!(out, "# TYPE nixie_wifi_rssi_samples_dbm histogram");
            for (bound, count) in RSSI_BUCKETS.iter().zip(rssi.counts) {
                let _ = writeln!(
                    out,
                    "nixie_wifi_rssi_samples_dbm_bucket{{le=\"{bound}\"}} {count}"
                );
            }
            let _ = writeln!(
                out,
                "nixie_wifi_rssi_samples_dbm_bucket{{le=\"+Inf\"}} {total}"
            );
        }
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
                "nixie_display_frames_total",
                "counter",
                self.health.frames_sent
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
        let _ = out.write_str(
            "# TYPE nixie_weather_status_info gauge\nnixie_weather_status_info{error=\"",
        );
        for c in self.weather.error.chars() {
            match c {
                '\\' => {
                    let _ = out.write_str("\\\\");
                }
                '"' => {
                    let _ = out.write_str("\\\"");
                }
                '\n' => {
                    let _ = out.write_str("\\n");
                }
                c => {
                    let _ = out.write_char(c);
                }
            }
        }
        let _ = out.write_str("\"} 1\n");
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
        if let Some(r) = self.readings.iter().find(|r| r.source == HUMIDITY) {
            let _ = writeln!(
                out,
                "nixie_weather_relative_humidity_percent {}",
                r.value_centi / 100
            );
        }
    }
}

#[cfg(test)]
mod transaction_tests {
    use super::*;
    #[test]
    fn transmit_power_is_kept_only_once_probes_are_answered() {
        let mut app = App::new(Settings::default(), 1);
        assert_eq!(app.tx_power_qdbm(), 34);
        let power = |tx_power_qdbm| Radio {
            tx_power_qdbm,
            ..Radio::default()
        };
        assert!(app.try_radio(power(4), 0).is_err());
        // Three answers keep it; a stale probe does not count.
        app.try_radio(power(60), 0).unwrap();
        assert_eq!(app.tx_power_qdbm(), 60);
        assert_eq!(app.answer_probe(1).unwrap(), None);
        assert_eq!(app.answer_probe(1).unwrap(), None);
        app.tick(0, 2_500);
        assert_eq!(app.power_trial.unwrap().probe, 3);
        assert_eq!(app.answer_probe(3).unwrap(), None);
        let version = app.answer_probe(4).unwrap().unwrap();
        assert!(app.power_trial.is_none());
        assert_eq!(app.tx_power_qdbm(), 60);
        app.saved(version, true);
        app.tick(0, 3_000);
        assert_eq!(app.settings.radio.tx_power_qdbm, 60);
        // Unanswered, it reverts after 15 s.
        app.try_radio(power(8), 4_000).unwrap();
        assert_eq!(app.tx_power_qdbm(), 8);
        app.answer_probe(1).unwrap();
        app.tick(0, 18_999);
        assert_eq!(app.tx_power_qdbm(), 8);
        app.tick(0, 19_000);
        assert!(app.power_trial.is_none());
        assert_eq!(app.tx_power_qdbm(), 60);
        let mut shown = String::<16>::new();
        core::fmt::Write::write_fmt(&mut shown, format_args!("{} {}", Dbm(34), Dbm(80))).unwrap();
        assert_eq!(shown, "8.5 20");
    }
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
        let mut scan = <wifi::Scan>::default();
        for i in 0..wifi::STREAMED as u8 {
            // Quotes escape to two bytes each: the longest JSON an SSID can produce.
            let mut ssid = String::<32>::new();
            for _ in 0..31 {
                ssid.push('"').unwrap();
            }
            ssid.push(char::from(b'a' + i)).unwrap();
            scan.add(&ssid, i8::MIN, 255, true);
        }
        scan.error =
            display_core::text("abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyzabcdefghijkl");
        assert_eq!(scan.networks.len(), wifi::STREAMED);
        app.wifi_scan = Some(scan.streamed());
        app.weather.error = display_core::text(
            "abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyzabcdefghijklmnopqr",
        );
        let mut out = [0u8; http::RESPONSE_LIMIT];
        let mut events = http::EventCursor::new(http::Stream::State);
        assert!(events.next(&app, true, &mut out).is_some());
    }
}

#[cfg(test)]
mod wifi_verified_tests {
    use super::*;
    #[test]
    fn time_sync_interval_is_one_of_the_choices_and_sets_staleness() {
        let mut config = Config::default();
        assert_eq!(config.ntp_interval_hours, 1);
        assert_eq!(config.sync_stale_ms(), 8 * 3_600_000);
        config.ntp_interval_hours = 72;
        assert!(config.validate().is_ok());
        assert_eq!(config.sync_stale_ms(), 6 * 24 * 3_600_000);
        config.ntp_interval_hours = 0;
        assert!(config.validate().is_ok());
        assert_eq!(
            (config.sync_interval_ms(), config.sync_stale_ms()),
            (None, u64::MAX)
        );
        config.ntp_interval_hours = 2;
        assert!(config.validate().is_err());
        // Settings saved before the setting existed sync hourly.
        let mut json = [0u8; 2048];
        let n = serde_json_core::to_slice(&Config::default(), &mut json).unwrap();
        let text = core::str::from_utf8(&json[..n])
            .unwrap()
            .replace(",\"ntp_interval_hours\":1", "");
        assert!(!text.contains("ntp_interval"));
        let mut scratch = [0u8; 2048];
        let (old, _) =
            serde_json_core::from_slice_escaped::<Config>(text.as_bytes(), &mut scratch).unwrap();
        assert_eq!(old, Config::default());
    }
    #[test]
    fn new_credentials_stay_unverified_until_a_time_sync() {
        // Settings from before the flag existed count as proven.
        let old = Settings {
            wifi_verified: true,
            ..Settings::default()
        };
        let mut json = [0u8; 4096];
        let n = serde_json_core::to_slice(&old, &mut json).unwrap();
        let text = core::str::from_utf8(&json[..n]).unwrap();
        let without = text.replace(",\"wifi_verified\":true", "");
        assert_ne!(without, text);
        let (decoded, _) = serde_json_core::from_str::<Settings>(&without).unwrap();
        assert!(decoded.wifi_verified);

        let mut app = App::new(Settings::default(), 0);
        let credentials = Credentials {
            ssid: "Home".try_into().unwrap(),
            password: "correct horse".try_into().unwrap(),
        };
        let version = app.set_credentials(credentials).unwrap();
        app.saved(version, true);
        app.tick(0, 1);
        assert!(!app.settings.wifi_verified);
        let version = app.wifi_verified().unwrap().unwrap();
        app.saved(version, true);
        app.tick(0, 2);
        assert!(app.settings.wifi_verified);
        // Later syncs change nothing.
        assert_eq!(app.wifi_verified().unwrap(), None);
    }
}
