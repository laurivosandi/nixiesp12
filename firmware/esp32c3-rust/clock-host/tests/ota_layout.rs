//! Exercise the real packaged partition table with the same OTA library as hardware.
use embedded_storage::{ReadStorage, Storage};
use esp_bootloader_esp_idf::{
    ota::OtaImageState,
    ota_updater::OtaUpdater,
    partitions::{AppPartitionSubType, PARTITION_TABLE_MAX_LEN},
};
struct Flash(Vec<u8>);
impl ReadStorage for Flash {
    type Error = ();
    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), ()> {
        bytes.copy_from_slice(&self.0[offset as usize..offset as usize + bytes.len()]);
        Ok(())
    }
    fn capacity(&self) -> usize {
        self.0.len()
    }
}
impl Storage for Flash {
    fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), ()> {
        self.0[offset as usize..offset as usize + bytes.len()].copy_from_slice(bytes);
        Ok(())
    }
}
#[test]
fn packaged_layout_initializes_and_switches_both_ota_slots() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    let table=std::process::Command::new("python3").args(["-c","import sys;sys.path.insert(0,'tools');import package;sys.stdout.buffer.write(package.partition_table())"]).current_dir(root).output().unwrap();
    assert!(table.status.success());
    assert_eq!(table.stdout.len(), PARTITION_TABLE_MAX_LEN);
    let mut flash = Flash(vec![0xff; 0x400000]);
    flash.0[0x8000..0x8000 + table.stdout.len()].copy_from_slice(&table.stdout);
    let mut buffer = [0; PARTITION_TABLE_MAX_LEN];
    let mut updater = OtaUpdater::new(&mut flash, &mut buffer).unwrap();
    assert_eq!(
        updater.selected_partition().unwrap(),
        AppPartitionSubType::Factory
    );
    for slot in [
        AppPartitionSubType::Ota0,
        AppPartitionSubType::Ota1,
        AppPartitionSubType::Ota0,
    ] {
        updater
            .ota_data()
            .unwrap()
            .set_current_app_partition(slot)
            .unwrap();
        updater.set_current_ota_state(OtaImageState::Valid).unwrap();
        assert_eq!(updater.selected_partition().unwrap(), slot);
        assert_eq!(updater.current_ota_state().unwrap(), OtaImageState::Valid);
    }
}
