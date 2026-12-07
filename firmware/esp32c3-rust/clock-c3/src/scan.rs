//! Serialize scan requests through the task which owns the Wi-Fi controller.
use crate::now_ms;
use clock_app::{http, wifi::Scan};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex};
use embassy_time::{Duration, Timer, with_timeout};
use portable_atomic::{AtomicBool, Ordering};
static REQUEST: AtomicBool = AtomicBool::new(false);
static CACHE: Mutex<CriticalSectionRawMutex, Option<(u64, Scan)>> = Mutex::new(None);
static CLIENT: Mutex<CriticalSectionRawMutex, ()> = Mutex::new(());
/// Whether a scan was requested, without taking the request.
pub fn pending() -> bool {
    REQUEST.load(Ordering::Relaxed)
}
pub fn requested() -> bool {
    REQUEST.swap(false, Ordering::Relaxed)
}
pub async fn complete(scan: Scan) {
    {
        let mut guard = crate::APP.lock().await;
        let app = guard.as_mut().unwrap();
        app.wifi_scan = Some(scan.streamed());
        app.event_id += 1;
    }
    crate::app_changed();
    *CACHE.lock().await = Some((now_ms(), scan));
}
pub async fn route<'a>(out: &'a mut [u8]) -> http::Response<'a> {
    let _client = CLIENT.lock().await;
    let started = now_ms();
    {
        let cache = CACHE.lock().await;
        if let Some((at, scan)) = cache.as_ref()
            && started.saturating_sub(*at) < 15_000
        {
            return http::json(scan, out, 200);
        }
    }
    REQUEST.store(true, Ordering::Relaxed);
    let result = with_timeout(Duration::from_secs(12), async {
        loop {
            {
                let cache = CACHE.lock().await;
                if let Some((at, scan)) = cache.as_ref()
                    && *at >= started
                {
                    return scan.clone();
                }
            }
            Timer::after_millis(50).await;
        }
    })
    .await;
    match result {
        Ok(scan) => http::json(&scan, out, 200),
        Err(_) => http::error(
            "Wi-Fi is busy connecting. Try scanning again shortly.",
            out,
            503,
        ),
    }
}
