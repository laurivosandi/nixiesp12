#![no_std]
#![no_main]

mod crash;
mod network;
mod ota;
mod scan;
mod storage;
mod weather;
extern crate alloc;

use clock_app::App;
use core::cell::RefCell;
use core::ptr::addr_of_mut;
use display_core::{FRAME_BYTES, FRAME_US, Plan, Scene, i2s_frame, offset_from_probe};
use embassy_executor::Spawner;
use embassy_sync::{
    blocking_mutex::{Mutex as BlockingMutex, raw::CriticalSectionRawMutex},
    mutex::Mutex,
    signal::Signal,
};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use esp_hal::ram;
use esp_hal::{
    dma::DmaDescriptor,
    i2s::master::{Channels, Config as I2sConfig, DataFormat, I2s, Polarity, UnitConfig, WsWidth},
    interrupt::{Priority, software::SoftwareInterruptControl},
    time::Rate,
    timer::timg::TimerGroup,
};
use portable_atomic::{AtomicU32, Ordering};
use static_cell::StaticCell;

esp_bootloader_esp_idf::esp_app_desc!();
static APP: Mutex<CriticalSectionRawMutex, Option<App>> = Mutex::new(None);
static SCENE: BlockingMutex<CriticalSectionRawMutex, RefCell<Option<Scene>>> =
    BlockingMutex::new(RefCell::new(None));
/// Wakes the display task when the scene changes. Between changes a still
/// scene needs no CPU: the DMA replays its frame by itself.
static REDRAW: Signal<CriticalSectionRawMutex, ()> = Signal::new();
/// Wake the tasks that act on application state changed outside its tick: an HTTP write,
/// a saved configuration, a weather result or a time sync. Each waits on its own signal
/// with a timeout, so a missed wake only delays work.
static TICK: Signal<CriticalSectionRawMutex, ()> = Signal::new();
fn app_changed() {
    TICK.signal(());
    storage::WORK.signal(());
    weather::WORK.signal(());
}
static REBUILDS: AtomicU32 = AtomicU32::new(0);
/// GDMA end-of-descriptor interrupts on the display channel. In circular mode esp-hal marks
/// every descriptor as end of frame, so each frame of the three-descriptor ring counts three.
static DMA_EOFS: AtomicU32 = AtomicU32::new(0);
/// GDMA channel 0 interrupt status and clear registers; OUT_EOF is bit 4.
const GDMA_CH0_INT_ST: *const u32 = 0x6003_f004 as *const u32;
const GDMA_CH0_INT_ENA: *mut u32 = 0x6003_f008 as *mut u32;
const GDMA_CH0_INT_CLR: *mut u32 = 0x6003_f00c as *mut u32;
const OUT_EOF: u32 = 1 << 4;

