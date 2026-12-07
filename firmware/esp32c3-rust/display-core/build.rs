//! Bakes current timezone rules from the pinned IANA data in chrono-tz (a build-only
//! dependency, so `Cargo.lock` fixes the tzdata release and every build is identical).
//! Each zone keeps only its offset changes inside a fixed window instead of its full
//! history; zones with the same schedule share one table.
use chrono::{TimeZone, Utc};
use chrono_tz::{OffsetComponents, Tz};
use std::{collections::BTreeMap, fmt::Write};

/// The window offsets are exact for: 2024-01-01 to 2050-01-01 UTC. Before it, the first
/// period applies; after it, the last.
const FROM: i64 = 1_704_067_200;
const UNTIL: i64 = 2_524_608_000;

/// (standard offset, DST offset) in seconds at `t`.
fn offsets(zone: Tz, t: i64) -> (i32, i32) {
    let o = zone.offset_from_utc_datetime(&Utc.timestamp_opt(t, 0).unwrap().naive_utc());
    (
        o.base_utc_offset().num_seconds() as i32,
        o.dst_offset().num_seconds() as i32,
    )
}

/// The initial offsets, then each change as (UTC second, standard, DST).
type Schedule = ((i32, i32), Vec<(i64, i32, i32)>);
fn schedule(zone: Tz) -> Schedule {
    let first = offsets(zone, FROM);
    let mut changes = Vec::new();
    let mut current = first;
    let mut day = FROM;
    while day < UNTIL {
        let next = (day + 86_400).min(UNTIL);
        let at_next = offsets(zone, next);
        if at_next != current {
            // Each change inside the day, found by bisection to the second.
            let mut from = day;
            loop {
                let (mut low, mut high) = (from, next);
                while high - low > 1 {
                    let mid = (low + high) / 2;
                    if offsets(zone, mid) == current {
                        low = mid;
                    } else {
                        high = mid;
                    }
                }
                current = offsets(zone, high);
                changes.push((high, current.0, current.1));
                if current == at_next {
                    break;
                }
                from = high;
            }
        }
        day = next;
    }
    (first, changes)
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let mut names: Vec<_> = chrono_tz::TZ_VARIANTS.iter().map(|tz| tz.name()).collect();
    names.sort_unstable();
    names.dedup();
    let mut schedules = BTreeMap::new();
    let mut zones = Vec::new();
    for name in &names {
        let zone: Tz = name.parse().unwrap();
        let next = schedules.len();
        let index = *schedules.entry(schedule(zone)).or_insert(next);
        zones.push((*name, index));
    }
    let mut ordered: Vec<_> = schedules.into_iter().collect();
    ordered.sort_by_key(|(_, index)| *index);
    let mut rs = String::new();
    writeln!(rs, "pub(crate) static SCHEDULES: &[Schedule] = &[").unwrap();
    for ((first, changes), _) in &ordered {
        write!(
            rs,
            "Schedule {{ first: ({}, {}), changes: &[",
            first.0, first.1
        )
        .unwrap();
        for (t, standard, dst) in changes {
            write!(rs, "({t}, {standard}, {dst}),").unwrap();
        }
        writeln!(rs, "] }},").unwrap();
    }
    writeln!(rs, "];").unwrap();
    writeln!(rs, "/// Sorted by name, for binary search.").unwrap();
    writeln!(rs, "pub(crate) static ZONES: &[(&str, u16)] = &[").unwrap();
    for (name, index) in &zones {
        writeln!(rs, "({name:?}, {index}),").unwrap();
    }
    writeln!(rs, "];").unwrap();
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(out.join("zones.rs"), rs).unwrap();

    let json = format!(
        "[{}]",
        names
            .iter()
            .map(|name| format!("{name:?}"))
            .collect::<Vec<_>>()
            .join(",")
    );
    // Served gzip-compressed: a third of the size on the wire and in flash.
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    std::io::Write::write_all(&mut gz, json.as_bytes()).unwrap();
    std::fs::write(out.join("timezones.json.gz"), gz.finish().unwrap()).unwrap();
}
