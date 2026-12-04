#![no_std]
#![no_main]

mod network;
mod ota;
mod scan;
mod storage;
mod weather;
extern crate alloc;

use clock_app::App;
use core::cell::RefCell;
use display_core::{BLANK, FRAME_US, Pins, Plan, shift_latch};
use embassy_executor::Spawner;
use embassy_sync::{
    blocking_mutex::{Mutex as BlockingMutex, raw::CriticalSectionRawMutex},
    mutex::Mutex,
};
use embassy_time::{Duration, Instant, Timer};
use esp_backtrace as _;
use esp_hal::ram;
use esp_hal::{
    gpio::{Level, Output, OutputConfig},
    interrupt::{Priority, software::SoftwareInterruptControl},
    timer::timg::TimerGroup,
};
use portable_atomic::{AtomicBool, AtomicU32, Ordering};
use static_cell::StaticCell;

esp_bootloader_esp_idf::esp_app_desc!();
static APP: Mutex<CriticalSectionRawMutex, Option<App>> = Mutex::new(None);
static PLAN: BlockingMutex<CriticalSectionRawMutex, RefCell<Option<Plan>>> =
    BlockingMutex::new(RefCell::new(None));
static FLASH_BUSY: AtomicBool = AtomicBool::new(false);
static MISSES: AtomicU32 = AtomicU32::new(0);
static LATENESS: BlockingMutex<
    CriticalSectionRawMutex,
    RefCell<clock_app::telemetry::LatencyHistogram>,
> = BlockingMutex::new(RefCell::new(clock_app::telemetry::LatencyHistogram::new()));
static SHIFT: AtomicU32 = AtomicU32::new(0);
static CLOCK: Mutex<CriticalSectionRawMutex, WallClock> = Mutex::new(WallClock {
    epoch_ms: 0,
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
struct OutputPins {
    data: Output<'static>,
    clock: Output<'static>,
    latch: Output<'static>,
}
impl Pins for OutputPins {
    #[inline]
    fn settle(&mut self) {
        esp_hal::delay::Delay::new().delay_micros(1);
    }
    #[inline]
    fn clock(&mut self, h: bool) {
        self.clock
            .set_level(if h { Level::High } else { Level::Low });
    }
    #[inline]
    fn data(&mut self, h: bool) {
        self.data
            .set_level(if h { Level::High } else { Level::Low });
    }
    #[inline]
    fn latch(&mut self, h: bool) {
        self.latch
            .set_level(if h { Level::High } else { Level::Low });
    }
}

/// Interrupt executor owns the pins. It never locks application state, logs or allocates.
#[embassy_executor::task]
async fn display(mut pins: OutputPins) {
    shift_latch(&mut pins, BLANK);
    let mut start = Instant::now();
    let mut previous = u64::MAX;
    let mut active = PLAN.lock(|p| *p.borrow());
    loop {
        let now = Instant::now();
        let elapsed = (now - start).as_micros();
        if elapsed >= FRAME_US as u64 {
            let skipped = elapsed / FRAME_US as u64;
            if skipped > 1 {
                MISSES.fetch_add((skipped - 1) as u32, Ordering::Relaxed);
            }
            start += Duration::from_micros(skipped * FRAME_US as u64);
            active = PLAN.lock(|p| *p.borrow());
        }
        let offset = (Instant::now() - start).as_micros() as u32;
        let (word, next) = if FLASH_BUSY.load(Ordering::Relaxed) {
            (BLANK, FRAME_US)
        } else {
            active.map_or((BLANK, FRAME_US), |p| p.word_at(offset))
        };
        if word != previous {
            let before = Instant::now();
            shift_latch(&mut pins, word);
            SHIFT.fetch_max(
                (Instant::now() - before).as_micros() as u32,
                Ordering::Relaxed,
            );
            previous = word;
        }
        let deadline = start + Duration::from_micros(next as u64);
        Timer::at(deadline).await;
        let late = (Instant::now() - deadline).as_micros().min(u32::MAX as u64) as u32;
        LATENESS.lock(|histogram| histogram.borrow_mut().observe(late));
        if late >= display_core::MIN_PHASE_US {
            MISSES.fetch_add(1, Ordering::Relaxed);
        }
    }
}

#[embassy_executor::task]
async fn application() {
    let mut next = Instant::now();
    loop {
        let now = now_ms();
        let (epoch, synced) = {
            let c = CLOCK.lock().await;
            (
                c.epoch_ms + now.saturating_sub(c.at_ms) as i64,
                c.valid && now.saturating_sub(c.last_sync_ms) < 8 * 3600 * 1000,
            )
        };
        {
            let mut guard = APP.lock().await;
            let app = guard.as_mut().unwrap();
            app.health.time_synced = synced;
            app.health.free_heap = esp_alloc::HEAP.free() as u32;
            app.health.missed_phases = MISSES.load(Ordering::Relaxed) as u64;
            app.display_lateness = LATENESS.lock(|histogram| *histogram.borrow());
            app.health.max_shift_us = SHIFT.load(Ordering::Relaxed);
            app.tick(epoch, now);
            let plan = app.plan;
            PLAN.lock(|p| p.replace(Some(plan)));
        }
        next += Duration::from_millis(20);
        if next < Instant::now() {
            next = Instant::now() + Duration::from_millis(20);
        }
        Timer::at(next).await;
    }
}

#[embassy_executor::task]
async fn chip_temperature(sensor: esp_hal::tsens::TemperatureSensor<'static>) {
    Timer::after_millis(1).await;
    loop {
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

#[esp_rtos::main]
async fn main(spawner: Spawner) {
    let peripherals =
        esp_hal::init(esp_hal::Config::default().with_cpu_clock(esp_hal::clock::CpuClock::max()));
    esp_alloc::heap_allocator!(#[ram(reclaimed)] size:64*1024);
    esp_alloc::heap_allocator!(size:36*1024);
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    let swi = SoftwareInterruptControl::new(peripherals.SW_INTERRUPT);
    esp_rtos::start(timg0.timer0, swi.software_interrupt0);
    static LOGGER: clock_app::debug::Logger = clock_app::debug::Logger {
        output: |line| esp_println::println!("{}", line),
        now: now_ms,
    };
    clock_app::debug::init(&LOGGER);
    log::info!("Starting {}", env!("CARGO_PKG_NAME"));

    // All display timing lives on a bounded interrupt executor on this same CPU.
    static DISPLAY_EXECUTOR: StaticCell<esp_rtos::embassy::InterruptExecutor<1>> =
        StaticCell::new();
    let display_spawner = DISPLAY_EXECUTOR
        .init(esp_rtos::embassy::InterruptExecutor::new(
            swi.software_interrupt1,
        ))
        .start(Priority::Priority2);
    let pins = OutputPins {
        data: Output::new(peripherals.GPIO2, Level::Low, OutputConfig::default()),
        clock: Output::new(peripherals.GPIO20, Level::Low, OutputConfig::default()),
        latch: Output::new(peripherals.GPIO9, Level::Low, OutputConfig::default()),
    };
    display_spawner.spawn(display(pins).unwrap());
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
    *APP.lock().await = Some(app);
    spawner.spawn(application().unwrap());
    let sensor = esp_hal::tsens::TemperatureSensor::new(
        peripherals.TSENS,
        esp_hal::tsens::Config::default(),
    )
    .unwrap();
    spawner.spawn(chip_temperature(sensor).unwrap());
    spawner.spawn(storage::worker(store).unwrap());
    network::start(spawner, peripherals.WIFI).await;
}
