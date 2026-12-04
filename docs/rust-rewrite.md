# ESP32-C3 Rust rewrite plan

Date: 2026-11-30. Status: shared Rust application and Linux executable implemented; C3 firmware builds. See the [implementation README](../firmware/esp32c3-rust/README.md) for commands and validation. Physical C3 timing and soak validation remain outstanding.

Develop most of the application as an ordinary Linux executable, then deploy the same Rust application logic and web UI to the existing ESP32-C3. Production adds Wi-Fi/PHY blobs, flash storage and an I2S/DMA Nixie output adapter. Keep the LilyGO T-01C3 and existing display wiring. The [Rust workspace README](../firmware/esp32c3-rust/README.md) documents the implemented behavior, build and API. Earlier firmware reviews informed the timing and ownership requirements below.

The ESP32-C3 is the production target. It has one CPU core: Wi-Fi, display output and application services share it. There is no separate radio CPU available for application work, and this plan requires no board replacement. See [Espressif's C3 specification](https://www.espressif.com/en/products/socs/esp32-c3).

The current implementation has completed a hardware OTA switch from slot 0 to slot 1 with settings retained. Display output has moved from bit-banged GPIO to I2S with DMA replaying a frame buffer; see [C3 display output](#c3-display-output-i2s-and-dma).

## Target stack

Use a portable `no_std` Rust application library with a native Linux `std` runner and an embedded runner using `esp-hal`, `esp-rtos`, Embassy async tasks, `esp-radio` and `embassy-net`. Remove Arduino, WiFiManager and FreeRTOS from the replacement application. Use a clean Rust-only flash layout and settings format; no legacy imports or partition compatibility.

`esp-radio` retains precompiled radio drivers and requires an allocator and a preemptive scheduler. Start `esp-rtos` before initializing the radio. Embassy tasks on a shared executor cooperate; long synchronous work still blocks that executor. Display timing is left to I2S and DMA, so the CPU only prepares frames and does yielding application work. The upstream radio documentation requires optimization level 2 or 3, including appropriate development-profile overrides. See [esp-radio requirements](https://docs.espressif.com/projects/rust/esp-radio/0.18.0/esp32c3/esp_radio/index.html) and [esp-rtos Embassy integration](https://docs.espressif.com/projects/rust/esp-rtos/0.2.0/esp32c3/esp_rtos/index.html).

Use `embassy-net` for DHCP, DNS, TCP and UDP; implement SNTP and bounded HTTP services above it. See [network stack capabilities](https://docs.embassy.dev/embassy-net/git/default/index.html). Select a mutually compatible released crate set during bring-up and commit `Cargo.lock`, `rust-toolchain.toml`, target configuration and enabled features. The documentation versions above are references, not an assertion that those versions form a compatible dependency set.

Enable Wi-Fi station and provisioning AP support. Leave BLE, ESP-NOW, mesh and enterprise authentication disabled unless a concrete requirement appears. Retaining radio blobs means using the versions shipped with the selected Rust stack, not linking arbitrary Arduino archives into Rust. Record their source, version, licenses and hashes.

## Ownership and source layout

Proposed workspace under `firmware/esp32c3-rust/`:

| Component | Responsibility |
| --- | --- |
| `display-core` | Pure `no_std` model: numeric values, rotation selection, calendar formatting, encoding, dimming and transitions |
| `clock-app` | Shared service logic: configuration validation, HTTP routes/serialization, SSE events, weather fetching/parsing policy, cached readings and telemetry |
| `web/` | One set of HTML/CSS/JS assets embedded in both executables, including the SVG preview |
| `clock-host` | Thin Linux runner: native TCP/TLS, timers, files, injected data and a recording/display-preview output adapter |
| `clock-c3` | Thin C3 runner: Embassy sockets/TLS, radio, timers, flash and I2S/DMA display output |

Define explicit configuration, reading, time, frame-plan and telemetry types. Keep platform adapters small: clock/timer, byte-stream transport, storage, network status and display output. Share bounded HTTP parsing, routing, weather decoding and configuration state machines; platform-specific socket/executor types stay in runners. Keep civil-time conversion behind an adapter; use the shared offline IANA database and Automatic/On/Off DST modes.

## Generic display rotations

The UI exposes Time, Date and Weather in that fixed order, each with a dwell duration and enabled flag. The underlying model retains generic typed readings. Start with time (10 seconds), date (3 seconds), and outdoor temperature (5 seconds when fresh). Adding a numeric source such as indoor temperature or humidity must not require changing GPIO code or the rotation scheduler.

Represent a reading with a fixed-point numeric value, unit, source ID, sample timestamp and validity/freshness state. No provider JSON or network calls enter the renderer. Keep absent, invalid and expired values distinct from zero. Use monotonic time for rotation and transition progress. Skip unavailable entries and retain a time fallback if none are usable.

Render a physical frame containing six optional digits, the four existing neon separator bits, brightness and optional transition data. A board-specific encoder maps it to the existing 48-bit shift-register word. UI metadata separately carries labels, units and signed values. IN-12 tubes cannot draw arbitrary text, a minus sign or a degree symbol. Specify a consistent temperature layout using two fractional digits and the right separator as the decimal marker, with a distinct left-neon indication for negative values; show a legend in the UI. Never silently display a negative temperature as positive. Unsupported magnitudes produce an unavailable frame, not wrapped digits. Validate the physical sign/separator convention on the real clock.

```mermaid
flowchart LR
    HTTP[Configuration HTTP] --> Validate[Validate complete settings]
    Validate --> Store[Storage owner]
    Store --> Config[Committed configuration snapshot]
    NTP[SNTP and time service] --> Time[Time snapshot]
    Weather[Weather service / other sources] --> Readings[Cached typed readings]
    Config --> Model[Pure Rust clock model]
    Time --> Model
    Readings --> Model
    Model --> Mailbox[Latest frame plan]
    Mailbox --> Display[Linux recording sink OR C3 I2S + DMA frame buffer]
    Display --> Stats[Telemetry snapshot]
    Stats --> Metrics[Metrics HTTP]
    Model --> Preview[Host SVG preview]
```

One output adapter owns display pins and its active frame plan. Use a latest-value mailbox so old frames never queue behind new ones. Publish complete settings at a frame boundary. Only the storage owner writes flash. Use monotonic time for deadlines, blending, reconnect backoff and uptime; use wall time for the calendar and source timestamps.

Give metrics reserved socket/buffer capacity and bounded handling independent of configuration saves. Separate async tasks alone do not guarantee isolation if they share exhausted resources. Sample expensive telemetry in the background; handlers only serialize snapshots. Keep allocation, filesystem operations, logging and HTTP out of the display timing path.

## Linux development and the production UI

The Linux executable is the primary development environment. It starts the real shared application and serves the same UI on loopback, using native network access and a configurable settings file. It needs no Zephyr checkout, root, TAP device, radio blobs or MCU emulator. It can fetch real Keila weather or use deterministic fixtures, inject time changes and failures, and record the exact frame plans production consumes. The browser visualizes application snapshots rather than implementing its own clock or rotation policy.

Provide these commands in the implemented workspace:

```sh
cargo run -p clock-host
cargo test -p display-core -p clock-app
cargo build -p clock-c3 --release --target riscv32imc-unknown-none-elf
```

Keep the host target as the workspace default; cross-target settings must not break ordinary host tests. Production embeds the same web assets and routes with no CDN or separate frontend service. Host-only injection controls live under `/api/simulation` and are excluded from the production runner.

Use one initial `GET /api/state` for configuration, readings, rotation/frame state and versions. Fetch `/api/timezones` once for the searchable IANA list. `PUT /api/config` autosaves valid user edits with a 200 ms debounce and serializes pending saves. One `GET /api/events` SSE connection publishes changed settings/save status, readings, frame/transition snapshots and periodic liveness comments. Send a full snapshot on connect/reconnect and use event IDs to identify versions; no unbounded history is needed. The browser interpolates visual transitions from application-provided endpoints/times. Bound preview updates initially to 5 Hz while visible and pause live preview when hidden. Do not stream 50 Hz electrical refreshes or poll status every frame. Retain `GET /metrics` and optional one-shot state/config reads for diagnostics. Prefer SSE because browser-to-device writes are infrequent; WebSockets are unnecessary for the initial design.

Limit simultaneous streams, reserve connection/buffer capacity for metrics and configuration, and coalesce updates for slow clients instead of queueing them. Idle browsers should generate only SSE heartbeats after their initial load. Native integration tests exercise the same HTTP/SSE handlers as production, including disconnects and slow readers. Linux timing tests do not establish MCU timing guarantees.

## Weather near Keila

Default to configurable coordinates near Keila, **59.303 N, 24.413 E**. The implemented browser UI includes an on-demand OpenStreetMap picker and explicit place search through Open-Meteo/GeoNames. The selected location also resolves an IANA timezone when location following is enabled. It saves the selected coordinates through the existing configuration API; no map data is processed on the MCU. Select Open-Meteo's temperature-only current endpoint as the smallest usable response measured in this comparison:

```text
https://api.open-meteo.com/v1/forecast?latitude=59.303&longitude=24.413&current=temperature_2m&timeformat=unixtime
```

| Candidate fetched on 2026-11-29 | Uncompressed response body | Suitability |
| --- | ---: | --- |
| Open-Meteo, Keila coordinates, current temperature only | **316 bytes** | Selected; structured JSON for one location |
| Ilmateenistus station ticker, documented example `jaam=1&stiil=1` | 1,263 bytes | Haapsalu example, not Keila; HTML and injected script, not selected |
| Ilmateenistus `xml/observations.php` | 121,632 bytes | Contains Keila station `41107`; source for a future measured-observation adapter |
| `https://ilm.ee/` landing page | 235,304 bytes | Full HTML page; no small documented API established in this comparison |

Sizes were measured with HTTP GET, redirect following and `Accept-Encoding: identity`; they exclude headers, TLS and connection overhead, and vary over time. This establishes the smallest tested suitable response, not a minimum across every weather service. Station filtering for Ilmateenistus was not established, so do not assume query parameters shrink its all-station XML. Open-Meteo's value is model-derived current temperature, not a direct reading from the Keila station. See [current-weather API documentation](https://open-meteo.com/en/docs), [Ilmateenistus feeds](https://www.ilmateenistus.ee/teenused/ilmainfo/?lang=en) and [documented ticker](https://www.ilmateenistus.ee/teenused/ilmainfo/ilmatikker/).

Use the same fetch/parse/cache state machine on Linux and C3 with transport adapters. Fetch in the background at most every 15 minutes with jitter and capped retry backoff; never fetch on each display rotation or browser connection. Parse only temperature, unit and sample time into a fixed-point Celsius reading. Bound response headers and body (initial body cap 2 KiB), enforce timeouts, validate HTTPS certificates and wait for usable system time for certificate validation. Bootstrap clock sync before weather. Invalid/null values, future/old sample timestamps, HTTP errors and oversized bodies preserve the last valid reading without making it fresh again. Expire weather after a configurable 60 minutes using both source age and monotonic cache age, then skip that rotation. UI reports source, sample age, errors and attribution. Link to [Open-Meteo](https://open-meteo.com/) and retain required [data attribution](https://open-meteo.com/en/licence).

Add live-fetch and fixture modes locally. Cover positive/negative/zero temperatures, missing fields, unknown fields, reordered/chunked JSON, bad units, stale data, disconnects and retries. Production polls weather with bounded buffers and yields to display/network work. Keep the provider interface replaceable, but ship one provider initially; a proxy is not required for this payload.

## C3 display output: I2S and DMA

The existing wiring is unchanged: data GPIO 2 (SER), shift clock GPIO 20 (SRCLK) and latch GPIO 9 (RCLK) drive the 74HC595 chain. I2S0 runs in TDM mode with three 16-bit channels, so one I2S frame is exactly one 48-bit word: BCLK drives SRCLK, DOUT drives SER and a one-bit WS pulse drives RCLK. Every word therefore latches by itself at its boundary, and no latch edge can capture half a word. The I2S clock comes from the fixed 160 MHz PLL, independent of the CPU clock: BCLK is 8/3 MHz and a word lasts 18 µs.

A display frame is 256 words (4.6 ms, about 217 Hz). Brightness and crossfade are runs of complete words: old digits, new digits, then blank. Brightness is squared to approximate perceived lightness. The crossfade splits the lit time linearly, so a tube's total light stays constant; a perceptual (squared) split was tried and visibly dimmed changing tubes mid-fade. At boot, a slow probe samples the pins from the CPU, emulating the 74HC595, to confirm where WS latches within the I2S frame; the encoder (`display-core::i2s_frame`) compensates for that offset.

Two frame buffers each have a ring of DMA descriptors that loops on itself, so a still frame needs no CPU at all. To show a new frame, the display task encodes it into the idle buffer and relinks the live ring's last descriptor to the other ring, a single word write that the DMA follows at the frame boundary. The old buffer is reused only after the GDMA current-descriptor registers show that the DMA has left it. A switch not confirmed within three frames is counted and logged; none has been observed.

The application publishes a scene (previous and current digits, brightness and crossfade start/duration) whenever its tick changes it. The application ticks only when the frame can change by itself (half-second blinks, whole-second rotations) or when an HTTP write, save, weather result or time sync changes its state; the storage and weather workers likewise wait for signals instead of polling. The display task plans every frame from the scene while a crossfade runs, and otherwise sleeps until the application signals a change. Flash writes do not blank the tubes: they stall the CPU, but the DMA keeps replaying the current frame from internal RAM, so at most a crossfade pauses. Telemetry reports frame rebuilds and the longest encode; scheduling lateness no longer affects the output, so the earlier lateness and missed-phase metrics were removed.

Bit-banged GPIO with timer deadlines and quad SPI were tried first. Bit-banging made every phase depend on task scheduling, and SPI restarts left 100–500 µs gaps between transfers, which stretched the final phase.

## Power

The CPU runs at 80 MHz; encoding a frame takes about 0.4 ms of the 4.6 ms frame. Idle Embassy executors wait for interrupts. The station uses Wi-Fi modem sleep (`PowerSaveMode::Minimum`): the radio wakes for each DTIM beacon, so the first request after a quiet period can take a few hundred milliseconds. Light and deep sleep would stop the I2S clock and blank the tubes, so they are not used. The tubes' high-voltage supply dominates the clock's power draw in any case.

## Implementation sequence and exit gates

1. **Capture the reference.** Confirm the board pinout and serial recovery commands. Capture display waveforms and scrape behavior under load. Preserve the existing simulator's behavior tests, documenting deliberate differences from the Arduino sketch, including daytime dimming and equal start/end hours. Record flash, IRAM, static RAM and runtime heap baselines.

2. **Build the shared application and Linux executable first.** Port `clock_model.c` and its boundary cases into `display-core`, generalize rotations/readings and implement shared application services in `clock-app`. Share preview assets while preserving the existing simulator. Implement the common UI, bounded HTTP/SSE, configuration transactions, weather fixtures/live fetch and recording sink locally. Reuse rollover, time format, dimming, stale-time and persistence scenarios; add generic numeric formats and weather expiry. Gate: normal Linux development covers the application end to end without ESP hardware, and preview/output recordings follow the same frame plans.

3. **Prove the C3 bit-banged adapter.** Bring up logging, timers and static output with Wi-Fi initially off. Implement the output contract above and compare emitted 48-bit values against host recordings. Gate: logic-analyzer evidence for correct digit/colon/sign encoding, complete-word latch edges and phase durations across supported effects, first alone and then under radio traffic. (Superseded by I2S output; the boot probe checks the latch position on the hardware.)

   Establish minimum phase durations from measured shift cost plus interrupt latency. No independent latch edge may occur while shifting. Validate missed-deadline recovery and ensure all normal plans fit the frame budget with a guard interval. Do not assume an exposed output-enable pin or require a board change.

4. **Wire the shared services to C3 transports.** Start the radio scheduler/allocator, connect using development credentials, then add DHCP, DNS, SNTP and verified HTTPS weather transport. Connect the existing shared HTTP/SSE and weather services to embedded sockets. Gate: the same UI and weather rotation work without a Linux proxy, and display timing survives TLS handshakes, association, reconnect, DNS failure and time corrections. Measure blob, TLS buffer and heap costs from the actual Rust image.

5. **Add persistence and provisioning.** Implement a versioned, checksummed configuration record in two independently erasable slots with sequence numbers. Write and verify the inactive slot before selecting it on boot; preserve the previous valid record through interrupted writes. Serialize storage access and publish settings only after successful persistence. Report pending, committed and failed save states through the API. Add AP onboarding, credential replacement and validated settings forms populated from the active configuration. Plan flash writes around their measured effect on code execution and display timing.

   Use a clean 4 MiB OTA flash layout: `otadata` at `0xe000`, 1,984 KiB application slots at `0x10000`/`0x200000`, and 8 KiB `nixier` settings at `0x3f0000`. No LittleFS/NVS import, old partition preservation or legacy rollback requirements. Gate: interrupted saves recover to a complete Rust configuration.

6. **Qualify shared HTTP/SSE and telemetry on C3.** Enforce request, connection and stream budgets, and reserve metrics capacity. Expose uptime, sync/weather state, reconnects, frame rebuilds and encode time, free/minimum heap and storage failures. Escape Prometheus labels and avoid changing display-state labels. Gate: slow streams, configuration traffic and repeated saves remain bounded without starving metrics or display output.

7. **Qualify the replacement.** Run a 24-hour concurrent scrape/configuration soak with Wi-Fi interruptions, NTP loss/corrections, reboot and interrupted configuration writes. Check all display modes and minimum/maximum brightness with a logic analyzer. Proposed initial service target: no failed scrapes and p99 scrape latency below 100 ms on a controlled LAN; record conditions and adjust explicitly if needed. Require every replacement shift to complete before its latch edge with a measured margin, and zero unsafe latch events. Track unconfirmed buffer switches and stable heap usage. Gate: documented results, pinned release artifacts and tested serial recovery before changing the default firmware.

The native executable is the first usable deliverable. Display scheduling, radio contention and flash timing are the hardware-specific acceptance work. OTA now uses the inactive slot and Espressif boot metadata support, with bounded authenticated uploads and read-back image validation. The Device page supplies remote diagnostics and shared serial/SSE logs. Retain serial recovery; automatic runtime-health rollback is not configured.

## How large are the Wi-Fi blobs?

Measured on 2026-11-29 from the saved **Arduino ESP32-C3 build using core 3.3.10**, not from a Rust build. There is no single Wi-Fi `.bin`: these static archives contribute code and data to the application image. The core closed radio group is approximately **257 KiB of linked image payload** and **19 KiB of static RAM** in this build.

| Archive | Archive file bytes | Approximate linked image payload |
| --- | ---: | ---: |
| `libnet80211.a` | 1,199,674 | 151.8 KiB |
| `libpp.a` | 545,694 | 63.0 KiB |
| `libphy.a` | 208,024 | 36.2 KiB |
| `libcoexist.a` | 87,302 | 5.8 KiB |
| Core group, combined | **2,040,694 (1.95 MiB)** | **256.6 KiB** |

Including the ancillary `libcore.a`, `libespnow.a`, `libsmartconfig.a`, `libmesh.a` and `libwapi.a` archives gives **3,361,210 bytes (3.21 MiB) on disk**, but only about **258.3 KiB linked payload** and **19.3 KiB static RAM**. Most of those extra archive contents are unused in this firmware. `libesp_wifi.a` is the separate ESP-IDF integration layer and is excluded from these blob totals, as are lwIP, WPA supplicant, Arduino, HTTP and the application.

The saved application `.bin` is **1,167,184 bytes (1.11 MiB)**. The core radio payload is roughly 22.5% of that image. Archive sizes include unused members, symbols and metadata and should not be used as flash requirements. Static RAM excludes dynamically allocated radio buffers, heap and thread stacks. IRAM code consumes both image payload and RAM, so those two columns are not additive.

Measurement inputs:

- Map: `firmware/esp32c3-arduino/build/esp32.esp32.esp32c3/esp32c3-arduino.ino.map`
- Map SHA-256: `44f583ec9043451cc0a6aaf10ef828cf8f6118533ff06c309af0f37a051bd489`
- Application SHA-256: `be04c2e5673bb7e3cbb636cfe0f576a323d04f348a82195f45055c3c17166c2e`
- Archives: `/home/lauri/.arduino15/packages/esp32/tools/esp32c3-libs/3.3.10/{lib,ld}/`

Method: read retained archive contributions only after the map's `Linker script and memory map` marker, excluding discarded sections and debug information. Combine address ranges in `.flash.text`, `.flash.rodata`, `.iram0.text` and `.dram0.data` for image payload; combine `.iram0.text`, `.dram0.data` and `.dram0.bss` for static RAM. These groups had no nonzero retained RTC contributions. Union overlapping address ranges to avoid double-counting merged data; shared-string attribution and linker padding mean per-archive values are approximate and need not sum to the combined value. Exclude image headers, alignment and shared support libraries. Measure again from the pinned Rust release map rather than treating this as a Rust size forecast.

The retained blob boundary is intentional. Upstream packages these drivers for bare-metal integration in [esp-wifi-sys](https://github.com/esp-rs/esp-wifi-sys). Replacing the radio implementation is outside this rewrite's scope.
