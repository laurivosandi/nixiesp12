//! ESP-IDF boot selection, with a bounded upload session and serialized flash operations.
use crate::{now_ms, storage};
use clock_app::{
    http,
    ota::{self, Upload},
};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex};
use embassy_time::Timer;
use esp_bootloader_esp_idf::{
    ota::OtaImageState,
    ota_updater::OtaUpdater,
    partitions::{self, AppPartitionSubType, PartitionType},
};
use esp_storage::FlashStorage;

const METADATA: &str = "OTA metadata unavailable";
struct State {
    upload: Upload,
    target: Option<(u32, AppPartitionSubType)>,
}
static STATE: Mutex<CriticalSectionRawMutex, Option<State>> = Mutex::new(None);
fn token() -> &'static str {
    option_env!("NIXIE_OTA_TOKEN").unwrap_or("")
}

/// The application partition that is not running, which receives the next image.
struct Slot {
    base: u32,
    size: u32,
    subtype: AppPartitionSubType,
    running: AppPartitionSubType,
}
fn inactive_slot(flash: &mut FlashStorage<'static>) -> Result<Slot, &'static str> {
    let mut buffer = [0; partitions::PARTITION_TABLE_MAX_LEN];
    let table = storage::partition_table(flash, &mut buffer)?;
    let running = storage::running_app(&table).ok_or("USB installation of OTA layout required")?;
    let subtype = match running {
        AppPartitionSubType::Ota0 => AppPartitionSubType::Ota1,
        _ => AppPartitionSubType::Ota0,
    };
    let next = table
        .find_partition(PartitionType::App(subtype))
        .map_err(|_| "invalid partition table")?
        .ok_or("missing inactive slot")?;
    Ok(Slot {
        base: next.offset(),
        size: next.len(),
        subtype,
        running,
    })
}
/// Boot `slot` next. The pinned stock bootloader has no guaranteed rollback configuration,
/// so the image is marked valid immediately.
fn select(
    updater: &mut OtaUpdater<'_, FlashStorage<'static>>,
    slot: AppPartitionSubType,
) -> Result<(), &'static str> {
    updater
        .ota_data()
        .map_err(|_| METADATA)?
        .set_current_app_partition(slot)
        .map_err(|_| "boot selection failed")?;
    updater
        .set_current_ota_state(OtaImageState::Valid)
        .map_err(|_| "boot state write failed")
}
fn start(state: &mut State, manifest: &[u8]) -> Result<(), &'static str> {
    storage::with_flash(|flash| {
        let slot = inactive_slot(flash)?;
        let mut metadata = [0; partitions::PARTITION_TABLE_MAX_LEN];
        let mut updater = OtaUpdater::new(flash, &mut metadata).map_err(|_| METADATA)?;
        if updater.selected_partition().map_err(|_| METADATA)? == AppPartitionSubType::Factory
            && slot.running != AppPartitionSubType::Ota0
        {
            return Err("USB repair of OTA layout required");
        }
        state.upload.status.slot_bytes = slot.size;
        state.upload.begin(manifest, now_ms())?;
        // Anchor metadata to the actual running image (including after a bootloader fallback).
        // In particular, initialize erased otadata to sequence 1 / ota_0 before the first update.
        select(&mut updater, slot.running)?;
        state.target = Some((slot.base, slot.subtype));
        Ok(())
    })
}
fn finish(state: &mut State) -> Result<(), &'static str> {
    let (base, subtype) = state.target.ok_or("no upload started")?;
    // Read-back verification uses the shared flash adapter outside with_flash.
    state.upload.finish(&mut storage::Flash { base })?;
    let result = storage::with_flash(|flash| {
        let mut metadata = [0; partitions::PARTITION_TABLE_MAX_LEN];
        select(
            &mut OtaUpdater::new(flash, &mut metadata).map_err(|_| METADATA)?,
            subtype,
        )
    });
    if result.is_err() {
        state.upload.cancel();
    }
    result
}

pub async fn route<'a>(req: &http::Request, out: &'a mut [u8]) -> (http::Response<'a>, bool) {
    let mut guard = STATE.lock().await;
    let state = guard.get_or_insert_with(|| State {
        upload: Upload::new(storage::with_flash(|flash| {
            inactive_slot(flash).map_or(0, |slot| slot.size)
        })),
        target: None,
    });
    state.upload.status.enabled = ota::enabled(token());
    if ota::is_status(req) {
        return (http::json(&state.upload.status, out, 200), false);
    }
    if let Err(rejection) = ota::check(req, token()) {
        return (http::reject(rejection, out), false);
    }
    if req.path == "/api/wifi/forget" {
        // Clears only the Wi-Fi credentials, waits for the save, then restarts into setup.
        let queued = {
            let mut guard = crate::APP.lock().await;
            let app = guard.as_mut().unwrap();
            let mut settings = app.settings.clone();
            settings.credentials = Default::default();
            app.queue(settings)
        };
        if let Err(rejection) = queued {
            return (http::reject(rejection, out), false);
        }
        crate::app_changed();
        // The storage worker saves it; wait up to 10 s.
        for _ in 0..100 {
            Timer::after_millis(100).await;
            let guard = crate::APP.lock().await;
            let app = guard.as_ref().unwrap();
            if app.save_failed {
                break;
            }
            // `saved` clears pending only after a verified write.
            if app.pending.is_none() {
                log::info!("Wi-Fi credentials cleared remotely; restarting");
                return (http::json(&true, out, 202), true);
            }
        }
        return (http::error("could not save settings", out, 500), false);
    }
    if req.path == "/api/reboot" {
        log::info!("Remote reboot requested");
        return (http::json(&true, out, 202), true);
    }
    if req.path == "/api/ota/cancel" {
        state.upload.cancel();
        log::info!("OTA upload cancelled");
        return (http::json(&true, out, 200), false);
    }
    // Settings and OTA must never race on the flash peripheral.
    let _operation = storage::exclusive().await;
    let result = match req.path.as_str() {
        "/api/ota/start" => start(state, &req.body).map(|_| false),
        "/api/ota/chunk" => match (state.target, req.offset) {
            (Some((base, _)), Some(offset)) => state
                .upload
                .chunk(&mut storage::Flash { base }, offset, &req.body, now_ms())
                .map(|_| false),
            _ => Err("start an upload and supply X-OTA-Offset"),
        },
        "/api/ota/finish" => finish(state).map(|_| true),
        _ => Err("not found"),
    };
    match result {
        Ok(true) => {
            log::info!("OTA verified; rebooting");
            (http::json(&state.upload.status, out, 202), true)
        }
        Ok(false) => {
            if req.path == "/api/ota/start" {
                log::info!("OTA upload started: {} bytes", state.upload.status.size);
            }
            (http::json(&state.upload.status, out, 200), false)
        }
        Err(error) => {
            log::warn!("OTA: {}", error);
            (http::error(error, out, 400), false)
        }
    }
}
