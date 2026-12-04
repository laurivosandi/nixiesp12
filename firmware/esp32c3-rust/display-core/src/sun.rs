//! Sunrise and sunset from coordinates, using the low-precision solar position formulas
//! from the Astronomical Almanac (within a minute or two at mid latitudes).
use libm::{acosf, asinf, atan2f, cosf, fmodf, sinf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sun {
    /// Unix seconds of sunrise and sunset.
    Rises { rise: i64, set: i64 },
    /// Midnight sun: no sunset on this day.
    AlwaysUp,
    /// Polar night: no sunrise on this day.
    AlwaysDown,
}

fn wrap(x: f32, m: f32) -> f32 {
    let r = fmodf(x, m);
    if r < 0.0 { r + m } else { r }
}

/// Sunrise and sunset of the solar day containing `epoch` at the given coordinates.
pub fn times(epoch: i64, latitude: f32, longitude: f32) -> Sun {
    let shift = (longitude * 240.0) as i64; // Seconds of solar time per degree east.
    let day = (epoch + shift).div_euclid(86_400);
    let noon = day * 86_400 + 43_200 - shift;
    // Days from J2000.0 (2000-01-01 12:00 UTC).
    let n = (noon - 946_728_000) as f32 / 86_400.0;
    let rad = core::f32::consts::PI / 180.0;
    let mean_longitude = wrap(280.460 + 0.985_647_4 * n, 360.0);
    let anomaly = wrap(357.528 + 0.985_600_3 * n, 360.0) * rad;
    let ecliptic = (mean_longitude + 1.915 * sinf(anomaly) + 0.020 * sinf(2.0 * anomaly)) * rad;
    let obliquity = (23.439 - 0.000_000_4 * n) * rad;
    let declination = asinf(sinf(obliquity) * sinf(ecliptic));
    let ascension = atan2f(cosf(obliquity) * sinf(ecliptic), cosf(ecliptic)) / rad;
    // Equation of time: apparent minus mean solar time, 4 minutes per degree.
    let equation = wrap(mean_longitude - ascension + 180.0, 360.0) - 180.0;
    let noon = noon - (equation * 240.0) as i64;
    let latitude = latitude * rad;
    // The sun's centre 0.833° below the horizon: refraction plus the solar radius.
    let cos_hour = (sinf(-0.833 * rad) - sinf(latitude) * sinf(declination))
        / (cosf(latitude) * cosf(declination));
    if cos_hour > 1.0 {
        Sun::AlwaysDown
    } else if cos_hour < -1.0 {
        Sun::AlwaysUp
    } else {
        let half = (acosf(cos_hour) / rad * 240.0) as i64;
        Sun::Rises {
            rise: noon - half,
            set: noon + half,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Unix seconds for a UTC date and time.
    fn utc(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> i64 {
        chrono::NaiveDate::from_ymd_opt(year, month, day)
            .unwrap()
            .and_hms_opt(hour, minute, 0)
            .unwrap()
            .and_utc()
            .timestamp()
    }
    #[test]
    fn tallinn_solstices_match_published_times() {
        // Expected Tallinn times, to within three minutes: 21 Jun 2026 04:02/22:43 EEST and
        // 21 Dec 2026 09:17/15:21 EET.
        for (date, rise, set) in [
            ((2026, 6, 21), (1, 2), (19, 43)),
            ((2026, 12, 21), (7, 17), (13, 21)),
        ] {
            let (y, m, d) = date;
            let Sun::Rises { rise: r, set: s } = times(utc(y, m, d, 12, 0), 59.437, 24.745) else {
                panic!("the sun rises in Tallinn");
            };
            assert!(
                (r - utc(y, m, d, rise.0, rise.1)).abs() <= 180,
                "sunrise {date:?}"
            );
            assert!(
                (s - utc(y, m, d, set.0, set.1)).abs() <= 180,
                "sunset {date:?}"
            );
        }
    }
    #[test]
    fn polar_day_and_night() {
        assert_eq!(times(utc(2026, 6, 21, 12, 0), 69.65, 18.96), Sun::AlwaysUp);
        assert_eq!(
            times(utc(2026, 12, 21, 12, 0), 69.65, 18.96),
            Sun::AlwaysDown
        );
    }
}
