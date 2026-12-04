# ESP32 C3 firmware review and refactor proposal

The follow-up [Rust rewrite plan](rust-rewrite.md) is the implementation direction: develop the shared application and UI in a Linux executable, deploy on the existing single-core C3 with timer-driven bit-banged output, retain Wi-Fi blobs, and support generic rotations including Keila weather. It supersedes the peripheral/language alternatives below and includes the measured radio footprint.

Review date: 2026-11-06. Status: proposal based on source inspection, installed Arduino drivers, and upstream documentation. No hardware timing measurements or replacement firmware validation have been performed.

The objective is reliable Nixie display timing alongside Wi-Fi, configuration HTTP requests, and Prometheus scrapes. The ESP32-C3 has one CPU core, so moving tasks between cores is impossible on the existing board. The immediate problems are peripheral sequencing, blocking calls in critical sections, and task priorities. Changing language or OS does not automatically correct them.

## Findings in the current firmware

References below name functions in [esp32c3-arduino.ino](https://github.com/laurivosandi/nixiesp12/blob/2895f87/firmware/esp32c3-arduino/esp32c3-arduino.ino). Line numbers describe the reviewed source and may change.

### Blocking operations inside critical sections

`DisplayTask` wraps display operations in `portENTER_CRITICAL` (lines 799, 824, 831 and 839). `display_static` calls `rmtWrite(..., RMT_WAIT_FOR_EVER)` (line 291).

The installed Arduino ESP32 core 3.3.10 implementation in `cores/esp32/esp32-hal-rmt.c` takes a mutex and, for blocking writes, waits on an event group whose completion originates in an interrupt. These operations do not belong inside an interrupt-disabled critical section. They can stall or destabilize execution. This is a concrete correctness problem, although its contribution to observed scrape failures has not been measured.

### Display priority exceeds networking priorities

`setup` creates `DisplayTask` at priority 24 on core 0 (line 937). ESP-IDF normally runs Wi-Fi at priority 23; the saved `tmp/sdkconfig` sets lwIP TCP/IP priority to 18. The display task therefore preempts both when runnable. Its serial logging and rendering work also execute at priority 24.

The task sleeps between frames, so priority alone does not prove continuous starvation. Nevertheless, networking can be delayed unnecessarily. Espressif advises against application tasks starving its network tasks. See [ESP-IDF scheduling guidance](https://docs.espressif.com/projects/esp-idf/en/stable/esp32c3/api-guides/performance/speed.html).

The sketch also explicitly selects an 80 MHz CPU clock, while the saved SDK default is 160 MHz. Increasing CPU frequency could provide headroom, but would not fix the synchronization defects. Separate CPU frequency from the intended RMT tick frequency in the new configuration.

### RMT pulses can overlap the next refresh

The configured RMT clock is 80 MHz / 50 = 1.6 MHz. Display refresh is 50 Hz, giving a 20 ms frame interval. Near-maximum dimming durations are about 20.48 ms before accounting for the other pulse symbols, exceeding that interval. The maximum setting takes the static path, but settings immediately below it can overlap.

The installed Arduino driver returns `false` if the preceding transmission is still pending. The sketch ignores RMT write results and proceeds to shift other data. `REFRESH_CYCLE` is defined but does not constrain actual durations.

### Removing critical sections alone exposes a latch deadline

`display_dimmed` shifts the visible value, schedules two latch pulses, then shifts the blank value before the second pulse. `display_blended` uses the same pattern with the previous value. At the minimum duration of 500 RMT ticks, the replacement shift has roughly 312.5 microseconds to finish.

Network preemption during that interval could cause the second pulse to latch incomplete or incorrect data. Correcting the critical-section misuse must therefore include a replacement sequencing design. Asynchronous waveform storage must also remain valid until the driver has finished consuming it; the new driver should own persistent buffers rather than depend on incidental immediate copying of stack arrays.

### Metrics depend on the provisioning server

`handleMetrics` runs through WiFiManager's synchronous server, serviced by `wm.process` in `loop`. Provisioning operations, configuration saves, and other clients share this execution path. A separate task does not help if its handlers still perform lengthy work or share contended resources.

The metrics handler builds a growing Arduino `String`, queries network state, and queries filesystem usage on each scrape. Additional issues include:

- SSID label values are not escaped for Prometheus text format.
- The changing hexadecimal display-state label creates time-series churn.
- `bootTimestamp` records the first NTP synchronization timestamp, rather than boot time.
- `uxTaskGetStackHighWaterMark(NULL)` reports the calling HTTP task, not the display task.
- README metric names differ from implementation, and the documented uptime metric is absent.

### Shared state and configuration lack coherent ownership

Display settings, timestamps, and counters cross task boundaries without a consistent synchronization scheme. `volatile` does not provide task synchronization, and 64-bit state can tear on a 32-bit CPU.

Configuration is saved across multiple separately overwritten files. Partial writes can leave a mixed configuration. Loaded settings are not copied back into WiFiManager parameter objects, so submitting the portal can overwrite existing values with defaults. Changing the configured NTP server after initialization does not apply it immediately. Dimming interval logic assumes the interval crosses midnight and needs defined behavior for daytime intervals and equal start/end times.

### Builds are not reproducible

The Makefile installs unpinned Arduino core and WiFiManager versions. It expects a binary directly under `build/`, while existing exported artifacts are under `build/esp32.esp32.esp32c3/`. City generation uses `../cities.py`, despite another copy being present here, and fetches upstream data. Pin dependencies, use one generator, and make data refresh an explicit operation.

## Proposed architecture

| Component | Responsibility | Execution model |
| --- | --- | --- |
| Clock model | Digits, colons, time/date alternation, dimming schedule, transitions, stale-time indication | Pure functions over an explicit time/configuration snapshot |
| Display engine | Own SPI/RMT/GPIO and execute frame plans | One owner task, waiting on events or peripheral completion |
| Network manager | Connection, reconnect backoff, provisioning lifecycle | Event-driven state machine |
| Configuration HTTP | Static UI and bounded configuration API | Dedicated service; queue persistence work |
| Metrics HTTP | Serve cached telemetry | Separate server/task if isolation from configuration clients is required |
| Configuration store | Validate and persist versioned settings | One owner; publish complete configuration snapshots |
| Telemetry collector | Heap, task, network and display health | Low-frequency background work |

Use a latest-value mailbox for display requests so obsolete frames cannot accumulate. Apply complete configuration updates at frame boundaries. Keep filesystem access, network calls, logging and allocation outside the display timing path. Completion callbacks should signal work, not render frames.

Use monotonic time for durations, deadlines and uptime; wall time for calendar display and synchronization timestamps. Publish coherent telemetry snapshots with a short synchronization operation. Format metrics into bounded buffers, escape labels, use stable series and counter names, and include display deadline misses and peripheral errors.

Persist a versioned configuration blob with a defined power-loss recovery strategy. Provide a one-time import of the existing LittleFS settings and populate the UI from the active configuration.

## Display driver proof of concept

Replace 48-bit GPIO bit-banging with hardware SPI after checking bit order, electrical timing and the shift-register clock limit against the circuit.

SPI plus RMT does not automatically make the sequence `shift -> latch -> shift replacement -> latch` autonomous. Before choosing a complete firmware stack, use a logic analyzer to establish:

1. Minimum supported on/off intervals and frame timing.
2. Whether replacement data is ready before every latch edge under Wi-Fi load.
3. Completion and buffer-lifetime guarantees.
4. Explicit behavior on a missed deadline or failed peripheral transaction.
5. Whether the circuit exposes an output-enable or blanking signal suitable for hardware PWM.

If blanking is available, PWM may simplify dimming. Otherwise, evaluate synchronized peripheral sequencing or a hardware change. Do not assume a peripheral's DMA or synchronization feature is available on C3 merely because another ESP32 variant supports it.

## Scheduling and core affinity

On C3, all work shares core 0. Initial application priorities such as display 10, HTTP 5 and background configuration 3 are candidates for measurement, not validated settings. Peripheral timing should carry the precise deadlines rather than keeping a priority-24 task runnable.

If physical core separation is required, consider an ESP32-S3 board and verify its electrical and mechanical compatibility. A candidate allocation is networking and HTTP on core 0, display ownership on core 1. Initialize peripherals from the intended task/core where that determines interrupt allocation. Shared flash and locks still prevent absolute isolation. See [ESP-IDF multicore behavior](https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-reference/system/freertos_idf.html).

## Language and operating system options

| Option | What changes | Main tradeoff |
| --- | --- | --- |
| Native ESP-IDF in C++ | Remove Arduino/WiFiManager coupling while retaining FreeRTOS | Lowest migration risk; full task and driver configuration |
| Rust with ESP-IDF | Rust application and driver wrappers over ESP-IDF/FreeRTOS | Better ownership boundaries; community-maintained Rust wrappers |
| Rust esp-hal with esp-rtos and Embassy | Replace the ESP-IDF/FreeRTOS runtime with a Rust-based stack | More integration work for provisioning, persistence and HTTP |
| Zephyr | Independent RTOS, networking and driver framework | Integrated alternative; verify required C3 peripheral capabilities |
| Apache NuttX | Independent RTOS with POSIX-style interfaces | C3 SPI/RMT/Wi-Fi support; current support table lists DMA unsupported |
| Ariel OS | Rust embedded OS with async execution and threading | C3 Wi-Fi/SPI support; portable persistent storage absent on listed Espressif boards |

Rust is not required for affinity control. ESP-IDF exposes thread and HTTP task priority/core configuration. If using Rust, isolate pure clock policy in a host-testable library and keep unsafe peripheral operations behind a small hardware interface.

The conservative migration is Rust or C++ on ESP-IDF. If replacing the runtime is itself an objective, evaluate `esp-hal` + `esp-rtos` + Embassy. These are alternative directions, not decisions already made.

`esp-radio` requires a preemptive scheduler; Embassy async application tasks alone do not satisfy that requirement. A blocking or long-running operation also delays other tasks on the same async executor.

Upstream references:

- [Rust ESP-IDF thread configuration](https://esp-rs.github.io/esp-idf-svc/src/esp_idf_hal/task.rs.html)
- [ESP-IDF HTTP task configuration](https://docs.espressif.com/projects/esp-idf/en/v5.2/esp32s3/api-reference/protocols/esp_http_server.html)
- [Rust ESP-IDF ecosystem maintenance](https://esp-rs.github.io/std-training/)
- [C3 esp-radio scheduler and allocator requirements](https://docs.espressif.com/projects/rust/esp-radio/0.18.0/esp32c3/esp_radio/index.html)
- [Zephyr support status from Espressif](https://developer.espressif.com/software/zephyr-support-status/)
- [NuttX C3 peripheral support](https://github.com/apache/nuttx/blob/master/Documentation/platforms/risc-v/esp32c3/index.rst)
- [Ariel OS hardware and functionality matrix](https://ariel-os.github.io/ariel-os/dev/docs/book/hardware-functionality-support.html)

## Open source limitations

An open-source OS does not imply an entirely open-source wireless stack. None of the evaluated supported C3 Wi-Fi paths provides an established end-to-end replacement buildable entirely from source, including radio initialization and drivers.

- **Zephyr:** its Espressif HAL explicitly requires RF binary blobs. See [binary requirements](https://docs.zephyrproject.org/latest/boards/espressif/common/system-requirements.html).
- **Rust esp-hal/esp-rtos/Embassy and Ariel through esp-radio:** application, runtime and peripheral code can be open source, but `esp-radio` uses precompiled Wi-Fi/BLE driver blobs. See [esp-radio documentation](https://docs.espressif.com/projects/rust/esp-radio/0.18.0/esp32c3/esp_radio/index.html).
- **NuttX:** replacing the kernel retains Espressif radio binary dependencies. See the [NuttX maintainers' HAL discussion](https://www.mail-archive.com/dev%40nuttx.apache.org/msg15291.html).

[ESP32C3-Open-MAC](https://github.com/ESP32C3-Open-MAC/esp32c3-open-mac) is reverse-engineering work specifically for C3. At review time, its checklist still leaves hardware initialization without proprietary blobs, integration with an open MAC implementation, and WPA2 connectivity unfinished. It is not a ready replacement for the clock's normal Wi-Fi connection.

[Ferris-on-Air](https://github.com/esp32-open-mac/FoA) and [esp-wifi-hal](https://github.com/esp32-open-mac/esp-wifi-hal) are related experimental projects. Their existence does not establish complete C3 support or a blob-free production stack.

For this clock, replacing the runtime can give control over scheduling, display drivers, TCP/IP and HTTP while retaining a closed radio component. A requirement for completely source-buildable wireless firmware remains an unresolved platform constraint.

## Migration and acceptance criteria

1. Instrument the existing firmware: display execution time, missed frames, RMT failures, HTTP latency and errors, heap trend and task stack margins.
2. Correct the critical-section misuse and prove replacement display sequencing together on C3.
3. Extract and test clock policy: midnight/noon, calendar rollover, dimming intervals, stale time, wall-clock corrections and transitions.
4. Add coherent configuration snapshots, persistence recovery and existing-setting migration.
5. Separate network lifecycle, configuration HTTP and metrics serving. Bound requests and timeouts, and avoid expensive operations in handlers.
6. Implement the selected runtime/language with pinned dependencies and reproducible builds.
7. Add S3 support only if core separation remains a requirement.

Run a 24-hour scrape soak with concurrent configuration traffic, slow clients, Wi-Fi disconnect/reconnect, NTP loss and time corrections. Exercise configuration writes during static, dimming and blending modes. Use a logic analyzer to verify latch timing under load. Agree numeric scrape-latency and display-jitter budgets before declaring the replacement acceptable; a successful build or a responsive idle web page is insufficient evidence.
