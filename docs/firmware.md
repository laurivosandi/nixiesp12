# Rust Nixie firmware: technical reference

How the firmware in `firmware/esp32c3-rust` works. Usage is in its
[README](../firmware/esp32c3-rust/README.md); why it is built this way, the Wi-Fi investigation
and outstanding acceptance work are in the [design history](design-history.md).

## Workspace

| Component      | Responsibility                                                                                                         |
| -------------- | ---------------------------------------------------------------------------------------------------------------------- |
| `display-core` | `no_std` calendar, IANA/POSIX timezones, numeric readings, rotations, encoding and electrical phase plans              |
| `clock-app`    | `no_std` settings transactions, bounded HTTP/SSE, metrics, storage, captive DNS, weather decoding and TLS verification |
| `clock-host`   | Linux sockets, file storage, HTTPS, trace recording and simulated Wi-Fi/OTA adapters                                   |
| `clock-c3`     | I2S/DMA display output, radio, Embassy networking, SNTP, provisioning, temperature, flash and OTA                      |
| `web`          | Self-hosted HTML/CSS/JavaScript embedded in both executables                                                           |
| `tools`        | Build, esptool packaging, USB flashing, OTA upload and data generators                                                 |

Wi-Fi/PHY blobs remain dependencies of `esp-radio`; BLE and ESP-NOW are disabled. The embedded stack is pinned to `esp-hal 1.1.2`, `esp-rtos 0.3.0`, `esp-radio 0.18.0` and `embassy-net 0.9.1`. The pinned toolchain is `nightly-2026-08-01`.

## Display output

| Signal      | Pin    |
| ----------- | ------ |
| Serial data | GPIO2  |
| Shift clock | GPIO20 |
| Latch       | GPIO9  |