/// Counts frames actually sent to the shift registers, for metrics and stall detection.
#[esp_hal::handler(priority = esp_hal::interrupt::Priority::Priority1)]
fn display_dma_done() {
    unsafe {
        let status = GDMA_CH0_INT_ST.read_volatile();
        GDMA_CH0_INT_CLR.write_volatile(status);
        if status & OUT_EOF != 0 {
            DMA_EOFS.fetch_add(1, Ordering::Relaxed);
        }
    }
}
static REBUILD_US: AtomicU32 = AtomicU32::new(0);
/// Wakeups per task, by `Task` index; the application counts its own ticks.
#[derive(Clone, Copy)]
enum Task {
    Display,
    Storage,
    Weather,
    Wifi,
    Http,
    Events,
    Sntp,
    Temperature,
    Dhcp,
    Dns,
}
const TASKS: [&str; 10] = [
    "display",
    "storage",
    "weather",
    "wifi",
    "http",
    "events",
    "sntp",
    "temperature",
    "dhcp",
    "dns",
];
static WAKEUPS: [AtomicU32; TASKS.len()] = [const { AtomicU32::new(0) }; TASKS.len()];
fn woke(task: Task) {
    WAKEUPS[task as usize].fetch_add(1, Ordering::Relaxed);
}
/// Buffer switches the DMA did not confirm in time; expected to stay zero.
static SLOW_SWITCHES: AtomicU32 = AtomicU32::new(0);
static CLOCK: Mutex<CriticalSectionRawMutex, WallClock> = Mutex::new(WallClock {
    epoch_ms: clock_app::BUILD_TIME * 1000,
    at_ms: 0,
    last_sync_ms: 0,
    valid: false,
});
struct WallClock {
    epoch_ms: i64,
    at_ms: u64,
    last_sync_ms: u64,
    valid: bool,
}
fn now_ms() -> u64 {
    Instant::now().as_millis()
}
/// 74HC595 chain on I2S0, TDM with three 16-bit channels so one I2S frame is one 48-bit word:
/// BCLK GPIO20 -> SRCLK, DOUT GPIO2 -> SER, WS GPIO9 -> RCLK (a one-bit pulse per frame, so
/// every word latches by itself). DMA replays a one-frame buffer forever; see `i2s_frame`.
///
/// 26,042 Hz gives BCLK = 4/3 MHz: 36 µs per word (WORD_US). At twice this rate the I2S
/// stopped the clock's Wi-Fi transmissions from arriving (even with no pins routed): clients
/// joined the setup network but got almost no replies. Do not raise it without retesting.
const WORD_RATE: Rate = Rate::from_hz(26_042);
/// 640 kHz MCLK, 128 kHz BCLK: slow enough for the CPU to sample every bit while probing.
const PROBE_RATE: Rate = Rate::from_hz(2_500);
/// GPIO_IN_REG: pin levels. Output pins keep their input path, so this reads what I2S drives.
const GPIO_IN: *const u32 = 0x6000_403c as *const u32;
const SER: u32 = 2;
const RCLK: u32 = 9;
const SRCLK: u32 = 20;
/// WS offset used if probing fails: the latch right at the frame boundary.
const DEFAULT_OFFSET: u32 = 0;
/// Peripherals for the display. The display task owns them.
struct ShiftPeripherals {
    i2s: esp_hal::peripherals::I2S0<'static>,
    ser: esp_hal::peripherals::GPIO2<'static>,
    rclk: esp_hal::peripherals::GPIO9<'static>,
    srclk: esp_hal::peripherals::GPIO20<'static>,
    dma: esp_hal::peripherals::DMA_CH0<'static>,
}
/// Two frame buffers, each replayed through its own descriptor ring. The live ring loops on
/// itself; switching relinks its last descriptor to the other ring, which the DMA follows at
/// the end of the frame. The CPU only writes a buffer the DMA has left.
static mut BUFFERS: [[u8; FRAME_BYTES]; 2] = [[0; FRAME_BYTES]; 2];
static mut RINGS: [[DmaDescriptor; 3]; 2] = [[DmaDescriptor::EMPTY; 3]; 2];
fn buffer(index: usize) -> *mut [u8; FRAME_BYTES] {
    unsafe { addr_of_mut!(BUFFERS[index]) }
}
fn ring(index: usize) -> *mut DmaDescriptor {
    unsafe { addr_of_mut!(RINGS[index]) }.cast()
}
/// Point ring `index`'s last descriptor at ring `to`. A single word write: the DMA takes
/// either the old or the new link at the frame boundary.
fn link(index: usize, to: usize) {
    unsafe { addr_of_mut!((*ring(index).add(2)).next).write_volatile(ring(to)) };
}
fn i2s_config(rate: Rate) -> I2sConfig {
    I2sConfig::new_tdm_pcm_short().with_tx_config(
        UnitConfig::new_tdm_pcm_short()
            .with_sample_rate(rate)
            .with_channels(Channels::new(3, 0b111, None))
            .with_data_format(DataFormat::Data16Channel16)
            .with_ws_width(WsWidth::Bit)
            .with_ws_polarity(Polarity::ActiveHigh)
            .with_msb_shift(false),
    )
}
/// Sample the pins like the 74HC595s do and return the word latched on the fourth WS edge.
fn capture() -> Option<u64> {
    let level = |levels: u32, pin: u32| (levels >> pin) & 1;
    critical_section::with(|_| {
        let mut previous = unsafe { GPIO_IN.read_volatile() };
        let (mut shift, mut latches) = (0u64, 0);
        for _ in 0..400_000 {
            let levels = unsafe { GPIO_IN.read_volatile() };
            let rose = levels & !previous;
            // A simultaneous edge latches the register before it shifts, as in the 74HC595.
            if level(rose, RCLK) == 1 {
                latches += 1;
                if latches == 4 {
                    return Some(shift & ((1 << 48) - 1));
                }
            }
            if level(rose, SRCLK) == 1 {
                shift = shift << 1 | level(levels, SER) as u64;
            }
            previous = levels;
        }
        None
    })
}
/// Find when WS rises within the I2S frame by replaying probe words at a low bit rate.
/// Returns what the chain latched if the offset cannot be confirmed.
fn probe(p: &mut ShiftPeripherals) -> Result<u32, [Option<u64>; 2]> {
    const CHECK: u64 = 0x1234_5678_9abc;
    let i2s = I2s::new(p.i2s.reborrow(), p.dma.reborrow(), i2s_config(PROBE_RATE)).unwrap();
    let mut tx = i2s
        .i2s_tx
        .with_bclk(p.srclk.reborrow())
        .with_ws(p.rclk.reborrow())
        .with_dout(p.ser.reborrow())
        .build(unsafe { &mut *addr_of_mut!(RINGS[1]) });
    let mut run = |word: u64, offset: u32| {
        i2s_frame(&Plan::constant(word), offset, unsafe { &mut *buffer(1) });
        let transfer = tx.write_dma_circular(unsafe { &*buffer(1) }).ok()?;
        let seen = capture();
        drop(transfer);
        seen
    };
    let first = run(1, 0);
    let offset = first.and_then(offset_from_probe);
    let check = offset.and_then(|offset| run(CHECK, offset));
    match (offset, check) {
        (Some(offset), Some(CHECK)) => Ok(offset),
        _ => Err([first, check]),
    }
}
/// GDMA channel 0 OUT_DSCR and OUT_DSCR_BF0: the outlink descriptor being read, and the
/// one before it.
const OUT_DSCR_CH0: *const u32 = 0x6003_f0f0 as *const u32;
const OUT_DSCR_BF0_CH0: *const u32 = 0x6003_f0f4 as *const u32;
/// Whether the DMA has moved fully into ring `index`, so the other buffer is free to rewrite.
fn reading(index: usize) -> bool {
    let start = ring(index) as u32;
    let inside = |register: *const u32| {
        let address = unsafe { register.read_volatile() };
        (start..start + 3 * size_of::<DmaDescriptor>() as u32).contains(&address)
    };
    inside(OUT_DSCR_CH0) && inside(OUT_DSCR_BF0_CH0)
}
/// The plan for now, and whether it changes with time (a crossfade in progress).
fn plan_now() -> (Plan, bool) {
    match SCENE.lock(|s| *s.borrow()) {
        Some(scene) => {
            let now = now_ms();
            (scene.plan(now), scene.mix(now) < 1000)
        }
        None => (Plan::BLANK, false),
    }
}

