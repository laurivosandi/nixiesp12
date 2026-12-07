# Rust Nixie firmware

Firmware and web UI for the ESP32-C3 Nixie clock. The same application also runs on Linux, so
the web UI can be developed without a board. How it works inside is in the
[technical reference](../../docs/firmware.md); why, what was tried and what is still to verify
are in the [design history](../../docs/design-history.md).

## Try it on Linux

```sh
cd firmware/esp32c3-rust
cargo run -p clock-host --locked
```

Open **http://127.0.0.1:8080**. Settings persist in `nixie-rust.conf`.

## Install on a clock

```sh
rustup target add riscv32imc-unknown-none-elf --toolchain nightly-2026-08-01
make image
make flash PORT=/dev/ttyUSB0
```

Python esptool is required (tested with 4.7.0). On the board with a UART/PROG switch: set
**PROG**, reset, then run `python3 tools/flash.py --port /dev/ttyUSB0 --before no_reset`; when it
finishes, switch to **UART** and reset.

A USB flash starts the clock afresh: Wi-Fi, the name and every other setting return to defaults.
Add `--keep-settings` to keep them.

## Connect it to Wi-Fi

1. Join the clock's setup network, password **nixieclock**. It is called **nixie-** and the last
   six hex digits of the clock's MAC address (for example `nixie-0ba5d4`), or after its name once
   named.
2. The phone's sign-in prompt opens the setup page; otherwise open **http://192.168.4.1**.
3. Choose your 2.4 GHz network (or enter a hidden one), enter its password and press
   **Connect**.
4. The page shows each step: saved, connecting, getting an address, connected. If an attempt
   fails it says why and keeps retrying; **Change network or password** goes back to the form.
5. Once connected it shows the clock's address on your network. Switch the phone back to your
   network; the page then opens the clock there.

The setup network stays available until the clock has once got the time over your network, even
across power cycles, so a mistyped password can always be fixed. A clock that already worked
opens its setup network only if it cannot join for 3 minutes after boot.

## Use it

Open the clock's address in a browser. The menu holds every setting; changes save by
themselves.

- **Clock:** name, 12/24-hour time, timezone (or follow the location), DST, colon blink;
  under Advanced, the NTP server and how often to resync (1 hour to 1 week, or never).
- **Brightness:** day and night brightness, the night hours (fixed or sunset to sunrise) and how
  long the change takes.
- **Display:** which of time, date and outdoor temperature to rotate through and for how long,
  and the crossfade between them.
- **Location:** search a town or pick a point on the map, for weather and sunset times. The map
  and place list are built in.
- **Wi-Fi:** the network, transmit power, **Power save** and **Prometheus metrics**. Power save
  runs cooler but answers slower. Transmit power and these switches are tried first and kept only
  if the page can still reach the clock; otherwise they revert within 15 seconds.

**Device** shows diagnostics and the live log, and uploads firmware.

Weather defaults to near Keila (59.303 N, 24.413 E) and comes from Open-Meteo.

## Update over the network

```sh
make image
python3 tools/ota.py http://DEVICE_ADDRESS
```

`make image` embeds the private `.ota-token` (created on first build, ignored by Git); keep it,
since clocks accept only updates with their token. `NIXIE_OTA_TOKEN` overrides the file. An
interrupted upload resumes when the command is run again. Updates keep settings. Alternatively
open **Device**, enter the token and upload `clock-c3.bin`.

Release images built by GitHub Actions carry no token, so they cannot be updated over the
network; flash them over USB, or build with `make image`. The HTTP service is meant for a trusted
LAN: the token travels unencrypted. Keep USB recovery available.

For Wi-Fi triage, `NIXIE_DISPLAY=off make image` builds firmware that never starts the display.

## Monitoring

Each clock serves Prometheus metrics at `/metrics`. `monitoring/dashboards/nixie.yaml` is the
"Nixie clocks" Anafarg dashboard; apply it to the cluster whose Prometheus scrapes the clocks:

```sh
kubectl apply -f monitoring/dashboards/nixie.yaml
```

`docker compose up --build` runs the Linux harness with the same tools, each on localhost only:

- **Harness** at http://localhost:8080: the web UI with simulated hardware. Set
  `NIXIE_WEATHER=off` to run without internet, or `NIXIE_SETUP_AP=1` to act as the setup network.
- **Prometheus** at http://localhost:9090, scraping the harness.
- **Anafarg** at http://localhost:8787, showing the same dashboard.

## Develop

```sh
make check
make test
make integration
make browser
make captive-test
make ota-test
make package-test
make tls-probe
cargo clippy --locked -p clock-c3 --release --target riscv32imc-unknown-none-elf -- -D warnings
```

Browser tests need Chrome and Python `websockets`; packaging needs esptool; TLS probes need
internet. Format Rust with rustfmt, Python with Black and `web/` with Prettier.

| Variable                | Default           | Linux behavior                           |
| ----------------------- | ----------------- | ---------------------------------------- |
| `NIXIE_PORT`            | `8080`            | Loopback HTTP port                       |
| `NIXIE_CONFIG`          | `nixie-rust.conf` | Two-slot settings file                   |
| `NIXIE_WEATHER`         | enabled           | Set `off` to disable requests            |
| `NIXIE_WEATHER_FIXTURE` | unset             | Read a weather JSON fixture              |
| `NIXIE_RECORD`          | unset             | Append changed display plans to JSONL    |
| `NIXIE_SETUP_AP`        | unset             | Set `1` for captive-route/DNS simulation |
| `NIXIE_DNS_PORT`        | `5353`            | Loopback UDP port in setup simulation    |
| `NIXIE_OTA_TOKEN`       | `.ota-token`      | Authenticate the RAM-only OTA harness    |

## Generated data

Everything the page draws is built into the firmware, and can be regenerated from git:

| File                 | Generator         | Source                                                               |
| -------------------- | ----------------- | -------------------------------------------------------------------- |
| `data/cities.txt`    | `tools/cities.py` | GeoNames, every place with at least 5,000 people (CC BY 4.0)         |
| `data/countries.txt` | `tools/map.py`    | Natural Earth 1:50m country outlines, release v5.1.2 (public domain) |
| `web/board.js`       | `tools/board.py`  | `nixiesp.kicad_pcb` in the repository root                           |

`make check` fails if `web/board.js` is out of date. The board, leg and spacer colours under
Appearance are kept in each browser, not on the clock.