The 74HC595 chain is driven by I2S0 and DMA with no CPU in the timing path: BCLK drives SRCLK (GPIO 20), DOUT drives SER (GPIO 2) and a one-bit WS pulse drives RCLK (GPIO 9). Three 16-bit TDM channels make each I2S frame one 48-bit word, so every word latches by itself, nominally every 36 µs (4/3 MHz bit clock; about 102 frames a second measured). A PWM frame is 256 words (nominally 9.2 ms, about 109 Hz) in a 1,536-byte buffer that DMA replays forever. The bit clock is deliberately half the earlier 8/3 MHz: at that rate the I2S disturbed Wi-Fi transmission from inside the chip (see the [design history](design-history.md#wi-fi-the-display-i2s-disturbs-transmission)). The display lines are driven at the weakest pad strength, 5 mA.

During a crossfade the display task plans every frame, so the fade advances each frame; otherwise it sleeps until the application publishes a change. When the plan changes, the CPU encodes the other buffer and relinks the descriptor rings; the DMA switches at the next frame boundary, and the CPU reads the DMA's descriptor registers to know when the old buffer is free again. At boot, a probe replays known words at a 128 kHz bit clock and samples the pins to find where WS falls within the frame, and the encoder lays out the bitstream so every latch takes exactly the intended word. Settings saves and OTA writes take turns on the flash without blanking the tubes: DMA keeps replaying the current frame from RAM while the CPU is stalled. Interrupt masking and flash operations can only delay the next frame change, such as a crossfade step, never cut a word short. The application reserves 100 KiB of heap; a linker assertion preserves at least 24 KiB main stack.

Numeric readings use signed fixed-point hundredths, a unit, sample time and expiry. The right bottom neon marks decimals; the left top neon marks negative values. Source/sign changes are atomic. Rotation follows the wall clock, not uptime: rotations are whole seconds, so each switch lands on a second change and all clocks rotate in step. Brightness is perceptual: the tubes are lit for the square of the setting (50% lights a quarter of each frame), and any non-zero setting lights at least one word. A crossfade splits the lit time linearly between old and new digits, so every tube keeps its total brightness through the fade. Crossfade works at any brightness, in whole words.

**Tubes.** The last two sockets can hold an IN-15A and an IN-15B instead of seconds. Through the IN-12 footprint (anode, then digits 0, 9, 8 … 1 on pins 2–11) the driver digits light µ n % Π k M m + − P on the IN-15A and W A Ω · S V H Hz · F on the IN-15B; digits 3 and 8 reach the IN-15B's internal connections (pins 9 and 4) and are never rendered. Time shows P or A in 12-hour time, numbers use four digits with their unit on the IN-15s or the sign on the IN-15A, the date drops the year, and 14 March shows Π.

**Anti-poisoning** runs as a DMA program rather than application frames: each of the frame's 256 words lights one step, all tubes on one digit (about 25 words each) or, with one tube at a time, one (tube, digit) pair (about 4 words each), over all ten cathodes of every tube including the IN-15B's internal connections, so every cathode is lit about 109 times a second at full duty with no CPU involvement. It runs for the first 10 seconds of every hour when enabled, from **Run sweep now**, or holds one digit (on every cathode, internal connections included); both run until **Stop** or a restart.

`NIXIE_DISPLAY=off` at build time never starts the display output, for Wi-Fi triage.

## Settings storage

A settings update returns 202 while queued. `version`, `save_pending` and `save_failed` in state/SSE report durable verification and publication at a render boundary. A failed save keeps the previous configuration; another update while one is pending returns 409. Two checksummed 4 KiB settings slots in the `nixier` partition recover interrupted saves. There are no Arduino/NVS/LittleFS imports.

Radio settings (transmit power cap, power save, the metrics switch) are tried before they are kept: the clock sends a probe over the live stream every two seconds, the page answers each, and three answers within 15 seconds keep the change; otherwise it reverts.

Saved Wi-Fi credentials carry a verified flag. Saving new credentials clears it; the first SNTP sync over the station sets it. Until then the setup network starts at every boot alongside the join attempts and stays up. Settings saved before the flag existed count as verified.

## Time and weather

The complete timezone list and DST rules are embedded from `chrono-tz 0.10.4`. Automatic DST follows the selected zone offline; **On** selects summer time and **Off** standard time, including half-hour and negative-DST zones. Timezone rule changes require a firmware database update. Explicit POSIX rules also work through the API. Linux follows the computer clock; the C3 uses SNTP, resyncing every 1, 4, 12 or 24 hours, 3 days, a week, or never after the first sync of a boot (**Time sync every**; hourly by default, retrying every 30 s after a failure). A sync counts for twice the interval, at least 8 hours, then the time counts as not synced (and blinks if set to); with no resyncs it never expires. Until time syncs, the clock counts from the firmware's build time, so an unsynced clock never shows a date before its firmware.

Weather is Open-Meteo's model-derived current temperature and relative humidity, a response of about 370 bytes. Humidity is kept as a second reading when its unit is `%` and its value 0–100; a response without it still updates the temperature. Fetches run about every 15 minutes with jitter and bounded backoff. Invalid responses keep the last good sample without refreshing its age; the default expiry is 60 minutes.

```text
https://api.open-meteo.com/v1/forecast?latitude=59.3030&longitude=24.4130&current=temperature_2m,relative_humidity_2m&timeformat=unixtime
```

C3 weather starts after time synchronization and verifies the certificate chain, hostname, validity and TLS handshake signature using WebPKI/RustCrypto with ISRG Root X2. Unsupported chains fail closed. Linux normally uses rustls; `make tls-probe` exercises the embedded verifier on Linux, including rejection checks. The custom verifier plugs into the published `embedded-tls` crate; nothing is vendored.

The location map and place search run in the browser from data built into the firmware (`data/countries.txt`, `data/cities.txt`), loaded only when the location settings open. Timezone detection uses the nearest listed place within 150 km and asks Open-Meteo only when none is near. Map initialization and timezone-list failures do not block Wi-Fi or the clock.

## Wi-Fi and the setup network

Setup mode uses AP+station so scanning works while serving the page. The setup network starts at boot with no stored network, or with unverified credentials; otherwise only if the stored network is not joined within 3 minutes of boot. While it is up, the stored network is retried (quickly for new credentials, then every minute) and the setup network keeps its channel; it starts on the stored network's channel, or the loudest one heard. Once joined with verified credentials, it closes after 5 minutes, so a phone can follow the handoff. Once joined after boot, the clock stays a client and keeps reconnecting without falling back to the setup network.

The station sends DHCP hostname `nixie-` plus the last six hex digits of its MAC address, or the label of its name once named. Scans are passive (120 ms per channel), capped at 24 results, deduplicated, sorted by signal and cached for 15 seconds. Credentials are stored on-device and never returned by the API or logged. Optional `NIXIE_WIFI_SSID` / `NIXIE_WIFI_PASSWORD` build variables bootstrap unstored credentials.

DHCP advertises the AP as gateway and DNS. AP-only wildcard DNS returns `192.168.4.1` for A queries and NODATA for AAAA. Unknown HTTP GET/HEAD paths redirect to setup, covering Android, Apple and Windows probes. On the setup network `/` serves `setup.html`, the Wi-Fi part only: with `style.css`, `wifi.js` and `setup.js` it takes four requests, one per setup-network connection handler (it declares an empty icon, so browsers skip `/favicon.ico`). A native HTML POST form works without JavaScript; cross-origin forms and invalid/duplicate fields are rejected. Station HTTP and HTTPS are not intercepted.

The transmit power is capped (default 8.5 dBm for new settings, full power for settings from before the cap existed): many small boards distort at full power, so broadcasts get through but unicast does not. Modem sleep is off unless **Power save** is on; then the radio stays awake while HTTP requests arrive and sleeps 15 s after the last one.

## HTTP

Headers are limited to 2 KiB, bodies to 3 KiB and dynamic responses/events to 6 KiB. Static assets are gzip-compressed at build time and served from flash; data files carry their content hash so browsers cache them. Idle preconnections and abandoned requests close silently. Non-SSE responses send `Connection: close`. Linux allows 16 connections and two SSE streams.

The C3 never refuses a connection while its queue has room: 8 station and 4 AP sockets listen at once (each costs about 7 KB of RAM), and an accepted connection waits until one of 4 statically allocated work buffers is free, so requests are handled in turn and no request state is on the heap. A connection takes a buffer only once its request starts arriving. Live streams keep their buffer while open (two station streams and one AP stream at most); a client's newer stream ends its older ones. The UI uses one coalesced 5 Hz state stream and closes it while hidden.

| Method | Route                                                                    | Behavior                                                                     |
| ------ | ------------------------------------------------------------------------ | ---------------------------------------------------------------------------- |
| GET    | `/`, `/device`                                                           | Clock UI and device maintenance (`/` is the setup page on the setup network) |
| GET    | `/api/state`, `/api/config`                                              | Active state or configuration                                                |
| GET    | `/api/timezones`                                                         | Embedded IANA names                                                          |
| PUT    | `/api/config`, `/api/wifi`                                               | Queue validated settings                                                     |
| POST   | `/setup/wifi`                                                            | Native HTML Wi-Fi form fallback                                              |
| GET    | `/api/wifi/scan`                                                         | Radio scan; marked simulated results on Linux                                |
| PUT    | `/api/wifi/power`, `/api/wifi/power/probe`                               | Try radio settings; answer a trial probe                                     |
| PUT    | `/api/time`                                                              | Lend the browser's time while the clock is unsynced                         |
| GET    | `/api/events`                                                            | SSE state snapshots                                                          |
| GET    | `/api/debug`, `/api/debug/events`                                        | Diagnostics snapshot or SSE                                                  |
| GET    | `/metrics`                                                               | Prometheus text (404 when turned off)                                        |
| GET    | `/api/ota/status`                                                        | Upload state                                                                 |
| PUT    | `/api/ota/start`, `/api/ota/chunk`, `/api/ota/finish`, `/api/ota/cancel` | Token-protected firmware upload                                              |
| PUT    | `/api/reboot`                                                            | Token-protected restart                                                      |
| PUT    | `/api/wifi/forget`                                                       | Token-protected: clear Wi-Fi credentials, then restart into setup (C3 only)  |
| PUT    | `/api/display/test`                                                      | Start/stop the anti-poisoning sweep, or hold one digit                       |
| PUT    | `/api/simulation`, `/api/reading`                                        | Linux-only time/staleness control and numeric input                          |

## Diagnostics and metrics

**Device → Diagnostics** shows build, firmware slot, heap, networking, weather and approximate internal chip temperature. It shares identical application log lines with serial/stderr through a 16-line RAM ring, capped at 112 bytes per line. Boot ROM output and panic backtraces remain serial-only. Logs reset on reboot. Supply voltage is not measured.

Metrics are Prometheus text format 0.0.4. They include build/platform and firmware-slot `_info` labels; connectivity, clock, heap, settings and weather status; and `nixie_chip_temperature_celsius`. IP is omitted. `nixie_boot_time_seconds` is latched at the first valid NTP sync; calculate uptime as `time() - nixie_boot_time_seconds`. `nixie_info` carries the clock's name and DHCP hostname. Wi-Fi metrics add `nixie_wifi_join_info{status=...}`, join attempts, the current RSSI and channel; weather adds `nixie_weather_relative_humidity_percent`. `nixie_build_info` carries the build ID, plus `tag` for release-tag builds in GitHub Actions; local builds also report `nixie_build_timestamp_seconds`.

`nixie_display_frames_total` counts frames actually sent to the shift registers, from the GDMA end-of-frame interrupt; a stalled display shows as a zero rate. `nixie_display_frame_rebuilds_total` counts encoded frame buffers (one per frame during crossfades and brightness changes, none while the display is steady) and `nixie_display_max_rebuild_seconds` is the longest encode. `nixie_display_brightness_percent` is the current brightness including any day/night ramp, and `nixie_display_night` is 1 past the middle of the ramp into night.

`nixie_task_wakeups_total{task=...}` counts how often each task woke. `application` counts application ticks: on the device only when the frame can change by itself (half-second blinks, whole-second rotations), about three a second, or right after an HTTP write, save, weather result or time sync; the Linux runner ticks every 20 ms. `display`, `storage`, `weather`, `wifi`, `sntp` and `temperature` count loop wakeups, `http` accepted requests, `events` live-stream updates, and `dhcp` and `dns` setup-network packets.

`nixie_wifi_rssi_samples_dbm` is a histogram of once-a-second signal samples, from −90 to −30 dBm in 5 dB steps. Its buckets are negative, so per OpenMetrics 1.0 it has no `_sum` or `_count`; the `+Inf` bucket is the count. Time metrics use seconds; weather error labels are escaped.

## Flash layout and packaging

| Partition                             | Offset     | Size      |
| ------------------------------------- | ---------- | --------- |
| `otadata`                             | `0xe000`   | 8 KiB     |
| `ota_0`                               | `0x10000`  | 1,984 KiB |
| `ota_1`                               | `0x200000` | 1,984 KiB |
| `nixier` (`data/undefined`, type 1/6) | `0x3f0000` | 8 KiB     |

Packaging downloads the stock ESP-IDF bootloader from the espflash v4.7.0 release pinned in `tools/bootloader.json` (Apache-2.0), verifies its SHA-256 and caches it as `target/esp32c3-bootloader.bin`; to package offline, place the same file there. It targets C3 revision 0.3+ and is rewritten for DIO/40 MHz flash and 4 MiB. No espflash executable or Arduino installation is needed.

Packaging produces the ELF, application `clock-c3.bin`, merged `firmware.bin`, bootloader, partition table, erased OTA metadata, linker map and hashed manifest under `target/riscv32imc-unknown-none-elf/release/`. USB flashes `firmware.bin` at address 0, resets selection to slot 0 and blanks the settings (also the old Arduino NVS range) unless `--keep-settings` is given. OTA writes `clock-c3.bin` to the inactive slot. The partition parser/library regression test validates the exact packaged table and switches 0→1→0.

## OTA

Uploads use sequential 2 KiB chunks and a 60-second inactivity timeout. `tools/ota.py` resumes an interrupted upload from where the clock got to; the final SHA-256 check rejects a mismatched resume. On completion, flash is read back and checked for the SHA-256 digest, C3/project descriptor, segment bounds and XOR checksum before Espressif's OTA library selects the slot and reboots. Bootloader, partition table and settings are not updated over OTA.

The HTTP service is intended for a trusted LAN: OTA/reboot require a bearer token, but HTTP does not encrypt it. Signed-image enforcement and Secure Boot are not configured. The stock bootloader validates images; automatic rollback from a valid image with a runtime bug is not guaranteed. See [Espressif's Rust OTA support](https://docs.espressif.com/projects/rust/book/application-development/ota.html).

## Crashes, resets and the watchdog

A panic writes its message, a backtrace of program counters and the last four log lines to RTC fast memory (CRC-checked), then resets instead of halting. The next boot logs it, so it reaches **Diagnostics**, and clears it. RTC memory also keeps a history of the last 8 boots (reset reason, whether it panicked, uptime and last synced wall time, checkpointed every 10 s), counts of boots by reset reason and panics. All of it survives software, watchdog and brownout resets but not power loss. Diagnostics shows the history; metrics export `nixie_resets_total{reason=...}` and `nixie_panics_total`.

A heartbeat task logs every 10 s and feeds a 30 s TIMG1 watchdog while the Wi-Fi task keeps waking. If the main executor hangs, or the Wi-Fi task does not wake for a minute, the watchdog resets the chip.

## Verification

The tests use temporary settings, isolated ports and mocked external browser services. They cover autosave, failed optional initialization, scan selection, native provisioning, the four-file setup page and its progress view, HTTP/SSE bounds, idle connections, persistence, real-image OTA validation and log parity. The Linux OTA harness validates into RAM and does not reboot the host.

Hardware acceptance on 2026-12-04 verified a complete Wi-Fi upload, boot from `ota_0` into `ota_1`, configuration retention, reconnect, chip-temperature telemetry, network scanning, parseable Prometheus metrics and repeated HTTP requests. The tested application was 1,945,328 bytes with approximately 63 KiB free heap. Remaining acceptance work is listed in the [design history](design-history.md#status-and-remaining-acceptance-work).