/// Drive the shift-register lines (GPIO2, 9, 20) at the weakest pad strength, 5 mA: softer
/// edges radiate less near the antenna, and it still drives the 74HC595 inputs.
fn soften_edges() {
    const IO_MUX: usize = 0x6000_9000;
    for pin in [2usize, 9, 20] {
        let reg = (IO_MUX + 4 + 4 * pin) as *mut u32;
        // FUN_DRV, bits 10..11: 0 is about 5 mA.
        unsafe { reg.write_volatile(reg.read_volatile() & !(3 << 10)) };
    }
}
/// Interrupt executor owns the pins. Output timing is entirely I2S + DMA: the CPU only
/// encodes a new frame into the idle buffer when the plan changes and relinks the rings.
#[embassy_executor::task]
async fn display(mut p: ShiftPeripherals) {
    let offset = match probe(&mut p) {
        Ok(offset) => {
            log::info!("Display I2S probe: WS latches {offset} bits into each frame");
            offset
        }
        Err(seen) => {
            log::warn!("Display I2S probe failed (latched {seen:x?}); using default");
            DEFAULT_OFFSET
        }
    };
    let mut shown = Plan::BLANK;
    i2s_frame(&shown, offset, unsafe { &mut *buffer(0) });
    let i2s = I2s::new(p.i2s, p.dma, i2s_config(WORD_RATE)).unwrap();
    let mut tx = i2s
        .i2s_tx
        .with_bclk(p.srclk)
        .with_ws(p.rclk)
        .with_dout(p.ser)
        .build(unsafe { &mut *addr_of_mut!(RINGS[0]) });
    soften_edges();
    // Ring 1 mirrors ring 0's chunking over buffer 1.
    let _transfer = tx.write_dma_circular(unsafe { &*buffer(0) }).unwrap();
    // The display runs the DMA without esp-hal's interrupt handling: count its frames here.
    esp_hal::interrupt::bind_handler(esp_hal::peripherals::Interrupt::DMA_CH0, display_dma_done);
    unsafe {
        GDMA_CH0_INT_CLR.write_volatile(OUT_EOF);
        GDMA_CH0_INT_ENA.write_volatile(GDMA_CH0_INT_ENA.read_volatile() | OUT_EOF);
    }
    unsafe {
        let base = buffer(0) as usize;
        for i in 0..3 {
            let from = ring(0).add(i);
            let to = ring(1).add(i);
            *to = *from;
            (*to).buffer = (buffer(1) as *mut u8).add((*from).buffer as usize - base);
            (*to).next = ring(1).add((i + 1) % 3);
        }
    }
    let mut live = 0;
    let frame = Duration::from_micros(FRAME_US as u64);
    loop {
        woke(Task::Display);
        // Plan every frame during a crossfade, so it advances at the PWM rate. Otherwise
        // sleep until the application publishes a change; the timeout is only a backstop.
        let (next, animating) = plan_now();
        if next == shown {
            if animating {
                Timer::after(frame).await;
            } else {
                let _ = with_timeout(Duration::from_secs(1), REDRAW.wait()).await;
            }
            continue;
        }
        let spare = 1 - live;
        let before = Instant::now();
        i2s_frame(&next, offset, unsafe { &mut *buffer(spare) });
        REBUILD_US.fetch_max(
            (Instant::now() - before).as_micros() as u32,
            Ordering::Relaxed,
        );
        REBUILDS.fetch_add(1, Ordering::Relaxed);
        core::sync::atomic::fence(Ordering::SeqCst);
        link(spare, spare);
        link(live, spare);
        (live, shown) = (spare, next);
        // The old buffer may be rewritten only once the DMA has left it: within a frame and
        // a third. Polling a quarter frame at a time keeps rebuilds close to every frame.
        let deadline = Instant::now() + 3 * frame;
        while !reading(live) {
            if Instant::now() >= deadline {
                SLOW_SWITCHES.fetch_add(1, Ordering::Relaxed);
                break;
            }
            Timer::after(frame / 4).await;
            woke(Task::Display);
        }
    }
}

