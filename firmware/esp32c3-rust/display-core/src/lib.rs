#![no_std]

pub mod sun;
pub mod timezone;
use heapless::{String, Vec};
use serde::{Deserialize, Serialize};

/// One latched word on the I2S output: 48 bit clocks at 8/3 MHz.
pub const WORD_US: u32 = 18;
/// Words per PWM frame. DMA replays the frame until the plan changes.
pub const FRAME_WORDS: usize = 256;
/// PWM frame: 4.608 ms, about 217 Hz.
pub const FRAME_US: u32 = WORD_US * FRAME_WORDS as u32;
/// I2S DMA bytes per frame: three 16-bit TDM channels per word.
pub const FRAME_BYTES: usize = FRAME_WORDS * 6;
/// Shortest phase: one word.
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
    /// Hour 0..23, or `SUN` for sunset.
    pub night_start: u8,
    /// Hour 0..23, or `SUN` for sunrise.
    pub night_end: u8,
    /// Day/night brightness ramp, centred on each boundary.
    pub night_fade_minutes: u8,
    pub blend_ms: u16,
    pub timezone: String<95>,
    pub dst: timezone::DstMode,
    pub timezone_from_location: bool,
    pub ntp_server: String<95>,
    pub rotations: Vec<Rotation, 8>,
    pub weather: WeatherConfig,
}

/// `night_start`/`night_end` value for sunset/sunrise at the weather location.
pub const SUN: u8 = 24;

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
            night_brightness: 50,
            night_start: SUN,
            night_end: SUN,
            night_fade_minutes: 30,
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
        if self.night_start > SUN
            || self.night_end > SUN
            || self.night_fade_minutes > 60
            || self.blend_ms > 400
        {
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

/// How far into the night `epoch` is: 0 for day, 1000 for night, ramping linearly over
/// `night_fade_minutes` centred on each boundary. Hours are local; `SUN` boundaries use
/// sunset and sunrise at the weather location. Equal boundaries mean no night.
pub fn night_level(c: &Config, epoch: i64, local: &timezone::Calendar) -> u16 {
    const DAY: i64 = 86_400;
    let local_seconds = local.hour as i64 * 3600 + local.minute as i64 * 60 + local.second as i64;
    let offset = (local_seconds - epoch.rem_euclid(DAY) + DAY / 2).rem_euclid(DAY) - DAY / 2;
    let sun = (c.night_start == SUN || c.night_end == SUN)
        .then(|| sun::times(epoch, c.weather.latitude, c.weather.longitude));
    let boundary = |hour: u8, pick: fn(i64, i64) -> i64| match (hour, sun) {
        (SUN, Some(sun::Sun::Rises { rise, set })) => {
            Ok((pick(rise, set) + offset).rem_euclid(DAY))
        }
        (SUN, Some(sun::Sun::AlwaysUp)) => Err(0),
        (SUN, _) => Err(1000),
        (hour, _) => Ok(hour as i64 * 3600),
    };
    let (start, end) = match (
        boundary(c.night_start, |_, set| set),
        boundary(c.night_end, |rise, _| rise),
    ) {
        (Ok(start), Ok(end)) => (start, end),
        (Err(level), _) | (_, Err(level)) => return level,
    };
    if start == end {
        return 0;
    }
    // Signed seconds from `x` to now, within half a day.
    let since = |x: i64| (local_seconds - x + DAY / 2).rem_euclid(DAY) - DAY / 2;
    let fade = c.night_fade_minutes as i64 * 60;
    let ramp = |t: i64| ((t + fade / 2) * 1000 / fade.max(1)).clamp(0, 1000) as u16;
    if fade > 0 && since(start).abs() < fade / 2 {
        return ramp(since(start));
    }
    if fade > 0 && since(end).abs() < fade / 2 {
        return 1000 - ramp(since(end));
    }
    let night = if start < end {
        (start..end).contains(&local_seconds)
    } else {
        local_seconds >= start || local_seconds < end
    };
    if night { 1000 } else { 0 }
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
    let level = night_level(c, epoch, &local) as i32;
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
    let (day, night) = (c.brightness as i32, c.night_brightness as i32);
    let mut frame = Frame {
        dimmed: level >= 500,
        brightness: (day + ((night - day) * level + 500).div_euclid(1000)) as u8,
        ..Frame::default()
    };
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
    /// All tubes off for the whole frame.
    pub const BLANK: Plan = Plan::constant(BLANK);
    /// `word` for the whole frame.
    pub const fn constant(word: u64) -> Plan {
        Plan {
            phases: [
                Phase {
                    word,
                    until_us: FRAME_US,
                },
                Phase {
                    word: 0,
                    until_us: 0,
                },
                Phase {
                    word: 0,
                    until_us: 0,
                },
            ],
            len: 1,
        }
    }
    /// The word shown at `time_us` into the frame.
    pub fn word_at(&self, time_us: u32) -> u64 {
        self.phases[..self.len]
            .iter()
            .find(|phase| time_us < phase.until_us)
            .map_or(self.phases[self.len - 1].word, |phase| phase.word)
    }
}

/// Words lit per frame at a brightness setting. Perceived brightness grows roughly with the
/// square root of on-time, so the setting is squared: 50% lights a quarter of the frame.
/// Any non-zero setting lights at least one word.
pub fn lit_words(brightness: u8) -> u32 {
    let b = brightness.min(100) as u32;
    if b == 0 {
        return 0;
    }
    ((FRAME_WORDS as u32 * b * b + 5_000) / 10_000).max(1)
}

/// Phases for one frame, in whole words. A crossfade splits the lit time linearly between
/// old and new digits, so a tube's total light stays constant through the fade. Then blank.
fn plan_words(previous: u64, current: u64, brightness: u8, mix: u16) -> Plan {
    let mut result = Plan {
        phases: [Phase::default(); 3],
        len: 0,
    };
    let lit = lit_words(brightness);
    let old = if current != previous {
        (lit * (1000 - mix.min(1000) as u32) + 500) / 1000
    } else {
        0
    };
    let mut end = 0;
    let mut append = |word, words: u32| {
        if words > 0 {
            end += words;
            result.phases[result.len] = Phase {
                word,
                until_us: end * WORD_US,
            };
            result.len += 1;
        }
    };
    append(previous, old);
    append(current, lit - old);
    append(BLANK, FRAME_WORDS as u32 - lit);
    result
}

/// Everything the output needs to plan any frame itself, so a crossfade advances every PWM
/// frame rather than every application tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Scene {
    pub previous: u64,
    pub current: u64,
    pub brightness: u8,
    pub started_ms: u64,
    /// Zero when no crossfade is running.
    pub blend_ms: u16,
}
impl Scene {
    pub fn mix(&self, now_ms: u64) -> u16 {
        if self.blend_ms == 0 {
            return 1000;
        }
        (now_ms.saturating_sub(self.started_ms) * 1000 / self.blend_ms as u64).min(1000) as u16
    }
    pub fn plan(&self, now_ms: u64) -> Plan {
        plan_words(
            self.previous,
            self.current,
            self.brightness,
            self.mix(now_ms),
        )
    }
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
    /// The current transition for an output that plans its own frames.
    pub fn scene(&self, blend_ms: u16) -> Scene {
        Scene {
            previous: self.previous.state,
            current: self.current.state,
            brightness: self.current.brightness,
            started_ms: self.started_ms,
            blend_ms: if self.transitioning { blend_ms } else { 0 },
        }
    }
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
        if blend_ms == 0 {
            self.transitioning = false;
        }
        if !self.transitioning {
            return 1000;
        }
        let mix = self.scene(blend_ms).mix(now_ms);
        if mix == 1000 {
            self.transitioning = false;
        }
        mix
    }
}

