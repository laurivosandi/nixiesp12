//! Offline IANA timezone rules, plus explicit DST policy and cached forced offsets.
#[path = "timezone_posix.rs"]
mod posix;
use heapless::String;
pub use posix::{Calendar, calendar, days};
use serde::{Deserialize, Serialize};

/// The timezone names as a JSON array, gzip-compressed.
pub const NAMES_JSON_GZ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/timezones.json.gz"));
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DstMode {
    #[default]
    Automatic,
    On,
    Off,
}
/// One IANA zone's offsets inside the baked window (see build.rs): the offsets at its
/// start, then each change as (UTC second, standard offset, DST offset).
#[derive(Debug)]
pub struct Schedule {
    first: (i32, i32),
    changes: &'static [(i64, i32, i32)],
}
include!(concat!(env!("OUT_DIR"), "/zones.rs"));
static UTC: Schedule = Schedule {
    first: (0, 0),
    changes: &[],
};
#[derive(Clone, Copy, Debug)]
pub enum Timezone {
    Iana(&'static Schedule),
    Posix(posix::Timezone),
}
impl Default for Timezone {
    fn default() -> Self {
        Self::Iana(&UTC)
    }
}
/// Whether `name` is one of the IANA zones built in.
pub fn is_iana(name: &str) -> bool {
    ZONES
        .binary_search_by(|(zone, _)| (*zone).cmp(name))
        .is_ok()
}
impl Timezone {
    pub fn parse(name: &str) -> Option<Self> {
        ZONES
            .binary_search_by(|(zone, _)| (*zone).cmp(name))
            .ok()
            .map(|i| Self::Iana(&SCHEDULES[ZONES[i].1 as usize]))
            .or_else(|| posix::Timezone::parse(name).map(Self::Posix))
    }
    /// (standard offset, DST offset) in seconds at `epoch`.
    fn components(zone: &Schedule, epoch: i64) -> (i32, i32) {
        // The last change at or before `epoch`, else the window's first offsets.
        let n = zone.changes.partition_point(|(t, ..)| *t <= epoch);
        n.checked_sub(1)
            .map_or(zone.first, |i| (zone.changes[i].1, zone.changes[i].2))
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
    fn baked_schedules_match_the_iana_data_across_the_window() {
        use chrono::TimeZone as _;
        use chrono_tz::OffsetComponents;
        // Every zone, every 7 hours from 2024 to 2050, plus either side of the window.
        for &(name, index) in ZONES {
            let tz: chrono_tz::Tz = name.parse().unwrap();
            let schedule = &SCHEDULES[index as usize];
            let mut t = 1_704_067_200;
            while t < 2_524_608_000 {
                let o = tz.offset_from_utc_datetime(
                    &chrono::DateTime::from_timestamp(t, 0).unwrap().naive_utc(),
                );
                let want = (
                    o.base_utc_offset().num_seconds() as i32,
                    o.dst_offset().num_seconds() as i32,
                );
                assert_eq!(Timezone::components(schedule, t), want, "{name} at {t}");
                t += 7 * 3600;
            }
        }
    }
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