#[embassy_executor::task]
async fn application() {
    let mut slow_reported = 0;
    let mut published = None;
    let mut checkpoint_s = 0;
    let (mut dma_eofs, mut last_eofs) = (0u64, 0u32);
    loop {
        let slow = SLOW_SWITCHES.load(Ordering::Relaxed);
        if slow != slow_reported && slow.is_power_of_two() {
            log::warn!("Display: {slow} buffer switches not confirmed by the DMA in time");
            slow_reported = slow;
        }
        let now = now_ms();
        let (offered, stale_ms) = {
            let mut g = APP.lock().await;
            let app = g.as_mut().unwrap();
            (
                app.browser_time_ms.take(),
                app.settings.config.sync_stale_ms(),
            )
        };
        if let Some(epoch_ms) = offered {
            let mut c = CLOCK.lock().await;
            let synced = c.valid && now.saturating_sub(c.last_sync_ms) < stale_ms;
            if !synced {
                // Counts as a sync, so the display stops showing stale time; SNTP still
                // replaces it as soon as it succeeds.
                c.epoch_ms = epoch_ms;
                c.at_ms = now;
                c.last_sync_ms = now;
                c.valid = true;
                log::info!("Time set from browser");
            }
        }
        let (epoch, synced) = {
            let c = CLOCK.lock().await;
            (
                c.epoch_ms + now.saturating_sub(c.at_ms) as i64,
                c.valid && now.saturating_sub(c.last_sync_ms) < stale_ms,
            )
        };
        // Boot history: how long this boot has run, every 10 s.
        let uptime_s = (now / 1000) as u32;
        if uptime_s >= checkpoint_s + 10 {
            checkpoint_s = uptime_s;
            crash::checkpoint(uptime_s, synced.then_some(epoch / 1000));
        }
        {
            let mut guard = APP.lock().await;
            let app = guard.as_mut().unwrap();
            app.health.time_synced = synced;
            app.health.free_heap = esp_alloc::HEAP.free() as u32;
            app.health.frame_rebuilds = REBUILDS.load(Ordering::Relaxed) as u64;
            // The interrupt's counter wraps after months; accumulate it into 64 bits.
            let eofs = DMA_EOFS.load(Ordering::Relaxed);
            dma_eofs += eofs.wrapping_sub(last_eofs) as u64;
            last_eofs = eofs;
            app.health.frames_sent = dma_eofs / 3;
            app.health.max_rebuild_us = REBUILD_US.load(Ordering::Relaxed);
            app.health.wakeups.clear();
            for (task, count) in TASKS.iter().zip(&WAKEUPS) {
                let _ = app
                    .health
                    .wakeups
                    .push((task, count.load(Ordering::Relaxed)));
            }
            app.tick(epoch, now);
            let scene = Some(app.scene);
            if scene != published {
                SCENE.lock(|s| s.replace(scene));
                REDRAW.signal(());
                published = scene;
            }
        }
        // Sleep until the shown frame can next change by itself (crossfades are planned
        // by the display task) or until something changes the application.
        let later = now_ms();
        let wait = clock_app::next_tick_ms(epoch + (later - now) as i64, later);
        let _ = with_timeout(Duration::from_millis(wait), TICK.wait()).await;
    }
}

