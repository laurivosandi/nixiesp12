//! Portable POSIX TZ subset: fixed offsets and explicit Mmonth.week.weekday DST rules.
//! Reject unsupported rules rather than silently using a different timezone.
#[derive(Clone, Copy, Debug, Default)]
pub struct Calendar {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}
#[derive(Clone, Copy, Debug)]
struct Rule {
    month: u8,
    week: u8,
    weekday: u8,
    second: i32,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Timezone {
    standard: i32,
    daylight: i32,
    rules: Option<(Rule, Rule)>,
}

fn number(s: &str, at: &mut usize) -> Option<i32> {
    let start = *at;
    let mut v = 0i32;
    while let Some(b) = s.as_bytes().get(*at) {
        if !b.is_ascii_digit() {
            break;
        }
        v = v.checked_mul(10)?.checked_add((b - b'0') as i32)?;
        *at += 1;
    }
    if *at == start { None } else { Some(v) }
}
fn name(s: &str, at: &mut usize) -> Option<()> {
    let start = *at;
    if s.as_bytes().get(*at) == Some(&b'<') {
        *at += 1;
        let n = *at;
        while s
            .as_bytes()
            .get(*at)
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'+' || *b == b'-')
        {
            *at += 1;
        }
        if *at == n || s.as_bytes().get(*at) != Some(&b'>') {
            return None;
        }
        *at += 1;
    } else {
        while s.as_bytes().get(*at).is_some_and(u8::is_ascii_alphabetic) {
            *at += 1;
        }
        if *at - start < 3 {
            return None;
        }
    }
    Some(())
}
fn offset(s: &str, at: &mut usize) -> Option<i32> {
    let sign = match s.as_bytes().get(*at) {
        Some(b'-') => {
            *at += 1;
            -1
        }
        Some(b'+') => {
            *at += 1;
            1
        }
        _ => 1,
    };
    let hour = number(s, at)?;
    let mut minute = 0;
    let mut second = 0;
    if s.as_bytes().get(*at) == Some(&b':') {
        *at += 1;
        minute = number(s, at)?;
        if s.as_bytes().get(*at) == Some(&b':') {
            *at += 1;
            second = number(s, at)?;
        }
    }
    if hour > 24 || minute > 59 || second > 59 {
        return None;
    }
    Some(sign * (hour * 3600 + minute * 60 + second))
}
fn rule(s: &str) -> Option<Rule> {
    let mut at = 0;
    if !s.starts_with('M') {
        return None;
    }
    at += 1;
    let month = number(s, &mut at)?;
    if s.as_bytes().get(at) != Some(&b'.') {
        return None;
    }
    at += 1;
    let week = number(s, &mut at)?;
    if s.as_bytes().get(at) != Some(&b'.') {
        return None;
    }
    at += 1;
    let weekday = number(s, &mut at)?;
    let second = if s.as_bytes().get(at) == Some(&b'/') {
        at += 1;
        offset(s, &mut at)?
    } else {
        7200
    };
    if at != s.len()
        || !(1..=12).contains(&month)
        || !(1..=5).contains(&week)
        || !(0..=6).contains(&weekday)
    {
        return None;
    }
    Some(Rule {
        month: month as u8,
        week: week as u8,
        weekday: weekday as u8,
        second,
    })
}

impl Timezone {
    pub fn parse(s: &str) -> Option<Self> {
        let mut at = 0;
        name(s, &mut at)?;
        let standard = -offset(s, &mut at)?;
        if at == s.len() {
            return Some(Self {
                standard,
                daylight: standard,
                rules: None,
            });
        }
        name(s, &mut at)?;
        let daylight = if s.as_bytes().get(at) == Some(&b',') {
            standard + 3600
        } else {
            -offset(s, &mut at)?
        };
        if s.as_bytes().get(at) != Some(&b',') {
            return None;
        }
        at += 1;
        let (start, end) = s[at..].split_once(',')?;
        Some(Self {
            standard,
            daylight,
            rules: Some((rule(start)?, rule(end)?)),
        })
    }
    pub fn local(self, epoch: i64) -> Calendar {
        let year = calendar(epoch + self.standard as i64).year;
        let dst = if let Some((start, end)) = self.rules {
            let a = transition(year, start) - self.standard as i64;
            let b = transition(year, end) - self.daylight as i64;
            if a < b {
                epoch >= a && epoch < b
            } else {
                epoch >= a || epoch < b
            }
        } else {
            false
        };
        calendar(epoch + if dst { self.daylight } else { self.standard } as i64)
    }
}

// Gregorian civil calendar algorithms, with Euclidean division for pre-epoch dates.
pub fn days(year: i32, month: u8, day: u8) -> i64 {
    let y = year as i64 - if month <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = month as i64 + if month > 2 { -3 } else { 9 };
    let doy = (153 * m + 2) / 5 + day as i64 - 1;
    era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468
}
pub fn calendar(epoch: i64) -> Calendar {
    let d = epoch.div_euclid(86400) + 719468;
    let era = d.div_euclid(146097);
    let doe = d - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if month <= 2 { 1 } else { 0 };
    let sec = epoch.rem_euclid(86400);
    Calendar {
        year: year as i32,
        month: month as u8,
        day: day as u8,
        hour: (sec / 3600) as u8,
        minute: (sec / 60 % 60) as u8,
        second: (sec % 60) as u8,
    }
}
fn transition(year: i32, r: Rule) -> i64 {
    let first = days(year, r.month, 1);
    let weekday = (first + 4).rem_euclid(7) as u8;
    let mut day = 1 + (r.weekday + 7 - weekday) % 7 + 7 * (r.week - 1);
    let next = if r.month == 12 {
        days(year + 1, 1, 1)
    } else {
        days(year, r.month + 1, 1)
    };
    if first + day as i64 > next {
        day -= 7;
    }
    (first + day as i64 - 1) * 86400 + r.second as i64
}

impl Timezone {
    pub fn offsets(self) -> (i32, i32) {
        (self.standard, self.daylight)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn estonian_dst_boundaries() {
        let tz = Timezone::parse("EET-2EEST,M3.5.0/3,M10.5.0/4").unwrap();
        let spring = days(2026, 3, 29) * 86400 + 3600;
        assert_eq!(tz.local(spring - 1).hour, 2);
        assert_eq!(tz.local(spring).hour, 4);
        let autumn = days(2026, 10, 25) * 86400 + 3600;
        assert_eq!(tz.local(autumn - 1).hour, 3);
        assert_eq!(tz.local(autumn).hour, 3);
        assert_eq!(tz.local(autumn).minute, 0);
    }
    #[test]
    fn southern_dst_and_fixed_offsets() {
        let tz = Timezone::parse("AEST-10AEDT,M10.1.0/2,M4.1.0/3").unwrap();
        assert_eq!(tz.local(days(2026, 1, 1) * 86400).hour, 11);
        assert_eq!(tz.local(days(2026, 7, 1) * 86400).hour, 10);
        assert_eq!(Timezone::parse("UTC0").unwrap().local(-1).year, 1969);
        assert!(Timezone::parse("Europe/Tallinn").is_none());
    }
}
