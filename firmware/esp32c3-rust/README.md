# Rust Nixie firmware

The same clock application and web UI run as a native Linux executable and on an ESP32-C3. Linux development needs Rust and no MCU emulator or radio libraries.

```sh
cd firmware/esp32c3-rust
cargo run -p clock-host --locked
```

Open **http://127.0.0.1:8080**. Settings persist in `nixie-rust.conf`. The pinned toolchain is `nightly-2026-08-01`; dependencies are locked in `Cargo.lock`. Add `--offline` to Cargo commands once dependencies are cached.

## Workspace

| Component | Responsibility |
| --- | --- |
| `display-core` | `no_std` calendar, IANA/POSIX timezones, numeric readings, rotations, encoding and electrical phase plans |
| `clock-app` | `no_std` settings transactions, bounded HTTP/SSE, metrics, storage, captive DNS, weather decoding and TLS verification |
| `clock-host` | Linux sockets, file storage, HTTPS, trace recording and simulated Wi-Fi/OTA adapters |
| `clock-c3` | GPIO/timer output, radio, Embassy networking, SNTP, provisioning, temperature, flash and OTA |
| `web` | Self-hosted HTML/CSS/JavaScript embedded in both executables |
| `tools` | Build, esptool packaging, USB flashing and OTA upload |

See the [rewrite design](../../docs/rust-rewrite.md) for the architecture and radio-blob measurements. Wi-Fi/PHY blobs remain dependencies of `esp-radio`; BLE and ESP-NOW are disabled. The embedded stack is pinned to `esp-hal 1.1.2`, `esp-rtos 0.3.0`, `esp-radio 0.18.0` and `embassy-net 0.9.1`.

## Display and configuration

The production backend drives the display with **I2S and DMA**, described below. The CPU runs at 80 MHz, and Wi-Fi uses modem sleep: the radio wakes for each DTIM beacon, so the first request after a quiet period can take a few hundred milliseconds.

| Signal | Pin |
| --- | --- |
| Serial data | GPIO2 |
| Shift clock | GPIO20 |
| Latch | GPIO9 |

The 74HC595 chain is driven by I2S0 and DMA with no CPU in the timing path: BCLK drives SRCLK (GPIO 20), DOUT drives SER (GPIO 2) and a one-bit WS pulse drives RCLK (GPIO 9). Three 16-bit TDM channels make each I2S frame one 48-bit word, so every word latches by itself every 18 µs (8/3 MHz bit clock). A PWM frame is 256 words (4.608 ms, about 217 Hz) in a 1,536-byte buffer that DMA replays forever. During a crossfade the display task plans every frame, so the fade advances each 4.6 ms; otherwise it sleeps until the application publishes a change. When the plan changes, the CPU encodes the other buffer and relinks the descriptor rings; the DMA switches at the next frame boundary, and the CPU reads the DMA's descriptor registers to know when the old buffer is free again. At boot, a probe replays known words at a 128 kHz bit clock and samples the pins to find where WS falls within the frame, and the encoder lays out the bitstream so every latch takes exactly the intended word. Settings saves and OTA writes take turns on the flash without blanking the tubes: DMA keeps replaying the current frame from RAM while the CPU is stalled. Interrupt masking and flash operations can only delay the next frame change, such as a crossfade step, never cut a word short. The application reserves 100 KiB of heap; a linker assertion preserves at least 24 KiB main stack.

The UI offers **Time, Date and Weather** in that order, with enable switches and durations. Valid edits autosave after 200 ms; brightness previews immediately. Numeric readings use signed fixed-point hundredths, a unit, sample time and expiry. The right bottom neon marks decimals; the left top neon marks negative values. Source/sign changes are atomic. Night runs from a chosen hour or sunset until a chosen hour or sunrise; sunset and sunrise are calculated for the weather location, and polar day or night counts as all day or all night. Brightness ramps linearly between the day and night settings over a 0–60 minute transition centred on each change. Brightness is perceptual: the tubes are lit for the square of the setting (50% lights a quarter of each frame), and any non-zero setting lights at least one 18 µs word. A crossfade splits the lit time linearly between old and new digits, so every tube keeps its total brightness through the fade. Crossfade works at any brightness, in whole words.