#[embassy_executor::task]
async fn chip_temperature(sensor: esp_hal::tsens::TemperatureSensor<'static>) {
    Timer::after_millis(1).await;
    loop {
        woke(Task::Temperature);
        let temperature = sensor.get_temperature().to_celsius();
        APP.lock()
            .await
            .as_mut()
            .unwrap()
            .health
            .chip_temperature_celsius =
            if temperature.is_finite() && (-40.0..=125.0).contains(&temperature) {
                Some(temperature)
            } else {
                None
            };
        Timer::after_secs(1).await;
    }
}

/// Logs a heartbeat, and keeps the watchdog fed while the Wi-Fi task makes progress. If
/// this executor hangs, or the Wi-Fi task stops waking for a minute, the watchdog resets
/// the chip within 30 s; the next boot logs and counts the reset.
#[embassy_executor::task]
async fn heartbeat(mut wdt: esp_hal::timer::timg::Wdt<esp_hal::peripherals::TIMG1<'static>>) {
    use esp_hal::timer::timg::{MwdtStage, MwdtStageAction};
    wdt.set_timeout(MwdtStage::Stage0, esp_hal::time::Duration::from_secs(30));
    wdt.set_stage_action(MwdtStage::Stage0, MwdtStageAction::ResetSystem);
    wdt.enable();
    let mut wifi_seen = WAKEUPS[Task::Wifi as usize].load(Ordering::Relaxed);
    let mut wifi_moved = now_ms();
    let mut next_log = 0;
    loop {
        let now = now_ms();
        let wifi = WAKEUPS[Task::Wifi as usize].load(Ordering::Relaxed);
        if wifi != wifi_seen {
            wifi_seen = wifi;
            wifi_moved = now;
        }
        let stalled = now - wifi_moved;
        if stalled < 60_000 {
            wdt.feed();
        }
        if now >= next_log {
            next_log = now + 10_000;
            log::info!(
                "Alive {} s: heap free {} B, Wi-Fi task last woke {} ms ago",
                now / 1000,
                esp_alloc::HEAP.free(),
                stalled
            );
        }
        Timer::after_secs(2).await;
    }
}

