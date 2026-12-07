# Rust firmware: design history and findings

Why the firmware in `firmware/esp32c3-rust` is built the way it is, what was tried and measured
on the way, and what acceptance work remains. How it works now is in the
[technical reference](firmware.md); building, flashing and using it are in the
[firmware README](../firmware/esp32c3-rust/README.md).

## Why the Arduino firmware was replaced

The Arduino sketch (removed in commit `475f821`; last reviewed at
[2895f87](https://github.com/laurivosandi/nixiesp12/blob/2895f87/firmware/esp32c3-arduino/esp32c3-arduino.ino))
had to keep Nixie timing steady alongside Wi-Fi, configuration requests and Prometheus scrapes on
the single-core ESP32-C3. A source review on 2026-11-06 found that its problems were sequencing
and ownership, not language or OS:

- `DisplayTask` held `portENTER_CRITICAL` around `rmtWrite(..., RMT_WAIT_FOR_EVER)`, which takes a
  mutex and waits on an interrupt-completed event group inside an interrupt-disabled section.
- The display task ran at priority 24, above Wi-Fi (23) and lwIP (18).
- Near-maximum dimming produced RMT sequences of about 20.48 ms in a 20 ms frame; RMT write
  failures were ignored.
- Dimming shifted replacement data while a latch pulse was pending, leaving about 312 µs before
  the second latch; removing the critical sections alone would expose half-shifted words.
- Metrics shared WiFiManager's synchronous server with provisioning and saves, built a growing
  `String` per scrape, left SSID labels unescaped and used a changing display-state label.
- Settings were spread over separately written files, so a partial write left a mixed
  configuration; the portal could overwrite saved values with defaults.
- Builds installed unpinned Arduino core and WiFiManager versions.

Those findings set the requirements the rewrite kept: one owner per peripheral and per flash
region, a latest-value mailbox to the display, complete settings published at a frame boundary,
bounded HTTP handlers that only serialize snapshots, escaped and stable metric labels, a
versioned two-slot settings record, and pinned builds.

## Platform choice

Options considered were native ESP-IDF (C++ or Rust wrappers), `esp-hal` + `esp-rtos` + Embassy,
Zephyr, NuttX and Ariel OS. The rewrite uses `esp-hal`/`esp-rtos`/Embassy with `esp-radio` and
`embassy-net`, dropping Arduino, WiFiManager and FreeRTOS, with a clean flash layout and no
legacy imports. A separate core for the display (ESP32-S3) was not needed once display timing
moved into I2S and DMA.

The application is a portable `no_std` library run by two thin executables: a Linux runner for
everyday development (no board, emulator, root or radio blobs) and the C3 runner. Linux timing
tests say nothing about MCU timing; hardware acceptance below covers that.

No supported C3 Wi-Fi path is buildable entirely from source: Zephyr, NuttX and `esp-radio` all
link Espressif's radio blobs, and [ESP32C3-Open-MAC](https://github.com/ESP32C3-Open-MAC/esp32c3-open-mac)
and [Ferris-on-Air](https://github.com/esp32-open-mac/FoA) are not yet a working replacement.
The firmware is open down to the radio driver; replacing that is out of scope.

## Display output: bit-banging, SPI, then I2S

Bit-banged GPIO with timer deadlines made every phase depend on task scheduling. Quad SPI left
100–500 µs gaps between transfers, stretching the final phase. I2S in TDM mode with three 16-bit
channels makes one I2S frame exactly one 48-bit shift-register word with its own latch pulse, so
no latch can capture half a word and the CPU is out of the timing path; see the
[technical reference](firmware.md#display-output).

A perceptual (squared) crossfade split was tried and visibly dimmed tubes mid-fade; the split is
linear so each tube's total light stays constant. Lateness and missed-phase metrics from the
bit-banged design were removed once output stopped depending on scheduling.

## Wi-Fi: the display I2S disturbs transmission

Symptom, on several boards and two programmers, and earlier with the Arduino firmware: phones
join the setup network and the clock hears everything they send, but almost nothing it sends to
one device arrives. DHCP needs many retries, DNS answers go missing, TCP never connects; a
laptop's ARP for 192.168.4.1 stays incomplete. Beacons and other broadcasts get through.

Each of these was tested on the setup network and did not fix it on its own:

| Tried                                                               | Result                                 |
| ------------------------------------------------------------------- | -------------------------------------- |
| Transmit power capped at 8.5 dBm                                    | DNS replies reached one phone; TCP failed |
| Fixed rates (1 Mbit/s setup, 6 Mbit/s station), AMPDU off           | No change                              |
| Open setup network (no encryption)                                  | No change                              |
| Setup network on channel 6 instead of the router's channel 1        | Clients dropped within 0.3 s           |
| Second board, second programmer                                     | Same failure                           |
| Display pins at 5 mA drive instead of 20 mA                         | No change                              |
| I2S and DMA running with no pins routed, no tubes or chips attached | Same failure                           |
| Display output off (I2S never started)                              | Works: page loads, TCP and HTTP normal |
| I2S at half rate (BCLK 4/3 MHz instead of 8/3 MHz), display running | Works                                  |

So the cause is inside the chip: I2S at 8/3 MHz BCLK (13.33 MHz MCLK) disturbs the radio's
transmissions regardless of pins or load. The mechanism was not established. **Do not raise the
word rate without repeating the setup-page test on a known-bad board.** `NIXIE_DISPLAY=off`
builds firmware without display output for this kind of triage.

Kept afterwards: the half-rate I2S, 5 mA pad drive (softer edges cannot hurt), the transmit power
cap with its probe trial, and modem sleep off by default. Fixed rates and the open network were
removed. The setup network also had too few connection handlers: a browser opens the page,
stylesheet and scripts at once, connections beyond the listeners were reset without retry, and
scripts went missing. That led to the four-file setup page and to connections queueing on
listening sockets instead of being refused.

## Weather provider

Open-Meteo's current-conditions endpoint was the smallest suitable response measured on
2026-11-29 for Keila (59.303 N, 24.413 E), with `Accept-Encoding: identity`, bodies only:

| Candidate                                                     | Body          | Notes                                              |
| ------------------------------------------------------------- | ------------: | -------------------------------------------------- |
| Open-Meteo, current temperature only                          | **316 bytes** | Selected; structured JSON for one location         |
| Ilmateenistus station ticker (`jaam=1&stiil=1` example)       | 1,263 bytes   | Haapsalu example, HTML with injected script        |
| Ilmateenistus `xml/observations.php`                          | 121,632 bytes | Contains Keila station `41107`; all stations       |
| `https://ilm.ee/` landing page                                | 235,304 bytes | Full HTML page                                     |

Adding relative humidity brought the Open-Meteo body to 368 bytes (2026-12-07). Its values are
model-derived, not readings from the Keila station; the Ilmateenistus XML is the source to use
for a future measured-observation adapter. See the
[Open-Meteo API](https://open-meteo.com/en/docs), its [licence](https://open-meteo.com/en/licence)
and the [Ilmateenistus feeds](https://www.ilmateenistus.ee/teenused/ilmainfo/?lang=en).

## Wi-Fi blob size

Measured on 2026-11-29 from the Arduino ESP32-C3 build with core 3.3.10, not from a Rust build.
The core closed radio archives contributed about **257 KiB of linked image payload** and
**19 KiB of static RAM**, roughly 22.5% of that 1,167,184-byte application:

| Archive          | Archive bytes                | Linked payload |
| ---------------- | ---------------------------: | -------------: |
| `libnet80211.a`  | 1,199,674                    | 151.8 KiB      |
| `libpp.a`        | 545,694                      | 63.0 KiB       |
| `libphy.a`       | 208,024                      | 36.2 KiB       |
| `libcoexist.a`   | 87,302                       | 5.8 KiB        |
| Core, combined   | **2,040,694 (1.95 MiB)**     | **256.6 KiB**  |

Archive sizes include unused members and metadata and are not flash requirements. Payload was
taken from retained `.flash.text`, `.flash.rodata`, `.iram0.text` and `.dram0.data` ranges after
the map's memory-map marker, with overlapping ranges merged; static RAM from `.iram0.text`,
`.dram0.data` and `.dram0.bss`. Dynamically allocated radio buffers are not included. Measure
again from a pinned Rust release map before relying on these numbers for the Rust image.

## Status and remaining acceptance work

Done on hardware (2026-12-04): Wi-Fi OTA from `ota_0` into `ota_1` with settings retained,
reconnect, chip temperature, scanning, parseable metrics and repeated HTTP requests; the tested
application was 1,945,328 bytes with about 63 KiB heap free.

Outstanding before calling the replacement qualified:

1. Logic-analyzer check of every display mode and minimum/maximum brightness: complete words
   before every latch edge, zero unsafe latches, under radio traffic.
2. A 24-hour soak with concurrent scrapes and configuration saves, Wi-Fi interruptions, NTP loss
   and corrections, reboots and interrupted settings writes. Proposed target: no failed scrapes
   and p99 scrape latency below 100 ms on a controlled LAN; unconfirmed buffer switches stay at
   zero and heap stays stable.
3. Confirm the negative-temperature sign/decimal neon convention on a real clock.
4. Rust-image blob, TLS buffer and heap measurements from a pinned release map.
5. Automatic rollback of a valid image with a runtime bug is not configured; serial recovery
   stays the fallback.