A settings update returns 202 while queued. `version`, `save_pending` and `save_failed` in state/SSE report durable verification and publication at a render boundary. A failed save keeps the previous configuration; another update while one is pending returns 409. Two checksummed 4 KiB settings slots recover interrupted saves. There are no Arduino/NVS/LittleFS imports.

## Time and weather

The complete timezone list and DST rules are embedded from `chrono-tz 0.10.4`. Automatic DST follows the selected zone offline; **On** selects summer time and **Off** standard time, including half-hour and negative-DST zones. Timezone rule changes require a firmware database update. Explicit POSIX rules also work through the API. Linux follows the computer clock; C3 uses SNTP.

Weather defaults to **59.303 N, 24.413 E**, near Keila. Coordinates are configurable. Open-Meteo's model-derived current temperature has a roughly 315-byte response, compared with over 120 KiB for the all-station Ilmateenistus XML feed. Fetches run about every 15 minutes with jitter and bounded backoff. Invalid responses keep the last good sample without refreshing its age; the default expiry is 60 minutes.

```text
https://api.open-meteo.com/v1/forecast?latitude=59.3030&longitude=24.4130&current=temperature_2m&timeformat=unixtime
```

The optional map loads only when opened. OSM tiles, Open-Meteo/GeoNames place search and coordinate-to-timezone detection run in the browser; coordinates and the current timezone remain usable without those services. Map initialization and timezone-list failures do not block Wi-Fi or the clock. See [OSM tile policy](https://operations.osmfoundation.org/policies/tiles/), [geocoding](https://open-meteo.com/en/docs/geocoding-api) and [weather documentation](https://open-meteo.com/en/docs).

C3 weather starts after time synchronization and verifies the certificate chain, hostname, validity and TLS handshake signature using WebPKI/RustCrypto with ISRG Root X2. Unsupported chains fail closed. Linux normally uses rustls; `make tls-probe` exercises the embedded verifier on Linux, including rejection checks. The custom verifier plugs into the published `embedded-tls` crate; nothing is vendored.

## Wi-Fi setup and captive portal

On first boot, join **Nixie-XXXXXX**, password **nixieclock**. The suffix is printed on serial. Open **http://192.168.4.1** or the phone's Wi-Fi sign-in prompt.

Wi-Fi setup is near the top. Scan and select a 2.4 GHz network, then enter its password. Results are capped at 24, deduplicated, sorted by signal and cached for 15 seconds. Hidden-network entry remains available. A native HTML POST form works without JavaScript; cross-origin forms and invalid/duplicate fields are rejected. Credentials are stored on-device and never returned by the API or logged. Optional `NIXIE_WIFI_SSID` / `NIXIE_WIFI_PASSWORD` build variables bootstrap unstored credentials.

Setup mode uses AP+station so scanning works while serving the page. Three failed associations enable the setup AP; a successful connection disables it. DHCP advertises the AP as gateway and DNS. AP-only wildcard DNS returns `192.168.4.1` for A queries and NODATA for AAAA. Unknown HTTP GET/HEAD paths redirect to setup, covering Android, Apple and Windows probes. Assets and APIs retain their normal responses; station HTTP and HTTPS are not intercepted. Reconnect after a provisioning update to receive new DHCP options.

## HTTP and diagnostics

Headers are limited to 2 KiB, bodies to 3 KiB and dynamic responses/events to 6 KiB. Static assets use their own embedded slices. Idle preconnections and abandoned requests close silently. Non-SSE responses send `Connection: close`. Linux allows 16 connections and two SSE streams; C3 uses three station workers (two streams maximum) and two AP workers (one stream maximum). The UI uses one coalesced 5 Hz state stream and closes it while hidden.

| Method | Route | Behavior |
| --- | --- | --- |
| GET | `/`, `/device` | Clock UI and device maintenance |
| GET | `/api/state`, `/api/config` | Active state or configuration |
| GET | `/api/timezones` | Embedded IANA names |
| PUT | `/api/config`, `/api/wifi` | Queue validated settings |
| POST | `/setup/wifi` | Native HTML Wi-Fi form fallback |
| GET | `/api/wifi/scan` | Radio scan; marked simulated results on Linux |
| GET | `/api/events` | SSE state snapshots |
| GET | `/api/debug`, `/api/debug/events` | Diagnostics snapshot or SSE |
| GET | `/metrics` | Prometheus text |
| GET | `/api/ota/status` | Upload state |
| PUT | `/api/ota/start`, `/api/ota/chunk`, `/api/ota/finish`, `/api/ota/cancel` | Token-protected firmware upload |
| PUT | `/api/reboot` | Token-protected restart |
| PUT | `/api/simulation`, `/api/reading` | Linux-only time/staleness control and numeric input |

**Device → Diagnostics** shows build, firmware slot, heap, networking, weather and approximate internal chip temperature. It shares identical application log lines with serial/stderr through a 16-line RAM ring, capped at 112 bytes per line. Boot ROM output and panic backtraces remain serial-only. Logs reset on reboot; breakpoint debugging still needs USB/JTAG. Supply voltage is not measured.

Metrics include build/platform and firmware-slot `_info` labels; connectivity, clock, heap, settings and weather status; and `nixie_chip_temperature_celsius`. IP is omitted. `nixie_boot_time_seconds` is latched at the first valid NTP sync and never changes until reboot; before synchronization it is absent. Calculate uptime as `time() - nixie_boot_time_seconds`.

On the device, `nixie_display_frame_rebuilds_total` counts encoded frame buffers (one per frame during crossfades and brightness changes, none while the display is steady) and `nixie_display_max_rebuild_seconds` is the longest encode. `nixie_display_brightness_percent` is the current brightness setting, including any day/night ramp, and `nixie_display_night` is 1 past the middle of the ramp into night. `nixie_task_wakeups_total{task=...}` counts how often each task woke. `application` counts application ticks: on the device they come only when the frame can change by itself (half-second colon and stale blinks, whole-second rotations), about three a second, or right after an HTTP write, save, weather result or time sync; the Linux runner ticks every 20 ms. On the device, `display`, `storage`, `weather`, `wifi`, `sntp` and `temperature` count loop wakeups, `http` accepted requests, `events` live-stream updates, and `dhcp` and `dns` setup-AP packets. Time metrics use seconds; weather error labels are escaped.

## Build and deployment

```sh
rustup target add riscv32imc-unknown-none-elf --toolchain nightly-2026-08-01
make image
make flash PORT=/dev/ttyUSB0
```

Python esptool is required for packaging/flashing (tested with 4.7.0). `ESPTOOL` selects its executable; `BAUD` defaults to 460800. Packaging downloads the stock ESP-IDF bootloader from the espflash v4.7.0 release pinned in `tools/bootloader.json` (Apache-2.0), verifies its SHA-256 and caches it as `target/esp32c3-bootloader.bin`; to package offline, place the same file there. It targets C3 revision 0.3+ and is rewritten for DIO/40 MHz flash and 4 MiB. No espflash executable or Arduino installation is needed.

For the board with a UART/PROG toggle: set **PROG**, reset, then run `python3 tools/flash.py --port /dev/ttyUSB0 --before no_reset`. After write verification, switch to **UART** and reset.

| Partition | Offset | Size |
| --- | --- | --- |
| `otadata` | `0xe000` | 8 KiB |
| `ota_0` | `0x10000` | 1,984 KiB |
| `ota_1` | `0x200000` | 1,984 KiB |
| `nixier` (`data/undefined`, type 1/6) | `0x3f0000` | 8 KiB |

Packaging produces the ELF, application `clock-c3.bin`, merged `firmware.bin`, bootloader, partition table, erased OTA metadata, linker map and hashed manifest under `target/riscv32imc-unknown-none-elf/release/`. USB flashes `firmware.bin` at address 0 and resets selection to slot 0 while preserving settings. Use `clock-c3.bin` for OTA, which writes the inactive slot. The partition parser/library regression test validates the exact packaged table and switches 0→1→0.

### OTA

`make c3` creates a private `.ota-token` (mode 0600, ignored by Git) and embeds it. Retain the token for subsequent updates; `NIXIE_OTA_TOKEN` overrides the file. The uploader requires an existing token. Direct Cargo builds without this environment variable disable OTA and remote reboot.

After the initial USB installation:

```sh
make image
python3 tools/ota.py http://DEVICE_IP
```

Alternatively open **Device**, enter the token and upload `clock-c3.bin`. Uploads use sequential 2 KiB chunks and a 60-second inactivity timeout. On completion, flash is read back and checked for the SHA-256 digest, C3/project descriptor, segment bounds and XOR checksum before ESPressif's OTA library selects the slot and reboots. Bootloader, partition table and settings are not updated over OTA.

Release images built by CI carry no token, so OTA and remote reboot are disabled on them; flash them over USB, or rebuild with `make image` to enable OTA.

The HTTP service is intended for a trusted LAN: OTA/reboot require a bearer token, but HTTP does not encrypt it. Signed-image enforcement and Secure Boot are not configured. The stock bootloader validates images; automatic rollback from a valid image with a runtime bug is not guaranteed. Keep USB recovery available. See [Espressif's Rust OTA support](https://docs.espressif.com/projects/rust/book/application-development/ota.html).

## Development and verification

| Variable | Default | Linux behavior |
| --- | --- | --- |
| `NIXIE_PORT` | `8080` | Loopback HTTP port |
| `NIXIE_CONFIG` | `nixie-rust.conf` | Two-slot settings file |
| `NIXIE_WEATHER` | enabled | Set `off` to disable requests |
| `NIXIE_WEATHER_FIXTURE` | unset | Read a weather JSON fixture |
| `NIXIE_RECORD` | unset | Append changed display plans to JSONL |
| `NIXIE_SETUP_AP` | unset | Set `1` for captive-route/DNS simulation |
| `NIXIE_DNS_PORT` | `5353` | Loopback UDP port in setup simulation |
| `NIXIE_OTA_TOKEN` | `.ota-token` | Authenticate the RAM-only OTA harness |

```sh
make check
make test
make integration
make browser
make captive-test
make ota-test
make package-test
make tls-probe
```

Browser tests require Chrome and Python `websockets`; packaging requires esptool. TLS probes require internet. Other integration tests use temporary settings, isolated ports and mocked external browser services. They cover autosave, failed optional initialization, scan selection, native provisioning, HTTP/SSE bounds, idle connections, persistence, real-image OTA validation and log parity. The Linux OTA harness validates into RAM and does not reboot the host. Format Rust with rustfmt, Python with Black and `web/` with Prettier.

Run the embedded lint separately:

```sh
cargo clippy --locked -p clock-c3 --release --target riscv32imc-unknown-none-elf -- -D warnings
```

Hardware acceptance on 2026-12-04 verified a complete Wi-Fi upload, boot from `ota_0` into `ota_1`, configuration retention, reconnect, chip-temperature telemetry, network scanning, parseable Prometheus metrics and repeated HTTP requests. The tested application was 1,945,328 bytes with approximately 63 KiB free heap. Remaining display acceptance includes logic-analyzer validation, tube behavior under load and a prolonged soak.
