//! Why the previous boot ended. A panic is recorded in RTC fast memory, which survives
//! software resets and watchdog resets but not power loss, then the chip resets instead of
//! halting. The next boot logs the record and the reset reason, so it reaches Diagnostics.
use clock_app::storage::crc32;
use core::fmt::Write;
use core::ptr::addr_of_mut;
use esp_hal::ram;

const MAGIC: u32 = 0x4352_5348; // "CRSH"
const TEXT_WORDS: usize = 256;
const TEXT_BYTES: usize = TEXT_WORDS * 4;
/// Magic, text length, CRC-32 of the text, then the text.
#[ram(unstable(rtc_fast, persistent))]
static mut RECORD: [u32; 3 + TEXT_WORDS] = [0; 3 + TEXT_WORDS];

fn record() -> &'static mut [u32; 3 + TEXT_WORDS] {
    unsafe { &mut *addr_of_mut!(RECORD) }
}
fn text(record: &mut [u32; 3 + TEXT_WORDS]) -> &mut [u8; TEXT_BYTES] {
    unsafe { &mut *(record[3..].as_mut_ptr() as *mut [u8; TEXT_BYTES]) }
}

/// Bounded writer into the record text; truncates rather than fails.
struct Text<'a> {
    bytes: &'a mut [u8; TEXT_BYTES],
    len: usize,
}
impl Write for Text<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for &b in s.as_bytes() {
            if self.len < TEXT_BYTES {
                self.bytes[self.len] = if b.is_ascii_control() && b != b'\n' {
                    b' '
                } else {
                    b
                };
                self.len += 1;
            }
        }
        Ok(())
    }
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    critical_section::with(|_| {
        let record = record();
        let mut out = Text {
            bytes: text(record),
            len: 0,
        };
        let _ = write!(out, "panic at {} ms: {}", crate::now_ms(), info);
        let _ = write!(out, "\nbacktrace:");
        for frame in esp_backtrace::Backtrace::capture().frames() {
            let _ = write!(out, " {:#x}", frame.program_counter());
        }
        let _ = write!(out, "\nlast log:");
        clock_app::debug::recent(4, |line| {
            let _ = write!(out, "\n{line}");
        });
        let len = out.len;
        let crc = crc32(&text(record)[..len]);
        record[1] = len as u32;
        record[2] = crc;
        record[0] = MAGIC;
        mark_crashed();
        let text = core::str::from_utf8(&text(record)[..len]).unwrap_or("panic");
        esp_println::println!("\n=== PANIC ===\n{text}\n=== resetting ===");
    });
    esp_hal::system::software_reset()
}

/// Log the reset reason and any crash recorded by the previous boot, then clear it.
pub fn report() {
    log::info!("Reset reason: {:?}", esp_hal::system::reset_reason());
    let (total, boots) = boots();
    // The previous boot, if any: how it ended is the reason this one started.
    if let Some(previous) = boots.get(1) {
        log::info!(
            "Boot {total} since power-on; previous ran {} s{}",
            previous.uptime_s,
            if previous.crashed {
                " and panicked"
            } else {
                ""
            }
        );
    }
    let record = record();
    let len = record[1] as usize;
    if record[0] != MAGIC || len > TEXT_BYTES || crc32(&text(record)[..len]) != record[2] {
        record[0] = 0;
        return;
    }
    record[0] = 0;
    let text = core::str::from_utf8(&text(record)[..len]).unwrap_or("unreadable");
    log::warn!("Previous boot crashed:");
    // Log lines are capped at 112 bytes; split on newlines and then on width.
    for line in text.lines() {
        let mut rest = line;
        while !rest.is_empty() {
            let mut cut = rest.len().min(80);
            while !rest.is_char_boundary(cut) {
                cut -= 1;
            }
            log::warn!("| {}", &rest[..cut]);
            rest = &rest[cut..];
        }
    }
}

/// Boot history in RTC fast memory: why each of the last `BOOTS` boots started, whether it
/// panicked, how long it ran and the wall time it last saw. It survives everything except
/// power loss, so brownout or watchdog loops can be diagnosed once the clock is reachable.
const BOOTS: usize = 8;
const HISTORY_MAGIC: u32 = 0x4254_4853; // "BTHS"
/// Magic, boots since power-on, CRC-32 of the rest, then per boot: reason | crashed << 8,
/// uptime seconds, wall-clock seconds (0 if unsynced). Entry `(total - 1) % BOOTS` is current.
/// Then boots since power-on by reset reason code, and panics since power-on.
const REASONS: usize = 32;
const COUNTS: usize = 3 + 3 * BOOTS;
const PANICS: usize = COUNTS + REASONS;
const HISTORY_WORDS: usize = PANICS + 1;
#[ram(unstable(rtc_fast, persistent))]
static mut HISTORY: [u32; HISTORY_WORDS] = [0; HISTORY_WORDS];

