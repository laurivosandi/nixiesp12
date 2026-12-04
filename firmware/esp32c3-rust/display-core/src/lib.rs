#![no_std]

pub mod timezone;
use heapless::{String, Vec};
use serde::{Deserialize, Serialize};

pub const FRAME_US: u32 = 20_000;
pub const MIN_PHASE_US: u32 = 500;
pub const BLANK: u64 = 0x787878787878;
pub const MAX_SOURCES: usize = 8;
pub type SourceId = String<24>;
/// Reading source fed by the weather fetcher.
pub const OUTDOOR: &str = "outdoor";
/// Wall-clock times accepted from NTP or simulation: UTC years 2000..2100.
pub const VALID_EPOCH_SECONDS: core::ops::RangeInclusive<i64> = 946_684_800..=4_102_444_800;

pub fn text<const N: usize>(s: &str) -> String<N> {
    String::try_from(s).expect("internal string exceeds capacity")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Time,
    Date,
    Number,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rotation {
    pub source: SourceId,
    pub format: Format,
    pub seconds: u16,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeatherConfig {
    pub enabled: bool,
    pub latitude: f32,
    pub longitude: f32,
    pub max_age_minutes: u16,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub hour_format: u8,
    pub brightness: u8,
    pub night_brightness: u8,
    pub night_start: u8,
    pub night_end: u8,
    pub blend_ms: u16,
    pub timezone: String<95>,
    #[serde(default)]
    pub dst: timezone::DstMode,
    #[serde(default = "location_timezone_default")]
    pub timezone_from_location: bool,
    pub ntp_server: String<95>,
    pub rotations: Vec<Rotation, 8>,
    pub weather: WeatherConfig,
}

fn location_timezone_default() -> bool {
    true
}

impl Default for Config {
    fn default() -> Self {
        let mut rotations = Vec::new();
        for (source, format, seconds) in [
            ("time", Format::Time, 10),
            ("date", Format::Date, 3),
            (OUTDOOR, Format::Number, 5),
        ] {
            rotations
                .push(Rotation {
                    source: text(source),
                    format,
                    seconds,
                    enabled: true,
                })
                .unwrap();
        }
        Self {
            hour_format: 24,
            brightness: 100,
            night_brightness: 15,
            night_start: 22,
            night_end: 6,
            blend_ms: 200,
            timezone: text("Europe/Tallinn"),
            dst: timezone::DstMode::Automatic,
            timezone_from_location: true,
            ntp_server: text("ee.pool.ntp.org"),
            rotations,
            weather: WeatherConfig {
                enabled: true,
                latitude: 59.303,
                longitude: 24.413,
                max_age_minutes: 60,
            },
        }
    }
}

impl Config {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !matches!(self.hour_format, 12 | 24) {
            return Err("hour_format must be 12 or 24");
        }
        if self.brightness > 100 || self.night_brightness > 100 {
            return Err("brightness must be 0..100");
        }
        if self.night_start > 23 || self.night_end > 23 || self.blend_ms > 400 {
            return Err("invalid schedule or blend duration");
        }
        if timezone::Timezone::parse(&self.timezone).is_none() {
            return Err("unknown timezone");
        }
        if self.ntp_server.is_empty()
            || !self
                .ntp_server
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
        {
            return Err("invalid NTP hostname");
        }
        if self.rotations.is_empty() {
            return Err("at least one rotation is required");
        }
        for r in &self.rotations {
            if r.seconds == 0
                || r.seconds > 3600
                || r.source.is_empty()
                || !r
                    .source
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                return Err("invalid rotation");
            }
            if (r.format == Format::Time && r.source != "time")
                || (r.format == Format::Date && r.source != "date")
            {
                return Err("calendar sources require matching formats");
            }
        }
        let w = &self.weather;
        if !w.latitude.is_finite()
            || !w.longitude.is_finite()
            || w.latitude < -90.
            || w.latitude > 90.
            || w.longitude < -180.
            || w.longitude > 180.
            || !(15..=1440).contains(&w.max_age_minutes)
        {
            return Err("invalid weather location or maximum age");
        }
        Ok(())
    }
}