#[esp_rtos::main]
async fn main(spawner: Spawner) {
    // 80 MHz is plenty: display timing comes from I2S on the fixed 160 MHz PLL, and a frame
    // encodes in well under a millisecond. Half the clock, less heat.
    let peripherals =
        esp_hal::init(esp_hal::Config::default().with_cpu_clock(esp_hal::clock::CpuClock::_80MHz));
    esp_alloc::heap_allocator!(#[ram(reclaimed)] size:64*1024);
    // About 36 KiB of heap stays free in use. HTTP request state is static (see network.rs),
    // so the heap mostly serves the radio driver.
    esp_alloc::heap_allocator!(size:8*1024);
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    let swi = SoftwareInterruptControl::new(peripherals.SW_INTERRUPT);
    esp_rtos::start(timg0.timer0, swi.software_interrupt0);
    static LOGGER: clock_app::debug::Logger = clock_app::debug::Logger {
        // CR LF, so plain serial terminals (picocom) start each line at the left.
        output: |line| esp_println::print!("{}\r\n", line),
        now: now_ms,
    };
    clock_app::debug::init(&LOGGER);
    {
        let mac = esp_hal::efuse::base_mac_address();
        log::info!(
            "Starting {} {}, MAC {}, chip v{}.{}",
            env!("CARGO_PKG_NAME"),
            clock_app::BUILD_ID,
            network::Mac(mac.as_bytes()),
            esp_hal::efuse::chip_revision().major,
            esp_hal::efuse::chip_revision().minor
        );
    }
    crash::begin_boot();
    crash::report();

    // All display timing lives on a bounded interrupt executor on this same CPU.
    static DISPLAY_EXECUTOR: StaticCell<esp_rtos::embassy::InterruptExecutor<1>> =
        StaticCell::new();
    let display_spawner = DISPLAY_EXECUTOR
        .init(esp_rtos::embassy::InterruptExecutor::new(
            swi.software_interrupt1,
        ))
        .start(Priority::Priority2);
    let shift_peripherals = ShiftPeripherals {
        i2s: peripherals.I2S0,
        ser: peripherals.GPIO2,
        rclk: peripherals.GPIO9,
        srclk: peripherals.GPIO20,
        dma: peripherals.DMA_CH0,
    };
    // `NIXIE_DISPLAY=off` at build time leaves the shift registers idle: no I2S clock on
    // GPIO20 (also the UART's RX pin) and no fast edges near the radio, for Wi-Fi triage.
    if option_env!("NIXIE_DISPLAY") == Some("off") {
        log::warn!("Display output disabled at build time");
        let _ = shift_peripherals;
    } else {
        display_spawner.spawn(display(shift_peripherals).unwrap());
    }
    let flash = esp_storage::FlashStorage::new(peripherals.FLASH);
    let (store, settings, version) = storage::open(flash);
    let mut settings = settings.unwrap_or_default();
    // Optional compile-time bootstrap; stored credentials take precedence. Never logged.
    if settings.credentials.ssid.is_empty()
        && let Some(ssid) = option_env!("NIXIE_WIFI_SSID")
    {
        if let Ok(s) = ssid.try_into() {
            settings.credentials.ssid = s;
        }
        if let Some(password) = option_env!("NIXIE_WIFI_PASSWORD")
            && let Ok(p) = password.try_into()
        {
            settings.credentials.password = p;
        }
        if settings.credentials.validate().is_err() {
            settings.credentials = clock_app::Credentials::default();
            log::warn!("Invalid bootstrap credentials; use setup AP");
        }
    }
    let mut app = App::new(settings, version);
    app.health.firmware_slot = storage::running_slot();
    log::info!(
        "Running OTA slot {}",
        app.health.firmware_slot.unwrap_or(255)
    );
    (app.boot_count, app.boots) = crash::boots();
    (app.resets, app.panics) = crash::counts();
    *APP.lock().await = Some(app);
    spawner.spawn(application().unwrap());
    let sensor = esp_hal::tsens::TemperatureSensor::new(
        peripherals.TSENS,
        esp_hal::tsens::Config::default(),
    )
    .unwrap();
    spawner.spawn(chip_temperature(sensor).unwrap());
    spawner.spawn(heartbeat(TimerGroup::new(peripherals.TIMG1).wdt).unwrap());
    spawner.spawn(storage::worker(store).unwrap());
    network::start(spawner, peripherals.WIFI).await;
}