fn history() -> &'static mut [u32; HISTORY_WORDS] {
    unsafe { &mut *addr_of_mut!(HISTORY) }
}
fn history_crc(h: &[u32; HISTORY_WORDS]) -> u32 {
    let mut bytes = [0u8; (HISTORY_WORDS - 3) * 4 + 4];
    bytes[..4].copy_from_slice(&h[1].to_le_bytes());
    for (i, word) in h[3..].iter().enumerate() {
        bytes[4 + i * 4..8 + i * 4].copy_from_slice(&word.to_le_bytes());
    }
    crc32(&bytes)
}
fn current(h: &[u32; HISTORY_WORDS]) -> usize {
    3 + 3 * (h[1].wrapping_sub(1) as usize % BOOTS)
}
fn seal(h: &mut [u32; HISTORY_WORDS]) {
    h[2] = history_crc(h);
}

/// Start this boot's entry. Call once, early.
pub fn begin_boot() {
    critical_section::with(|_| {
        let h = history();
        if h[0] != HISTORY_MAGIC || h[2] != history_crc(h) {
            *h = [0; HISTORY_WORDS];
            h[0] = HISTORY_MAGIC;
        }
        h[1] = h[1].wrapping_add(1);
        let i = current(h);
        let reason = esp_hal::system::reset_reason().map_or(0, |r| r as u32 & 0xff);
        h[i] = reason;
        if (reason as usize) < REASONS {
            h[COUNTS + reason as usize] = h[COUNTS + reason as usize].wrapping_add(1);
        }
        h[i + 1] = 0;
        h[i + 2] = 0;
        seal(h);
    });
}
/// Record how long this boot has run and the time it last knew.
pub fn checkpoint(uptime_s: u32, epoch_s: Option<i64>) {
    critical_section::with(|_| {
        let h = history();
        if h[0] != HISTORY_MAGIC || h[1] == 0 {
            return;
        }
        let i = current(h);
        h[i + 1] = uptime_s;
        h[i + 2] = epoch_s.map_or(0, |e| e.clamp(0, u32::MAX as i64) as u32);
        seal(h);
    });
}
fn mark_crashed() {
    let h = history();
    if h[0] == HISTORY_MAGIC && h[1] != 0 {
        let i = current(h);
        h[i] |= 1 << 8;
        h[PANICS] = h[PANICS].wrapping_add(1);
        seal(h);
    }
}
fn reason_name(code: u32) -> heapless::String<16> {
    let mut name = heapless::String::new();
    match esp_hal::rtc_cntl::SocResetReason::from_repr(code as usize) {
        Some(r) => {
            let _ = write!(name, "{r:?}");
        }
        None => {
            let _ = write!(name, "Code{code}");
        }
    }
    name
}
/// Counts since power-on: boots by reset reason, and panics.
pub fn counts() -> (heapless::Vec<(heapless::String<16>, u32), 8>, u32) {
    let h = history();
    let mut resets = heapless::Vec::new();
    if h[0] != HISTORY_MAGIC || h[2] != history_crc(h) {
        return (resets, 0);
    }
    for code in 0..REASONS {
        if h[COUNTS + code] != 0 {
            let _ = resets.push((reason_name(code as u32), h[COUNTS + code]));
        }
    }
    (resets, h[PANICS])
}
/// Boots since power-on and the history, newest first.
pub fn boots() -> (u32, heapless::Vec<clock_app::debug::Boot, BOOTS>) {
    let h = history();
    let mut list = heapless::Vec::new();
    if h[0] != HISTORY_MAGIC || h[2] != history_crc(h) {
        return (0, list);
    }
    let total = h[1];
    for back in 0..(total as usize).min(BOOTS) {
        let i = 3 + 3 * ((total as usize - 1 - back) % BOOTS);
        let _ = list.push(clock_app::debug::Boot {
            reason: reason_name(h[i] & 0xff),
            crashed: h[i] & (1 << 8) != 0,
            uptime_s: h[i + 1],
            last_seen: (h[i + 2] != 0).then_some(h[i + 2] as i64),
        });
    }
    (total, list)
}
