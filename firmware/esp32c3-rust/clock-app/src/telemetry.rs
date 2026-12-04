//! Fixed-memory display latency observations, recorded without allocation or floats.
use serde::Serialize;
pub const LATENCY_US: [u32; 11] = [
    50, 100, 250, 500, 1000, 2500, 5000, 10000, 20000, 50000, 100000,
];
pub const LATENCY_LABELS: [&str; 11] = [
    "0.00005", "0.0001", "0.00025", "0.0005", "0.001", "0.0025", "0.005", "0.01", "0.02", "0.05",
    "0.1",
];
/// One bin per bound plus the overflow (+Inf) bin.
pub const BINS: usize = LATENCY_US.len() + 1;
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct LatencyHistogram {
    pub bins: [u64; BINS],
    pub sum_us: u64,
}
impl LatencyHistogram {
    pub const fn new() -> Self {
        Self {
            bins: [0; BINS],
            sum_us: 0,
        }
    }
    pub fn observe(&mut self, us: u32) {
        let bucket = LATENCY_US
            .iter()
            .position(|bound| us <= *bound)
            .unwrap_or(LATENCY_US.len());
        self.bins[bucket] += 1;
        self.sum_us += us as u64;
    }
}

#[cfg(test)]
mod tests {
    use crate::{App, Settings};
    #[test]
    fn boot_time_latches_only_at_first_valid_sync() {
        let mut app = App::new(Settings::default(), 0);
        app.tick(0, 1234);
        assert_eq!(app.boot_time_seconds, None);
        app.health.time_synced = true;
        app.tick(1_800_000_123_456, 123_456);
        assert_eq!(app.boot_time_seconds, Some(1_800_000_000));
        app.tick(1_800_009_000_000, 130_000);
        assert_eq!(app.boot_time_seconds, Some(1_800_000_000));
        app.health.time_synced = false;
        app.tick(0, 140_000);
        assert_eq!(app.boot_time_seconds, Some(1_800_000_000));
    }
    #[test]
    fn prometheus_histogram_has_cumulative_buckets_and_si_units() {
        let mut app = App::new(Settings::default(), 0);
        for value in [0, 50, 51, 1000, 54_834, 200_000] {
            app.display_lateness.observe(value);
        }
        app.health.chip_temperature_celsius = Some(42.5);
        app.health.ip = display_core::text("10.253.0.135");
        app.weather.error = display_core::text("TLS \"failed\"\\retry\n");
        let mut out = heapless::String::new();
        app.metrics(&mut out, false);
        assert!(out.contains("# TYPE nixie_display_lateness_seconds histogram\n"));
        assert!(out.contains("nixie_display_lateness_seconds_bucket{le=\"0.00005\"} 2\n"));
        assert!(out.contains("nixie_display_lateness_seconds_bucket{le=\"0.1\"} 5\n"));
        assert!(out.contains("nixie_display_lateness_seconds_bucket{le=\"+Inf\"} 6\n"));
        assert!(out.contains("nixie_display_lateness_seconds_sum 0.255935\n"));
        assert!(out.contains("nixie_chip_temperature_celsius 42.5\n"));
        assert!(out.contains("error=\"TLS \\\"failed\\\"\\\\retry\\n\""));
        assert!(!out.contains("10.253.0.135"));
        assert!(!out.contains("nixie_uptime"));
        assert!(!out.contains("max_lateness"));
        assert!(!out.contains("nixie_boot_time_seconds"));
        // Largest counter widths and escaped error label must fit the bounded response.
        app.boot_time_seconds = Some(i64::MAX);
        app.epoch_seconds = i64::MAX;
        app.now_ms = u64::MAX;
        app.frames = u64::MAX;
        app.health.missed_phases = u64::MAX;
        app.display_lateness.bins = [u32::MAX as u64; super::BINS];
        app.display_lateness.sum_us = u64::MAX;
        app.weather.error = core::iter::repeat_n('"', 95).collect();
        out.clear();
        app.metrics(&mut out, false);
        assert!(out.len() < 4096);
        assert!(out.ends_with("\"} 1\n"));
    }
}
