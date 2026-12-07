//! Two independently erased 4 KiB records. The newest valid generation wins.
use crate::Settings;

pub const RECORD_SIZE: usize = 4096;
/// Settings partition size: two alternating records.
pub const PARTITION_SIZE: usize = 2 * RECORD_SIZE;
const HEADER: usize = 24;
const MAGIC: &[u8; 8] = b"NIXIER01";
pub trait Storage {
    type Error;
    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Self::Error>;
    fn erase(&mut self, from: u32, to: u32) -> Result<(), Self::Error>;
    /// Must flush/durably commit before returning success.
    fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Self::Error>;
}
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for b in bytes {
        crc ^= *b as u32;
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 != 0 { 0xedb88320 } else { 0 };
        }
    }
    !crc
}
pub fn encode(
    settings: &Settings,
    version: u32,
    out: &mut [u8; RECORD_SIZE],
) -> Result<(), &'static str> {
    out.fill(0xff);
    out[..8].copy_from_slice(MAGIC);
    out[8..12].copy_from_slice(&version.to_le_bytes());
    let n = serde_json_core::to_slice(settings, &mut out[HEADER..])
        .map_err(|_| "settings record too large")?;
    out[12..16].copy_from_slice(&(n as u32).to_le_bytes());
    let crc = crc32(&out[HEADER..HEADER + n]);
    out[16..20].copy_from_slice(&crc.to_le_bytes());
    // Header checksum protects the generation and payload length too.
    let crc = crc32(&out[..20]);
    out[20..24].copy_from_slice(&crc.to_le_bytes());
    Ok(())
}
pub fn decode(bytes: &[u8; RECORD_SIZE]) -> Option<(u32, Settings)> {
    if &bytes[..8] != MAGIC {
        return None;
    }
    let u = |at| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    if crc32(&bytes[..20]) != u(20) {
        return None;
    }
    let n = u(12) as usize;
    if n == 0 || n > RECORD_SIZE - HEADER || crc32(&bytes[HEADER..HEADER + n]) != u(16) {
        return None;
    }
    let json = &bytes[HEADER..HEADER + n];
    let mut scratch = [0; 512];
    let settings = match serde_json_core::from_slice_escaped::<Settings>(json, &mut scratch) {
        Ok((settings, used))
            if used == n
                && settings.config.validate().is_ok()
                && crate::Radio::RANGE.contains(&settings.radio.tx_power_qdbm) =>
        {
            settings
        }
        // No compatibility with older layouts: an unreadable configuration resets to the
        // defaults. Wi-Fi credentials are kept, so the clock stays on its network.
        _ => {
            #[derive(serde::Deserialize)]
            struct Wifi {
                credentials: crate::Credentials,
            }
            let (wifi, _) = serde_json_core::from_slice_escaped::<Wifi>(json, &mut scratch).ok()?;
            log::warn!("Stored configuration is incompatible; using defaults");
            Settings {
                credentials: wifi.credentials,
                // It was running at full power; a lower cap could cut it off.
                radio: crate::Radio::full(),
                // Unknown whether they work: keep the setup network available until they do.
                wifi_verified: false,
                ..Settings::default()
            }
        }
    };
    if !settings.credentials.ssid.is_empty() && settings.credentials.validate().is_err() {
        return None;
    }
    Some((u(8), settings))
}
pub struct Store<S> {
    pub backend: S,
    pub active: Option<usize>,
    pub version: u32,
}
impl<S: Storage> Store<S> {
    pub fn open(mut backend: S) -> Result<(Self, Option<Settings>), S::Error> {
        let mut buffer = [0u8; RECORD_SIZE];
        let mut latest = None;
        for slot in 0..2 {
            backend.read((slot * RECORD_SIZE) as u32, &mut buffer)?;
            if let Some((version, settings)) = decode(&buffer)
                && latest.as_ref().is_none_or(|(_, v, _)| version > *v)
            {
                latest = Some((slot, version, settings));
            }
        }
        let (active, version, settings) = match latest {
            Some((s, v, c)) => (Some(s), v, Some(c)),
            None => (None, 0, None),
        };
        Ok((
            Self {
                backend,
                active,
                version,
            },
            settings,
        ))
    }
    pub fn save(&mut self, version: u32, settings: &Settings) -> Result<(), &'static str> {
        if version <= self.version {
            return Err("configuration version is not newer");
        }
        let slot = if self.active == Some(0) { 1 } else { 0 };
        let offset = (slot * RECORD_SIZE) as u32;
        let mut buffer = [0u8; RECORD_SIZE];
        encode(settings, version, &mut buffer)?;
        self.backend
            .erase(offset, offset + RECORD_SIZE as u32)
            .map_err(|_| "storage erase failed")?;
        self.backend
            .write(offset, &buffer)
            .map_err(|_| "storage write failed")?;
        buffer.fill(0);
        self.backend
            .read(offset, &mut buffer)
            .map_err(|_| "storage read-back failed")?;
        if decode(&buffer).as_ref() != Some(&(version, settings.clone())) {
            return Err("storage verification failed");
        }
        self.active = Some(slot);
        self.version = version;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    struct Memory {
        data: [u8; 8192],
        limit: usize,
    }
    impl Storage for Memory {
        type Error = ();
        fn read(&mut self, o: u32, b: &mut [u8]) -> Result<(), ()> {
            b.copy_from_slice(&self.data[o as usize..o as usize + b.len()]);
            Ok(())
        }
        fn erase(&mut self, f: u32, t: u32) -> Result<(), ()> {
            self.data[f as usize..t as usize].fill(0xff);
            Ok(())
        }
        fn write(&mut self, o: u32, b: &[u8]) -> Result<(), ()> {
            let n = b.len().min(self.limit);
            self.data[o as usize..o as usize + n].copy_from_slice(&b[..n]);
            if n < b.len() { Err(()) } else { Ok(()) }
        }
    }
    #[test]
    fn interrupted_write_recovers_previous_generation() {
        let (mut store, _) = Store::open(Memory {
            data: [0xff; 8192],
            limit: 8192,
        })
        .unwrap();
        let a = Settings::default();
        store.save(1, &a).unwrap();
        let mut b = a.clone();
        b.config.brightness = 30;
        store.backend.limit = 80;
        assert!(store.save(2, &b).is_err());
        let (store, settings) = Store::open(store.backend).unwrap();
        assert_eq!(store.version, 1);
        assert_eq!(settings, Some(a));
    }
    #[test]
    fn incompatible_configuration_resets_but_keeps_wifi() {
        let mut settings = Settings::default();
        settings.credentials.ssid = display_core::text("home");
        settings.credentials.password = display_core::text("secret123");
        settings.config.brightness = 40;
        let mut json = [0u8; 2048];
        let n = serde_json_core::to_slice(&settings, &mut json).unwrap();
        let old = core::str::from_utf8(&json[..n]).unwrap().replacen(
            "\"night_fade_minutes\":30,",
            "\"removed_field\":[1,{\"a\":2}],",
            1,
        );
        let mut record = [0xffu8; RECORD_SIZE];
        record[..8].copy_from_slice(MAGIC);
        record[8..12].copy_from_slice(&7u32.to_le_bytes());
        record[HEADER..HEADER + old.len()].copy_from_slice(old.as_bytes());
        record[12..16].copy_from_slice(&(old.len() as u32).to_le_bytes());
        let crc = crc32(old.as_bytes());
        record[16..20].copy_from_slice(&crc.to_le_bytes());
        let crc = crc32(&record[..20]);
        record[20..24].copy_from_slice(&crc.to_le_bytes());
        let (version, loaded) = decode(&record).unwrap();
        assert_eq!(version, 7);
        assert_eq!(loaded.credentials, settings.credentials);
        assert_eq!(loaded.config, display_core::Config::default());
    }
    #[test]
    fn corrupt_generation_rejected() {
        let mut b = [0; RECORD_SIZE];
        encode(&Settings::default(), 1, &mut b).unwrap();
        b[8] ^= 128;
        assert!(decode(&b).is_none());
    }
}
