//! Offline IANA timezone rules, plus explicit DST policy and cached forced offsets.
#[path = "timezone_posix.rs"]
mod posix;
use chrono::{DateTime, TimeZone as _, Utc};
use chrono_tz::{OffsetComponents, Tz};
use heapless::String;
pub use posix::{Calendar, calendar, days};
use serde::{Deserialize, Serialize};

pub const NAMES_JSON: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/timezones.json"));
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DstMode {
    #[default]
    Automatic,
    On,
    Off,
}
#[derive(Clone, Copy, Debug)]
pub enum Timezone {
    Iana(Tz),
    Posix(posix::Timezone),
}
impl Default for Timezone {
    fn default() -> Self {
        Self::Iana(chrono_tz::UTC)
    }
}
impl Timezone {
    pub fn parse(name: &str) -> Option<Self> {
        name.parse::<Tz>()
            .ok()
            .map(Self::Iana)
            .or_else(|| posix::Timezone::parse(name).map(Self::Posix))
    }
    fn components(zone: Tz, epoch: i64) -> (i32, i32) {
        let Some(utc) = DateTime::<Utc>::from_timestamp(epoch, 0) else {
            return (0, 0);
        };
        let offset = zone.offset_from_utc_datetime(&utc.naive_utc());
        (
            offset.base_utc_offset().num_seconds() as i32,
            offset.dst_offset().num_seconds() as i32,
        )
    }
    pub fn local(self, epoch: i64) -> Calendar {
        match self {
            Self::Posix(zone) => zone.local(epoch),
            Self::Iana(zone) => {
                let (base, dst) = Self::components(zone, epoch);
                calendar(epoch + base as i64 + dst as i64)
            }
        }
    }
    fn forced_offset(self, epoch: i64, mode: DstMode) -> i32 {
        match self {
            Self::Posix(zone) => {
                let (standard, daylight) = zone.offsets();
                if mode == DstMode::On {
                    daylight
                } else {
                    standard
                }
            }
            Self::Iana(zone) => {
                let (base, current) = Self::components(zone, epoch);
                let year = calendar(epoch).year;
                let mut low = current.min(0);
                let mut high = current.max(0);
                // Include winter/summer and unusual 30-minute or negative DST.
                // Political base-offset changes do not become synthetic DST shifts.
                for month in 1..=12 {
                    for day in [1, 15] {
                        let (_, dst) =
                            Self::components(zone, days(year, month, day) * 86400 + 43200);
                        low = low.min(dst);
                        high = high.max(dst);
                    }
                }
                base + if mode == DstMode::On { high } else { low }
            }
        }
    }
    pub fn local_with_dst(self, epoch: i64, mode: DstMode) -> Calendar {
        if mode == DstMode::Automatic {
            self.local(epoch)
        } else {
            calendar(epoch + self.forced_offset(epoch, mode) as i64)
        }
    }
}
#[derive(Default)]
pub struct Cache {
    name: String<95>,
    mode: DstMode,
    year: i32,
    zone: Option<Timezone>,
    forced: i32,
    base: i32,
}
impl Cache {
    pub fn local(&mut self, name: &str, mode: DstMode, epoch: i64) -> Calendar {
        let year = calendar(epoch).year;
        let zone = if self.name != name {
            Timezone::parse(name).unwrap_or_default()
        } else {
            self.zone.unwrap_or_default()
        };
        let base = if mode == DstMode::Automatic {
            0
        } else {
            match zone {
                Timezone::Iana(tz) => Timezone::components(tz, epoch).0,
                Timezone::Posix(tz) => tz.offsets().0,
            }
        };
        if self.zone.is_none()
            || self.name != name
            || self.mode != mode
            || self.year != year
            || self.base != base
        {
            self.name = String::try_from(name).unwrap_or_default();
            self.mode = mode;
            self.year = year;
            self.base = base;
            let zone = Timezone::parse(name).unwrap_or_default();
            self.forced = if mode == DstMode::Automatic {
                0
            } else {
                zone.forced_offset(epoch, mode)
            };
            self.zone = Some(zone);
        }
        if mode == DstMode::Automatic {
            self.zone.unwrap_or_default().local(epoch)
        } else {
            calendar(epoch + self.forced as i64)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn iana_and_dst_override() {
        let tz = Timezone::parse("Europe/Tallinn").unwrap();
        let jan = days(2026, 1, 15) * 86400;
        let jul = days(2026, 7, 15) * 86400;
        assert_eq!(tz.local(jan).hour, 2);
        assert_eq!(tz.local(jul).hour, 3);
        assert_eq!(tz.local_with_dst(jan, DstMode::On).hour, 3);
        assert_eq!(tz.local_with_dst(jul, DstMode::Off).hour, 2);
    }
    #[test]
    fn southern_half_hour_and_no_dst() {
        let tz = Timezone::parse("Australia/Lord_Howe").unwrap();
        let epoch = days(2026, 7, 15) * 86400;
        assert_eq!(tz.local_with_dst(epoch, DstMode::Off).minute, 30);
        assert_eq!(tz.local_with_dst(epoch, DstMode::On).minute, 0);
        let no_dst = Timezone::parse("Asia/Kolkata").unwrap();
        assert_eq!(no_dst.local_with_dst(epoch, DstMode::On).minute, 30);
        assert_eq!(no_dst.local_with_dst(epoch, DstMode::Off).hour, 5);
    }
    #[test]
    fn negative_dst_and_cache() {
        let tz = Timezone::parse("Europe/Dublin").unwrap();
        let epoch = days(2026, 7, 15) * 86400;
        assert_eq!(tz.local_with_dst(epoch, DstMode::Off).hour, 0);
        assert_eq!(tz.local_with_dst(epoch, DstMode::On).hour, 1);
        let mut cache = Cache::default();
        for mode in [DstMode::Automatic, DstMode::On, DstMode::Off] {
            assert_eq!(
                cache.local("Europe/Dublin", mode, epoch).hour,
                tz.local_with_dst(epoch, mode).hour
            );
        }
    }
}
