//! Telemetry tests: Prometheus output format and bounds.
#[cfg(test)]
mod tests {
    extern crate std;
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
    fn prometheus_output_uses_si_units_and_escapes_labels() {
        let mut app = App::new(Settings::default(), 0);
        app.health.max_rebuild_us = 195;
        app.health.chip_temperature_celsius = Some(42.5);
        app.health.ip = display_core::text("10.253.0.135");
        app.health.wakeups.push(("display", 7)).unwrap();
        app.weather.error = display_core::text("TLS \"failed\"\\retry\n");
        let mut out = heapless::String::new();
        app.metrics(&mut out, false);
        assert!(out.contains("nixie_display_max_rebuild_seconds 0.000195\n"));
        assert!(out.contains("nixie_chip_temperature_celsius 42.5\n"));
        assert!(out.contains("nixie_task_wakeups_total{task=\"application\"} 0\n"));
        assert!(out.contains("nixie_task_wakeups_total{task=\"display\"} 7\n"));
        assert!(out.contains("nixie_display_brightness_percent "));
        // Each metric family is contiguous, as the exposition format requires.
        let mut seen = std::vec::Vec::new();
        for line in out.lines().filter(|l| !l.starts_with('#')) {
            let family = line.split(['{', ' ']).next().unwrap();
            if seen.last() != Some(&family) {
                assert!(!seen.contains(&family), "{family} split");
                seen.push(family);
            }
        }
        assert!(out.contains("error=\"TLS \\\"failed\\\"\\\\retry\\n\""));
        assert!(!out.contains("10.253.0.135"));
        assert!(!out.contains("nixie_uptime"));
        assert!(!out.contains("nixie_boot_time_seconds"));
        // Largest counter widths and escaped error label must fit the bounded response.
        app.boot_time_seconds = Some(i64::MAX);
        app.epoch_seconds = i64::MAX;
        app.now_ms = u64::MAX;
        app.ticks = u64::MAX;
        app.health.frame_rebuilds = u64::MAX;
        app.health.wakeups.clear();
        while app.health.wakeups.push(("temperature", u32::MAX)).is_ok() {}
        app.weather.error = core::iter::repeat_n('"', 95).collect();
        out.clear();
        app.metrics(&mut out, false);
        assert!(out.len() < 4096);
        assert!(out.ends_with("\"} 1\n"));
    }
}
