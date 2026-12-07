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
        app.resets
            .push((display_core::text("ChipPowerOn"), 1))
            .unwrap();
        app.resets
            .push((display_core::text("SysBrownOut"), 4))
            .unwrap();
        app.panics = 2;
        app.settings.config.name = display_core::text("Lauri's \"bed\"room");
        app.health.hostname = display_core::text("lauris-bedroom");
        app.health.rssi_dbm = Some(-63);
        for dbm in [-63, -63, -71, -95] {
            app.health.rssi.record(dbm);
        }
        let mut out = heapless::String::<{ crate::http::RESPONSE_LIMIT }>::new();
        app.metrics(&mut out, false);
        assert!(out.contains("nixie_display_max_rebuild_seconds 0.000195\n"));
        assert!(out.contains("nixie_chip_temperature_celsius 42.5\n"));
        assert!(out.contains("nixie_task_wakeups_total{task=\"application\"} 0\n"));
        assert!(out.contains("nixie_task_wakeups_total{task=\"display\"} 7\n"));
        assert!(out.contains("nixie_display_brightness_percent "));
        assert!(out.contains(
            "# TYPE nixie_resets_total counter\nnixie_resets_total{reason=\"ChipPowerOn\"} 1\nnixie_resets_total{reason=\"SysBrownOut\"} 4\n"
        ));
        assert!(out.contains("nixie_panics_total 2\n"));
        assert!(out.contains("nixie_wifi_rssi_dbm -63\n"));
        assert!(out.contains(
            "nixie_wifi_rssi_samples_dbm_bucket{le=\"-90\"} 1\nnixie_wifi_rssi_samples_dbm_bucket{le=\"-85\"} 1\nnixie_wifi_rssi_samples_dbm_bucket{le=\"-80\"} 1\nnixie_wifi_rssi_samples_dbm_bucket{le=\"-75\"} 1\nnixie_wifi_rssi_samples_dbm_bucket{le=\"-70\"} 2\nnixie_wifi_rssi_samples_dbm_bucket{le=\"-65\"} 2\nnixie_wifi_rssi_samples_dbm_bucket{le=\"-60\"} 4\n"
        ));
        assert!(out.contains(
            "nixie_wifi_rssi_samples_dbm_bucket{le=\"-30\"} 4\nnixie_wifi_rssi_samples_dbm_bucket{le=\"+Inf\"} 4\n"
        ));
        // OpenMetrics 1.0: negative buckets, so neither sum nor count.
        assert!(!out.contains("nixie_wifi_rssi_samples_dbm_sum"));
        assert!(!out.contains("nixie_wifi_rssi_samples_dbm_count"));
        assert!(out.contains(
            "nixie_info{name=\"Lauri's \\\"bed\\\"room\",hostname=\"lauris-bedroom\"} 1\n"
        ));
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
        app.resets.clear();
        while app
            .resets
            .push((core::iter::repeat_n('A', 16).collect(), u32::MAX))
            .is_ok()
        {}
        app.panics = u32::MAX;
        app.health.rssi_dbm = Some(-128);
        app.health.rssi.counts = [u32::MAX; crate::RSSI_BUCKETS.len() + 1];
        app.weather.error = core::iter::repeat_n('"', 95).collect();
        app.settings.config.name = core::iter::repeat_n('"', 32).collect();
        app.health.hostname = core::iter::repeat_n('a', 32).collect();
        out.clear();
        app.metrics(&mut out, false);
        assert!(
            out.len() < crate::http::RESPONSE_LIMIT - 200,
            "{} bytes",
            out.len()
        );
        assert!(out.ends_with("\"} 1\n"));
    }
}