pub fn is_night(hour: u8, start: u8, end: u8) -> bool {
    if start == end {
        false
    } else if start < end {
        hour >= start && hour < end
    } else {
        hour >= start || hour < end
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reading {
    pub source: SourceId,
    pub value_centi: i32,
    pub unit: String<12>,
    pub sampled_at: i64,
    pub received_ms: u64,
    pub max_age_ms: u64,
    pub valid: bool,
}
impl Reading {
    pub fn fresh(&self, epoch: i64, now_ms: u64) -> bool {
        self.valid
            && self.sampled_at <= epoch + 120
            && epoch.saturating_sub(self.sampled_at) <= (self.max_age_ms / 1000) as i64
            && now_ms.saturating_sub(self.received_ms) <= self.max_age_ms
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Frame {
    pub digits: String<6>,
    /// Individual lamps: left bottom, left top, right bottom, right top.
    pub colons: u8,
    pub brightness: u8,
    pub dimmed: bool,
    pub stale: bool,
    pub source: SourceId,
    pub unit: String<12>,
    pub negative: bool,
    pub state: u64,
}
impl Default for Frame {
    fn default() -> Self {
        Self {
            digits: text("      "),
            colons: 0,
            brightness: 100,
            dimmed: false,
            stale: false,
            source: text("time"),
            unit: String::new(),
            negative: false,
            state: BLANK,
        }
    }
}

pub fn encode(digits: &str, colons: u8) -> u64 {
    const CODE: [u8; 10] = [11, 9, 12, 8, 0, 4, 1, 3, 2, 10];
    let mut word = 0;
    for (i, b) in digits.bytes().take(6).enumerate() {
        let code = if b.is_ascii_digit() {
            CODE[(b - b'0') as usize]
        } else {
            15
        };
        word |= (code as u64) << (3 + 8 * (5 - i));
    }
    for (bit, shift) in [(1, 33), (2, 34), (4, 17), (8, 18)] {
        if colons & bit != 0 {
            word |= 1 << shift;
        }
    }
    word
}

fn pair(d: &mut [u8; 6], at: usize, n: u8) {
    d[at] = b'0' + n / 10;
    d[at + 1] = b'0' + n % 10;
}

pub fn render(c: &Config, readings: &[Reading], epoch_ms: i64, now_ms: u64, stale: bool) -> Frame {
    let epoch = epoch_ms.div_euclid(1000);
    let local = timezone::Timezone::parse(&c.timezone)
        .unwrap_or_default()
        .local_with_dst(epoch, c.dst);
    render_local(c, readings, local, epoch_ms, now_ms, stale)
}

pub fn render_local(
    c: &Config,
    readings: &[Reading],
    local: timezone::Calendar,
    epoch_ms: i64,
    now_ms: u64,
    stale: bool,
) -> Frame {
    let epoch = epoch_ms.div_euclid(1000);
    let dimmed = is_night(local.hour, c.night_start, c.night_end);
    let available = |r: &&Rotation| {
        r.enabled
            && (r.format != Format::Number
                || readings.iter().any(|v| {
                    v.source == r.source
                        && v.fresh(epoch, now_ms)
                        && v.value_centi.unsigned_abs() <= 999999
                }))
    };
    let total: u64 = c
        .rotations
        .iter()
        .filter(available)
        .map(|r| r.seconds as u64 * 1000)
        .sum();
    let mut position = if total == 0 { 0 } else { now_ms % total };
    let chosen = c.rotations.iter().filter(available).find(|r| {
        let duration = r.seconds as u64 * 1000;
        if position < duration {
            true
        } else {
            position -= duration;
            false
        }
    });
    let mut frame = Frame {
        dimmed,
        brightness: if dimmed {
            c.night_brightness
        } else {
            c.brightness
        },
        ..Frame::default()
    };
    if frame.brightness < 3 {
        frame.brightness = 0;
    }
    if frame.brightness > 97 {
        frame.brightness = 100;
    }
    let mut digits = [b' '; 6];
    let format = chosen.map_or(Format::Time, |r| r.format);
    frame.source = chosen.map_or_else(|| text("time"), |r| r.source.clone());
    match format {
        Format::Time => {
            let mut h = local.hour;
            if c.hour_format == 12 {
                h %= 12;
                if h == 0 {
                    h = 12;
                }
            }
            pair(&mut digits, 0, h);
            pair(&mut digits, 2, local.minute);
            pair(&mut digits, 4, local.second);
            frame.colons = if epoch_ms.rem_euclid(1000) < 500 {
                15
            } else {
                0
            };
            frame.stale = stale;
        }
        Format::Date => {
            pair(&mut digits, 0, local.year.rem_euclid(100) as u8);
            pair(&mut digits, 2, local.month);
            pair(&mut digits, 4, local.day);
            frame.colons = 1 | 4;
            frame.stale = stale;
        }
        Format::Number => {
            if let Some(reading) = readings
                .iter()
                .find(|r| r.source == frame.source && r.fresh(epoch, now_ms))
            {
                let mut n = reading.value_centi.unsigned_abs();
                for i in (0..6).rev() {
                    digits[i] = b'0' + (n % 10) as u8;
                    n /= 10;
                }
                // Keep one integer digit and two decimals, blank insignificant leading zeros.
                for digit in &mut digits[..3] {
                    if *digit == b'0' {
                        *digit = b' ';
                    } else {
                        break;
                    }
                }
                frame.negative = reading.value_centi < 0;
                frame.colons = 4 | if frame.negative { 2 } else { 0 };
                frame.unit = reading.unit.clone();
            }
        }
    }
    if frame.stale && epoch_ms.rem_euclid(1000) >= 500 {
        digits.fill(b' ');
        frame.colons = 0;
    }
    frame.digits = String::try_from(core::str::from_utf8(&digits).unwrap()).unwrap();
    frame.state = encode(&frame.digits, frame.colons);
    frame
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Phase {
    pub word: u64,
    pub until_us: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Plan {
    pub phases: [Phase; 3],
    pub len: usize,
}
impl Plan {
    pub fn word_at(&self, offset: u32) -> (u64, u32) {
        for p in &self.phases[..self.len] {
            if offset < p.until_us {
                return (p.word, p.until_us);
            }
        }
        (self.phases[self.len - 1].word, FRAME_US)
    }
}

/// Quantize away phases too short to execute safely; never exceed the frame budget.
pub fn plan(current: &Frame, previous: &Frame, mix: u16) -> Plan {
    let mut result = Plan {
        phases: [Phase::default(); 3],
        len: 0,
    };
    let visible = FRAME_US * current.brightness as u32 / 100;
    let quantize = |v: u32| {
        if v < MIN_PHASE_US {
            0
        } else if FRAME_US - v < MIN_PHASE_US {
            FRAME_US
        } else {
            v
        }
    };
    let visible = quantize(visible);
    let old = if current.brightness == 100 && current.state != previous.state {
        quantize(FRAME_US * (1000 - mix.min(1000)) as u32 / 1000)
    } else {
        0
    };
    let mut append = |word, until_us| {
        result.phases[result.len] = Phase { word, until_us };
        result.len += 1;
    };
    if old > 0 {
        append(previous.state, old);
    }
    if visible > old {
        append(current.state, visible);
    }
    if visible < FRAME_US {
        append(BLANK, FRAME_US);
    }
    result
}

#[derive(Clone, Debug, Default)]
pub struct Engine {
    pub current: Frame,
    pub previous: Frame,
    started_ms: u64,
    initialized: bool,
    transitioning: bool,
}
impl Engine {
    pub fn update(&mut self, next: Frame, now_ms: u64, blend_ms: u16) -> u16 {
        if !self.initialized
            || next.source != self.current.source
            || next.negative != self.current.negative
            || next.unit != self.current.unit
        {
            self.current = next.clone();
            self.previous = next;
            self.initialized = true;
            self.transitioning = false;
            return 1000;
        }
        if next.digits != self.current.digits {
            self.previous = self.current.clone();
            self.started_ms = now_ms;
            self.transitioning = true;
        }
        self.current = next;
        if blend_ms == 0 || self.current.brightness < 100 || self.current.dimmed {
            self.transitioning = false;
        }
        if !self.transitioning {
            return 1000;
        }
        let mix =
            (now_ms.saturating_sub(self.started_ms) * 1000 / blend_ms as u64).min(1000) as u16;
        if mix == 1000 {
            self.transitioning = false;
        }
        mix
    }
}

/// A complete 48-bit transfer followed by a latch. Scheduling cannot latch a partial word.
pub trait Pins {
    fn clock(&mut self, high: bool);
    fn data(&mut self, high: bool);
    fn latch(&mut self, high: bool);
    /// Electrical setup/hold delay; native recording sinks need no physical delay.
    fn settle(&mut self) {}
}
pub fn shift_latch(pins: &mut impl Pins, word: u64) {
    pins.latch(false);
    // Existing firmware sends the most significant of the six bytes first, MSB first.
    for byte in word.to_be_bytes().iter().skip(2) {
        for bit in (0..8).rev() {
            pins.clock(false);
            pins.data(byte & (1 << bit) != 0);
            pins.settle();
            pins.clock(true);
            pins.settle();
        }
    }
    pins.latch(true);
    pins.settle();
    pins.latch(false);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sign_changes_are_atomic_and_blending_uses_monotonic_time() {
        let mut e = Engine::default();
        let a = Frame {
            digits: text("   240"),
            source: text("outdoor"),
            state: 1,
            ..Frame::default()
        };
        assert_eq!(e.update(a.clone(), 0, 200), 1000);
        let mut b = a.clone();
        b.digits = text("   250");
        b.state = 2;
        assert_eq!(e.update(b.clone(), 1000, 200), 0);
        assert_eq!(e.update(b.clone(), 1100, 200), 500);
        let mut negative = b.clone();
        negative.negative = true;
        negative.state = 3;
        assert_eq!(e.update(negative.clone(), 1120, 200), 1000);
        assert_eq!(e.previous, negative);
    }
    #[test]
    fn default_config_and_schedules() {
        assert!(Config::default().validate().is_ok());
        assert!(is_night(23, 22, 6));
        assert!(is_night(5, 22, 6));
        assert!(!is_night(6, 22, 6));
        assert!(is_night(13, 9, 17));
        assert!(!is_night(13, 9, 9));
    }
    #[test]
    fn temperature_sign_fraction_and_expiry() {
        let mut c = Config::default();
        c.rotations.retain(|r| r.source == "outdoor");
        let v = Reading {
            source: text("outdoor"),
            value_centi: -240,
            unit: text("C"),
            sampled_at: 1000,
            received_ms: 0,
            max_age_ms: 60000,
            valid: true,
        };
        let f = render(&c, core::slice::from_ref(&v), 1000000, 0, false);
        assert_eq!(f.digits, "   240");
        assert!(f.negative);
        assert_eq!(f.colons, 6);
        assert_eq!(render(&c, &[v], 1061000, 61000, false).source, "time");
    }
    #[test]
    fn phases_never_overrun_or_have_short_intervals() {
        let previous = Frame {
            state: 0,
            ..Frame::default()
        };
        for brightness in 0..=100 {
            for mix in 0..=1000 {
                let f = Frame {
                    brightness,
                    state: 1,
                    ..Frame::default()
                };
                let p = plan(&f, &previous, mix);
                assert!((1..=3).contains(&p.len));
                let mut last = 0;
                for phase in &p.phases[..p.len] {
                    assert!(phase.until_us - last >= MIN_PHASE_US);
                    last = phase.until_us;
                }
                assert_eq!(last, FRAME_US);
            }
        }
    }
    #[test]
    fn original_encoding_and_shift_order() {
        assert_eq!(encode("      ", 0), BLANK);
        struct Recorder {
            bits: Vec<bool, 48>,
            current: bool,
            latches: u8,
        }
        impl Pins for Recorder {
            fn clock(&mut self, h: bool) {
                if h {
                    self.bits.push(self.current).unwrap();
                }
            }
            fn data(&mut self, h: bool) {
                self.current = h;
            }
            fn latch(&mut self, h: bool) {
                if h {
                    assert_eq!(self.bits.len(), 48);
                    self.latches += 1;
                }
            }
        }
        let mut r = Recorder {
            bits: Vec::new(),
            current: false,
            latches: 0,
        };
        shift_latch(&mut r, 0x010203040580);
        assert_eq!(
            &r.bits[..8],
            &[false, false, false, false, false, false, false, true]
        );
        assert_eq!(r.latches, 1);
    }
}
