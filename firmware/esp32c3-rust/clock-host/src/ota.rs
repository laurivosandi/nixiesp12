//! Linux OTA harness. Exercises the shared verifier against RAM, never flashes hardware.
use clock_app::{
    http,
    ota::{self, Upload},
    storage::Storage,
};

/// Application slot size from the same partition table the device is installed with.
fn slot_size() -> u32 {
    include_str!("../../partitions.csv")
        .lines()
        .find_map(|line| {
            let fields: Vec<_> = line.split(',').map(str::trim).collect();
            (fields.first() == Some(&"ota_0"))
                .then(|| u32::from_str_radix(fields[4].trim_start_matches("0x"), 16).ok())?
        })
        .expect("partitions.csv defines ota_0 with a hexadecimal size")
}
pub struct Native {
    upload: Upload,
    flash: Memory,
    token: String,
}
struct Memory(Vec<u8>);
impl Storage for Memory {
    type Error = ();
    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), ()> {
        bytes.copy_from_slice(
            self.0
                .get(offset as usize..offset as usize + bytes.len())
                .ok_or(())?,
        );
        Ok(())
    }
    fn erase(&mut self, from: u32, to: u32) -> Result<(), ()> {
        self.0
            .get_mut(from as usize..to as usize)
            .ok_or(())?
            .fill(0xff);
        Ok(())
    }
    fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), ()> {
        self.0
            .get_mut(offset as usize..offset as usize + bytes.len())
            .ok_or(())?
            .copy_from_slice(bytes);
        Ok(())
    }
}
impl Native {
    pub fn new() -> Self {
        let size = slot_size();
        Self {
            upload: Upload::new(size),
            flash: Memory(vec![0xff; size as usize]),
            token: std::env::var("NIXIE_OTA_TOKEN").unwrap_or_else(|_| {
                std::fs::read_to_string(".ota-token")
                    .unwrap_or_default()
                    .trim()
                    .to_owned()
            }),
        }
    }
    pub fn route<'a>(
        &mut self,
        req: &http::Request,
        now: u64,
        out: &'a mut [u8],
    ) -> http::Response<'a> {
        self.upload.status.enabled = ota::enabled(&self.token);
        if ota::is_status(req) {
            return http::json(&self.upload.status, out, 200);
        }
        if let Err(rejection) = ota::check(req, &self.token) {
            return http::reject(rejection, out);
        }
        let result = match req.path.as_str() {
            "/api/ota/start" => self.upload.begin(&req.body, now),
            "/api/ota/chunk" => req
                .offset
                .ok_or("X-OTA-Offset required")
                .and_then(|offset| self.upload.chunk(&mut self.flash, offset, &req.body, now)),
            "/api/ota/finish" => self.upload.finish(&mut self.flash),
            "/api/ota/cancel" => {
                self.upload.cancel();
                Ok(())
            }
            "/api/reboot" => {
                log::info!("Reboot requested (Linux simulator stays running)");
                Ok(())
            }
            _ => Err("not found"),
        };
        match result {
            Ok(()) => {
                if req.path != "/api/ota/chunk" {
                    log::info!("{} accepted (Linux OTA harness)", req.path);
                }
                http::json(&self.upload.status, out, 200)
            }
            Err(error) => http::error(error, out, 400),
        }
    }
}
