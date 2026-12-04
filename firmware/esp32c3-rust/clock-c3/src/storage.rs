use crate::{APP, app_changed};
use clock_app::{
    Settings,
    storage::{PARTITION_SIZE, Storage, Store},
};
use core::cell::RefCell;
use embassy_sync::{
    blocking_mutex::{Mutex, raw::CriticalSectionRawMutex},
    mutex::{Mutex as AsyncMutex, MutexGuard},
    signal::Signal,
};
use embassy_time::{Duration, with_timeout};
use embedded_storage::nor_flash::NorFlash;
use esp_bootloader_esp_idf::partitions::{
    self, AppPartitionSubType, DataPartitionSubType, PartitionTable, PartitionType,
};
use esp_storage::{FlashStorage, FlashStorageError};

/// Signalled when a configuration save may be pending.
pub static WORK: Signal<CriticalSectionRawMutex, ()> = Signal::new();
/// Serializes settings saves and OTA writes.
static OPERATION: AsyncMutex<CriticalSectionRawMutex, ()> = AsyncMutex::new(());
static FLASH: Mutex<CriticalSectionRawMutex, RefCell<Option<FlashStorage<'static>>>> =
    Mutex::new(RefCell::new(None));
pub fn with_flash<T>(f: impl FnOnce(&mut FlashStorage<'static>) -> T) -> T {
    FLASH.lock(|flash| f(flash.borrow_mut().as_mut().unwrap()))
}

/// Exclusive flash access. The display needs no blanking: flash operations suspend the
/// cache and interrupts, which stalls the CPU, but the DMA keeps replaying the current frame
/// from internal RAM. At most a crossfade pauses for the length of an erase.
pub async fn exclusive() -> MutexGuard<'static, CriticalSectionRawMutex, ()> {
    OPERATION.lock().await
}

/// Read the partition table into `buffer`.
pub fn partition_table<'a>(
    flash: &mut FlashStorage<'static>,
    buffer: &'a mut [u8; partitions::PARTITION_TABLE_MAX_LEN],
) -> Result<PartitionTable<'a>, &'static str> {
    partitions::read_partition_table(flash, buffer).map_err(|_| "invalid partition table")
}
/// The OTA slot this image was booted from, or None outside the OTA layout.
pub fn running_app(table: &PartitionTable<'_>) -> Option<AppPartitionSubType> {
    match table.booted_partition().ok()??.partition_type() {
        PartitionType::App(slot @ (AppPartitionSubType::Ota0 | AppPartitionSubType::Ota1)) => {
            Some(slot)
        }
        _ => None,
    }
}

pub struct Flash {
    pub base: u32,
}
impl Storage for Flash {
    type Error = FlashStorageError;
    fn read(&mut self, offset: u32, b: &mut [u8]) -> Result<(), Self::Error> {
        with_flash(|f| embedded_storage::ReadStorage::read(f, self.base + offset, b))
    }
    fn erase(&mut self, from: u32, to: u32) -> Result<(), Self::Error> {
        with_flash(|f| NorFlash::erase(f, self.base + from, self.base + to))
    }
    fn write(&mut self, offset: u32, b: &[u8]) -> Result<(), Self::Error> {
        with_flash(|f| NorFlash::write(f, self.base + offset, b))
    }
}
pub fn open(mut flash: FlashStorage<'static>) -> (Option<Store<Flash>>, Option<Settings>, u32) {
    // Require an explicitly provisioned partition. Settings have their own dedicated partition.
    let capacity = embedded_storage::ReadStorage::capacity(&flash) as u32;
    let mut buffer = [0; partitions::PARTITION_TABLE_MAX_LEN];
    let base = partition_table(&mut flash, &mut buffer)
        .ok()
        .and_then(|table| {
            table
                .iter()
                .find(|p| {
                    p.label_as_str() == "nixier"
                        && p.partition_type()
                            == PartitionType::Data(DataPartitionSubType::Undefined)
                })
                .filter(|p| {
                    p.len() as usize == PARTITION_SIZE
                        && p.offset() % 4096 == 0
                        && p.offset() + p.len() <= capacity
                })
                .map(|p| p.offset())
        });
    FLASH.lock(|f| f.replace(Some(flash)));
    if let Some(base) = base
        && let Ok((store, settings)) = Store::open(Flash { base })
    {
        let version = store.version;
        return (Some(store), settings, version);
    }
    log::warn!("No valid nixier settings partition; storage writes disabled");
    (None, None, 0)
}
#[embassy_executor::task]
pub async fn worker(mut store: Option<Store<Flash>>) {
    loop {
        crate::woke(crate::Task::Storage);
        let pending = APP.lock().await.as_ref().unwrap().pending.clone();
        if let Some((version, settings)) = pending {
            let operation = exclusive().await;
            let ok = store
                .as_mut()
                .is_some_and(|s| s.save(version, &settings).is_ok());
            drop(operation);
            APP.lock().await.as_mut().unwrap().saved(version, ok);
            app_changed();
            continue;
        }
        let _ = with_timeout(Duration::from_secs(1), WORK.wait()).await;
    }
}

pub fn running_slot() -> Option<u8> {
    with_flash(|flash| {
        let mut buffer = [0; partitions::PARTITION_TABLE_MAX_LEN];
        match running_app(&partition_table(flash, &mut buffer).ok()?)? {
            AppPartitionSubType::Ota0 => Some(0),
            _ => Some(1),
        }
    })
}