const WORD_MASK: u64 = (1 << 48) - 1;

/// Encode one PWM frame of `plan` as I2S TDM data for DMA replay.
///
/// The I2S bit clock drives SRCLK, data drives SER and the word select pulse drives RCLK,
/// once per 48-bit I2S frame. `offset` is how many bits of a frame the 74HC595s have shifted
/// when WS rises (measured by the boot probe; see `offset_from_probe`). The bitstream is laid
/// out so the 48 bits before every latch are exactly the word for that slot, so changing
/// words never latch a mix of two.
///
/// Each word is three 16-bit channels, sent channel 0 first and most significant bit first,
/// stored little-endian.
pub fn i2s_frame(plan: &Plan, offset: u32, out: &mut [u8]) {
    let words: [u64; FRAME_WORDS] =
        core::array::from_fn(|slot| plan.word_at(slot as u32 * WORD_US));
    i2s_stream(&words, offset, out);
}
fn i2s_stream(words: &[u64; FRAME_WORDS], offset: u32, out: &mut [u8]) {
    let offset = offset % 48;
    for (slot, bytes) in out[..FRAME_BYTES]
        .as_chunks_mut::<6>()
        .0
        .iter_mut()
        .enumerate()
    {
        // Latch `j` happens `offset` bits into slot `j` and takes the 48 bits before it: a
        // slot sends the last `offset` bits of its own word, then the start of the next one.
        let next = words[(slot + 1) % FRAME_WORDS];
        let bits = if offset == 0 {
            next
        } else {
            (words[slot] << (48 - offset) | next >> offset) & WORD_MASK
        };
        for (channel, pair) in bytes.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let sample = (bits >> (32 - 16 * channel)) as u16;
            *pair = sample.to_le_bytes();
        }
    }
}
/// The probe sends a constant `1` encoded with offset 0; the latched word is `1 << offset`.
pub fn offset_from_probe(latched: u64) -> Option<u32> {
    (latched & WORD_MASK)
        .is_power_of_two()
        .then(|| latched.trailing_zeros())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dimmed_frames_crossfade() {
        let mut e = Engine::default();
        let a = Frame {
            digits: text("123456"),
            state: encode("123456", 0),
            brightness: 40,
            dimmed: true,
            ..Frame::default()
        };
        e.update(a.clone(), 0, 200);
        let b = Frame {
            digits: text("123457"),
            state: encode("123457", 0),
            ..a
        };
        assert_eq!(e.update(b, 1000, 200), 0);
        let mix = e.update(e.current.clone(), 1100, 200);
        assert_eq!(mix, 500);
        let p = plan_words(e.previous.state, e.current.state, e.current.brightness, mix);
        assert_eq!(p.len, 3, "old, new, blank");
    }
    #[test]
    fn crossfades_keep_tube_brightness_constant() {
        let (previous, current) = (encode("123456", 5), encode("123457", 5));
        for brightness in [3, 18, 40, 100] {
            let lit = lit_words(brightness);
            let mut last_old = u32::MAX;
            for mix in (0..=1000).step_by(50) {
                let p = plan_words(previous, current, brightness, mix);
                let count = |test: &dyn Fn(u64) -> bool| {
                    (0..FRAME_WORDS as u32)
                        .filter(|slot| test(p.word_at(slot * WORD_US)))
                        .count() as u32
                };
                let tube = |word: u64, i: u32| word >> (3 + 8 * (5 - i)) & 0xf;
                // Tubes 0-4 and both colons stay lit for the whole lit time.
                for i in 0..5 {
                    assert_eq!(count(&|w| tube(w, i) == tube(current, i)), lit);
                }
                assert_eq!(count(&|w| w & (1 << 33 | 1 << 17) != 0), lit);
                // The last tube splits the lit time linearly between old and new.
                let old = count(&|w| tube(w, 5) == tube(previous, 5));
                let new = count(&|w| tube(w, 5) == tube(current, 5));
                assert_eq!(old + new, lit);
                assert!((old as f32 - (lit * (1000 - mix as u32)) as f32 / 1000.0).abs() <= 0.5);
                assert!(old <= last_old);
                last_old = old;
            }
        }
    }
    #[test]
    fn brightness_is_squared_and_never_vanishes() {
        assert_eq!(lit_words(0), 0);
        assert_eq!(lit_words(1), 1);
        assert_eq!(lit_words(50), 64);
        assert_eq!(lit_words(100), FRAME_WORDS as u32);
        assert!((1..=100).all(|b| lit_words(b) >= lit_words(b - 1)));
    }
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
        let level = |start, end, fade, hour: i64, minute: i64| {
            let c = Config {
                night_start: start,
                night_end: end,
                night_fade_minutes: fade,
                timezone: text("UTC"),
                ..Config::default()
            };
            let epoch = 1_796_000_000i64.div_euclid(86_400) * 86_400 + hour * 3600 + minute * 60;
            night_level(
                &c,
                epoch,
                &timezone::Timezone::parse("UTC").unwrap().local(epoch),
            )
        };
        assert_eq!(level(22, 6, 0, 23, 0), 1000);
        assert_eq!(level(22, 6, 0, 5, 59), 1000);
        assert_eq!(level(22, 6, 0, 6, 0), 0);
        assert_eq!(level(9, 17, 0, 13, 0), 1000);
        assert_eq!(level(9, 9, 30, 9, 0), 0, "equal hours: no night");
        // A 30-minute ramp centred on each boundary.
        assert_eq!(level(22, 6, 30, 21, 44), 0);
        assert_eq!(level(22, 6, 30, 21, 45), 0);
        assert_eq!(level(22, 6, 30, 22, 0), 500);
        assert_eq!(level(22, 6, 30, 22, 10), 833);
        assert_eq!(level(22, 6, 30, 22, 15), 1000);
        assert_eq!(level(22, 6, 30, 6, 0), 500);
        assert_eq!(level(22, 6, 30, 6, 15), 0);
    }
    #[test]
    fn sun_schedule_uses_local_sunset_and_sunrise() {
        let c = Config {
            night_fade_minutes: 0,
            weather: WeatherConfig {
                latitude: 59.437,
                longitude: 24.745,
                ..Config::default().weather
            },
            ..Config::default()
        };
        let zone = timezone::Timezone::parse("Europe/Tallinn").unwrap();
        // 21 Dec 2026, UTC: sunrise about 07:17, sunset about 13:21.
        let at = |hour: i64| 1_797_811_200 + hour * 3600;
        let level = |c: &Config, epoch| night_level(c, epoch, &zone.local(epoch));
        assert_eq!(level(&c, at(6)), 1000);
        assert_eq!(level(&c, at(12)), 0);
        assert_eq!(level(&c, at(15)), 1000);
        // Sunset until a fixed 07:00 local (05:00 UTC).
        let fixed = Config {
            night_end: 7,
            ..c.clone()
        };
        assert_eq!(level(&fixed, at(4)), 1000);
        assert_eq!(level(&fixed, at(6)), 0);
        // Polar night: night all day.
        let north = Config {
            weather: WeatherConfig {
                latitude: 78.2,
                ..c.weather.clone()
            },
            ..c
        };
        assert_eq!(level(&north, at(12)), 1000);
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
    fn phases_fill_the_frame_in_whole_words() {
        for brightness in 0..=100 {
            for mix in 0..=1000 {
                let p = plan_words(0, 1, brightness, mix);
                assert!((1..=3).contains(&p.len));
                if (300..=700).contains(&mix) && lit_words(brightness) >= 6 {
                    // Both digits get at least one word once 30% of the lit time is a word.
                    assert_eq!(p.phases[0].word, 0, "old digits shown");
                    assert_eq!(p.phases[1].word, 1, "new digits shown");
                }
                let mut last = 0;
                for phase in &p.phases[..p.len] {
                    assert!(phase.until_us > last && phase.until_us % WORD_US == 0);
                    last = phase.until_us;
                }
                assert_eq!(last, FRAME_US);
            }
        }
    }
    /// Model I2S into a 74HC595 chain: WS rises `offset` bits into every 48-bit frame.
    fn latched(stream: &[u8], offset: usize, frames: usize) -> std::vec::Vec<u64> {
        let bits: std::vec::Vec<u8> = stream
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|pair| {
                let sample = u16::from_le_bytes(*pair);
                (0..16).rev().map(move |bit| (sample >> bit & 1) as u8)
            })
            .collect();
        let mut shift = 0u64;
        let mut out = std::vec::Vec::new();
        for (i, bit) in bits.iter().cycle().take(bits.len() * frames).enumerate() {
            if i % 48 == offset {
                out.push(shift);
            }
            shift = (shift << 1 | *bit as u64) & WORD_MASK;
        }
        out
    }
    extern crate std;

    #[test]
    fn i2s_frames_latch_each_phase_for_its_duration_at_any_ws_offset() {
        let current = Frame {
            state: encode("123456", 0),
            brightness: 100,
            ..Frame::default()
        };
        let previous = Frame {
            state: encode("123455", 0),
            ..current.clone()
        };
        let p = plan_words(previous.state, current.state, current.brightness, 400);
        assert_eq!(p.len, 2, "old, new");
        let dim = plan_words(current.state, current.state, 37, 1000);
        for offset in 0..48 {
            // The probe finds the offset from a constant 1 encoded for offset 0.
            let mut probe = [0u8; FRAME_BYTES];
            i2s_frame(&Plan::constant(1), 0, &mut probe);
            let seen = latched(&probe, offset, 2)[FRAME_WORDS + 3];
            assert_eq!(offset_from_probe(seen), Some(offset as u32));
            for plan in [&p, &dim] {
                let mut frame = [0u8; FRAME_BYTES];
                i2s_frame(plan, offset as u32, &mut frame);
                // Second replay: every latch shows its slot's word, across the wrap too.
                let shown = &latched(&frame, offset, 2)[FRAME_WORDS..];
                for (slot, word) in shown.iter().enumerate() {
                    assert_eq!(*word, plan.word_at(slot as u32 * WORD_US), "slot {slot}");
                }
            }
        }
        // Durations: old for 60% of the frame (153.6 words), new for the rest.
        let words = |state| {
            (0..FRAME_WORDS)
                .filter(|slot| p.word_at(*slot as u32 * WORD_US) == state)
                .count()
        };
        assert_eq!(words(previous.state), 154);
        assert_eq!(words(current.state), 102);
    }
}
