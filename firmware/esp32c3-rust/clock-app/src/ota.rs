//! Bounded OTA protocol shared by hardware and the Linux test harness.
use crate::{Rejection, http::Request, storage::Storage};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const CHUNK_SIZE: usize = 2048;
/// Smallest buffer holding the ESP image header, segment header and app descriptor.
const MIN_IMAGE_BYTES: u32 = 288;
/// An upload without progress for this long may be replaced or is rejected.
const UPLOAD_TIMEOUT_MS: u64 = 60_000;
#[derive(Default, Serialize)]
pub struct Status {
    pub enabled: bool,
    pub active: bool,
    pub received: u32,
    pub size: u32,
    pub ready: bool,
    pub slot_bytes: u32,
}
pub struct Upload {
    pub status: Status,
    expected: [u8; 32],
    touched: u64,
}
impl Upload {
    /// `slot_bytes` is the size of the inactive application partition.
    pub fn new(slot_bytes: u32) -> Self {
        Self {
            status: Status {
                slot_bytes,
                ..Status::default()
            },
            expected: [0; 32],
            touched: 0,
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start<'a> {
    size: u32,
    image_sha256: &'a str,
}
/// OTA and reboot are available only when a token of usable length was configured.
pub fn enabled(token: &str) -> bool {
    (16..=64).contains(&token.len())
}
/// Common gate for every OTA/reboot request except the public status query.
pub fn check(request: &Request, token: &str) -> Result<(), Rejection> {
    if !enabled(token) {
        return Err(Rejection::new(
            503,
            "OTA disabled: set NIXIE_OTA_TOKEN (16..64 characters)",
        ));
    }
    if !authorized(request, token) {
        return Err(Rejection::new(401, "invalid update token"));
    }
    if request.method != "PUT" {
        return Err(Rejection::new(405, "method not allowed"));
    }
    Ok(())
}
/// The public status query, answered without a token.
pub fn is_status(request: &Request) -> bool {
    request.method == "GET" && request.path == "/api/ota/status"
}
pub fn authorized(request: &Request, token: &str) -> bool {
    if !enabled(token) {
        return false;
    }
    let supplied = request.authorization.as_bytes();
    let expected = token.as_bytes();
    let mut difference = supplied.len() ^ (expected.len() + 7);
    for (i, byte) in b"Bearer ".iter().chain(expected.iter()).enumerate() {
        difference |= (*byte ^ supplied.get(i).copied().unwrap_or(0)) as usize;
    }
    difference == 0
}
impl Upload {
    pub fn begin(&mut self, body: &[u8], now: u64) -> Result<(), &'static str> {
        if self.status.ready
            || (self.status.active && now.saturating_sub(self.touched) < UPLOAD_TIMEOUT_MS)
        {
            return Err("update already in progress");
        }
        let (start, used) = serde_json_core::from_slice::<Start<'_>>(body)
            .map_err(|_| "invalid update manifest")?;
        if !body[used..].iter().all(u8::is_ascii_whitespace)
            || !(MIN_IMAGE_BYTES..=self.status.slot_bytes).contains(&start.size)
            || start.size % 16 != 0
            || start.image_sha256.len() != 64
        {
            return Err("invalid image size or digest");
        }
        let mut digest = [0; 32];
        for (i, pair) in start
            .image_sha256
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .enumerate()
        {
            digest[i] = crate::hex_byte(pair[0], pair[1]).ok_or("invalid digest")?;
        }
        self.expected = digest;
        self.touched = now;
        self.status.active = true;
        self.status.ready = false;
        self.status.received = 0;
        self.status.size = start.size;
        Ok(())
    }
    pub fn chunk<S: Storage>(
        &mut self,
        storage: &mut S,
        offset: u32,
        data: &[u8],
        now: u64,
    ) -> Result<(), &'static str> {
        if !self.status.active || now.saturating_sub(self.touched) >= UPLOAD_TIMEOUT_MS {
            return Err("no active upload or upload expired");
        }
        if offset != self.status.received
            || data.is_empty()
            || data.len() > CHUNK_SIZE
            || !data.len().is_multiple_of(4)
            || offset + data.len() as u32 > self.status.size
        {
            return Err("invalid chunk offset or size");
        }
        // Every non-final chunk is exactly 2 KiB, so an erase never destroys a previous chunk.
        if data.len() != CHUNK_SIZE && offset + data.len() as u32 != self.status.size {
            return Err("short non-final chunk");
        }
        if offset == 0 {
            validate_header(data)?;
        }
        if offset.is_multiple_of(4096) {
            storage
                .erase(offset, offset + 4096)
                .map_err(|_| "flash erase failed")?;
        }
        storage
            .write(offset, data)
            .map_err(|_| "flash write failed")?;
        self.status.received += data.len() as u32;
        self.touched = now;
        Ok(())
    }
    pub fn finish<S: Storage>(&mut self, storage: &mut S) -> Result<(), &'static str> {
        if !self.status.active || self.status.received != self.status.size {
            return Err("incomplete image");
        }
        let result = verify(storage, self.status.size, &self.expected);
        self.status.active = false;
        self.status.ready = result.is_ok();
        result
    }
    pub fn cancel(&mut self) {
        self.status.active = false;
        self.status.ready = false;
    }
}
fn validate_header(data: &[u8]) -> Result<(), &'static str> {
    if data.len() < MIN_IMAGE_BYTES as usize
        || data[0] != 0xe9
        || !(1..=16).contains(&data[1])
        || data[12..14] != [5, 0]
        || data[23] != 1
        || data[32..36] != 0xabcd5432u32.to_le_bytes()
        || !data[80..112].starts_with(b"clock-c3\0")
    {
        return Err("expected a clock-c3 application image, not merged firmware");
    }
    Ok(())
}
fn verify<S: Storage>(storage: &mut S, size: u32, expected: &[u8; 32]) -> Result<(), &'static str> {
    let mut buffer = [0u8; CHUNK_SIZE];
    let mut image = Sha256::new();
    let mut appended = [0; 32];
    let mut offset = 0;
    while offset < size {
        let n = (size - offset).min(CHUNK_SIZE as u32) as usize;
        storage
            .read(offset, &mut buffer[..n])
            .map_err(|_| "flash read failed")?;
        if offset == 0 {
            validate_header(&buffer[..n])?;
        }
        let payload = (size - 32).saturating_sub(offset).min(n as u32) as usize;
        image.update(&buffer[..payload]);
        if payload < n {
            let at = (offset + payload as u32 - (size - 32)) as usize;
            appended[at..at + n - payload].copy_from_slice(&buffer[payload..n]);
        }
        offset += n as u32;
    }
    if appended != *expected || image.finalize().as_slice() != appended {
        return Err("image digest mismatch");
    }
    // Validate the ESP segment structure and XOR checksum, not just the transport digest.
    storage
        .read(0, &mut buffer[..24])
        .map_err(|_| "flash read failed")?;
    let segments = buffer[1];
    let mut cursor = 24u32;
    let mut checksum = 0xef;
    for _ in 0..segments {
        if cursor + 8 > size - 32 {
            return Err("invalid segment header");
        }
        storage
            .read(cursor, &mut buffer[..8])
            .map_err(|_| "flash read failed")?;
        let length = u32::from_le_bytes(buffer[4..8].try_into().unwrap());
        cursor += 8;
        if length == 0 || length > (size - 32).saturating_sub(cursor) {
            return Err("invalid segment length");
        }
        let end = cursor + length;
        while cursor < end {
            let n = (end - cursor).min(CHUNK_SIZE as u32) as usize;
            storage
                .read(cursor, &mut buffer[..n])
                .map_err(|_| "flash read failed")?;
            for b in &buffer[..n] {
                checksum ^= b;
            }
            cursor += n as u32;
        }
    }
    let checksum_at = cursor | 15;
    if checksum_at + 1 != size - 32 {
        return Err("invalid image padding");
    }
    storage
        .read(checksum_at, &mut buffer[..1])
        .map_err(|_| "flash read failed")?;
    if buffer[0] != checksum {
        return Err("image checksum mismatch");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::{format, vec, vec::Vec};
    struct Flash {
        data: Vec<u8>,
        fail: bool,
    }
    impl Storage for Flash {
        type Error = ();
        fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), ()> {
            bytes.copy_from_slice(&self.data[offset as usize..offset as usize + bytes.len()]);
            Ok(())
        }
        fn erase(&mut self, from: u32, to: u32) -> Result<(), ()> {
            self.data[from as usize..to as usize].fill(0xff);
            Ok(())
        }
        fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), ()> {
            if self.fail {
                return Err(());
            }
            self.data[offset as usize..offset as usize + bytes.len()].copy_from_slice(bytes);
            Ok(())
        }
    }
    fn image() -> Vec<u8> {
        let mut bytes = vec![0; 24 + 8 + 4096];
        bytes[0] = 0xe9;
        bytes[1] = 1;
        bytes[12] = 5;
        bytes[23] = 1;
        bytes[28..32].copy_from_slice(&4096u32.to_le_bytes());
        bytes[32..36].copy_from_slice(&0xabcd5432u32.to_le_bytes());
        bytes[80..89].copy_from_slice(b"clock-c3\0");
        let checksum = bytes[32..].iter().fold(0xef, |a, b| a ^ b);
        bytes.resize((bytes.len() | 15) + 1, 0);
        *bytes.last_mut().unwrap() = checksum;
        let digest = Sha256::digest(&bytes);
        bytes.extend_from_slice(&digest);
        bytes
    }
    fn manifest(bytes: &[u8]) -> Vec<u8> {
        let hex = bytes[bytes.len() - 32..]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<std::string::String>();
        format!("{{\"size\":{},\"image_sha256\":\"{}\"}}", bytes.len(), hex).into_bytes()
    }
    fn flash() -> Flash {
        Flash {
            data: vec![0xff; 8192],
            fail: false,
        }
    }
    #[test]
    fn ordered_upload_and_flash_readback() {
        let bytes = image();
        let mut upload = Upload::new(8192);
        let mut flash = flash();
        upload.begin(&manifest(&bytes), 0).unwrap();
        assert!(upload.finish(&mut flash).is_err());
        assert!(upload.chunk(&mut flash, 2048, &bytes[..2048], 1).is_err());
        assert!(upload.chunk(&mut flash, 0, &bytes[..1024], 1).is_err());
        for (i, chunk) in bytes.chunks(CHUNK_SIZE).enumerate() {
            upload
                .chunk(&mut flash, (i * CHUNK_SIZE) as u32, chunk, 2)
                .unwrap();
        }
        upload.finish(&mut flash).unwrap();
        assert!(upload.status.ready);
        assert_eq!(&flash.data[..bytes.len()], bytes.as_slice());
    }
    #[test]
    fn corrupted_image_never_becomes_ready() {
        let bytes = image();
        let mut upload = Upload::new(8192);
        let mut flash = flash();
        upload.begin(&manifest(&bytes), 0).unwrap();
        for (i, chunk) in bytes.chunks(CHUNK_SIZE).enumerate() {
            upload
                .chunk(&mut flash, (i * CHUNK_SIZE) as u32, chunk, 2)
                .unwrap();
        }
        flash.data[1000] ^= 1;
        assert_eq!(upload.finish(&mut flash), Err("image digest mismatch"));
        assert!(!upload.status.ready);
    }
    #[test]
    fn timeouts_failed_writes_and_wrong_images() {
        let mut bytes = image();
        let mut upload = Upload::new(8192);
        let mut flash = flash();
        upload.begin(&manifest(&bytes), 0).unwrap();
        assert!(upload.begin(&manifest(&bytes), 1).is_err());
        assert!(
            upload
                .chunk(&mut flash, 0, &bytes[..2048], UPLOAD_TIMEOUT_MS)
                .is_err()
        );
        upload
            .begin(&manifest(&bytes), UPLOAD_TIMEOUT_MS + 1)
            .unwrap();
        flash.fail = true;
        assert_eq!(
            upload.chunk(&mut flash, 0, &bytes[..2048], 60_002),
            Err("flash write failed")
        );
        assert_eq!(upload.status.received, 0);
        bytes[12] = 0;
        flash.fail = false;
        assert!(upload.chunk(&mut flash, 0, &bytes[..2048], 60_003).is_err());
        upload.cancel();
        assert!(!upload.status.active);
    }
    #[test]
    fn bearer_authentication_and_binary_http() {
        let request=crate::http::parse(b"PUT /api/ota/chunk HTTP/1.1\r\nHost: clock\r\nAuthorization: Bearer 0123456789abcdef\r\nX-OTA-Offset: 2048\r\nContent-Type: application/octet-stream\r\nContent-Length: 4\r\n\r\n\x00\xff\x12\x00").unwrap().unwrap();
        assert!(authorized(&request, "0123456789abcdef"));
        assert!(!authorized(&request, "0123456789abcdeg"));
        assert!(!authorized(&request, ""));
        assert_eq!(request.offset, Some(2048));
        assert_eq!(request.body.as_slice(), &[0, 255, 18, 0]);
    }
}
