# Nixie clock on Zephyr native simulator

A Linux executable running the Zephyr kernel, a 50 Hz clock model, HTTP admin UI and Prometheus endpoint. The SVG preview follows the six IN-12 tubes and four neon separators in the repository photo, with a black PCB and black plastic side supports. The browser receives the model's current and previous digit states, transition fraction, colon state and brightness; it does not calculate a separate clock.

The [firmware review and refactor proposal](../../../docs/firmware-refactor.md) is in the repository's top-level `docs/` directory.

## Visual reference

The tube face uses the 31 × 21 mm envelope and 18 mm character height on page 2 of the [IN-12 data-book drawing](../../../docs/in12-dimensions.pdf), saved from [Dieter's archive](https://www.tube-tester.com/sites/nixie/dat_arch/IN-12A_IN-12B_04.pdf). Cathodes follow the [IN-12B all-digit photograph](https://www.tube-tester.com/sites/nixie/data/in-12/in-12-comp.jpg), with a straight 1, oval 0 and diagonal tails on 6 and 9, including the IN-12's rotated “2” shape for “5”; see the [NIX labs side-by-side tube photograph](https://nixlabs.com.au/nixie/). The rendered 5 is additionally mirrored horizontally to match the requested view. These are approximate SVG contours, not measured cathode outlines. Cool glass-edge reflections surround orange cathode light. Unchanged digits stay at constant opacity during colon and digit transitions. Glass, mesh and supports use [the repository photo](../../../photo.jpg) and [frame geometry](../../../frame.scad) as references. The lower board ends between the black side supports.

## Run

From this directory after building:

```sh
./build/zephyr/zephyr.exe
```

Open <http://127.0.0.1:8080>. Metrics are at <http://127.0.0.1:8080/metrics>. Stop with Ctrl+C. No root, TAP interface, radio blobs, or frontend build tools are required. Port 8080 must be free.

Set `NIXIE_PORT=8082` to use another port. Integration tests use port 8081 and temporary settings, leaving the interactive preview alone.

Settings are saved to `nixie-sim.conf` in the current directory. To choose another location:

```sh
NIXIE_CONFIG=/tmp/my-nixie.conf ./build/zephyr/zephyr.exe
```

The server binds only to loopback and has no authentication. It is a local development tool, not a LAN deployment configuration. Do not expose it through a proxy without adding authentication and request-origin protections.

## Build

Requires Linux, GCC, CMake, Ninja, Python and Zephyr's Python build dependencies. Tested with Zephyr 4.4.0, commit `684c9e8f32e4373a21098559f748f06915f950c9`, on x86-64 Linux with GCC 13.3.0. No external Zephyr modules are needed for this target.

```sh
make build ZEPHYR_BASE=/path/to/zephyr
make test
make integration
```

On the development laptop, the existing checkout is `/home/lauri/cubesat_bridge/pico-csp/zephyr`. The Makefile explicitly selects that checkout's CMake package when passed as `ZEPHYR_BASE`, so other registered Zephyr installations do not select a different version.

The output is `build/zephyr/zephyr.exe`, an ordinary Linux executable with Zephyr scheduling inside it. It is not an ESP32 instruction-set emulator or a flashable C3 image. Native sockets offload networking to Linux; this exercises the application HTTP behavior but not the C3 radio or the embedded network data path. See [native simulator documentation](https://docs.zephyrproject.org/latest/boards/native/native_sim/doc/index.html).

## Implemented behavior

- Time, date in YY MM DD order, or alternation every ten seconds.
- 12/24-hour display and the original digit-to-shift-register encoding.
- Blinking colons, stale-time blinking, adjustable day/night brightness and digit blending.
- Daytime and midnight-crossing dimming intervals; equal hours disable the schedule.
- Dimming takes precedence over blending, matching the existing firmware policy.
- Timezone conversion through the host C library, including POSIX rules and host-supported zone names.
- Complete configuration validation, queued saves and application at display iteration boundaries.
- Atomic file replacement on save, with file flush and fsync; this is a host prototype, not MCU flash persistence or a complete power-loss durability implementation.
- Cached display status and bounded HTTP responses.
- Temporary fixed-time and stale-time controls for inspecting the clock model.

Time comes from the laptop. The NTP server setting is persisted for future hardware use but does not start an NTP client. Wi-Fi credentials/provisioning, OTA, MCU storage, real SPI/RMT and electrical timing are not implemented. A host filesystem operation can block native simulation progress; host test timings are not MCU scheduling guarantees.

Zephyr's HTTP server runs an event loop shared by admin and metrics routes. This prototype does not yet supply separate server threads for those routes. Slow-client/concurrent-scrape tests cover the current bounded handlers; stronger isolation remains a hardware refactor decision.

## Source layout

| File | Role |
| --- | --- |
| `src/clock_model.c` | Pure rendering, schedule and transition logic; no Zephyr or hardware dependencies |
| `src/main.c` | Zephyr tasks, synchronized snapshots, HTTP routes and telemetry |
| `src/platform_host.c` | Host wall clock, timezone and file storage adapter |
| `web/` | Embedded HTML, CSS and JavaScript/SVG; no external assets or CDNs |
| `tests/clock_model_test.c` | Clock policy boundary tests |
| `tests/integration.py` | Starts the executable and checks API, persistence and concurrent scrapes |

## API

| Method | Path | Behavior |
| --- | --- | --- |
| GET | `/` | Admin UI and SVG preview |
| GET | `/api/config` | Active settings |
| PUT | `/api/config` | Validate a complete settings object; return 202 with requested version |
| GET | `/api/status` | Display snapshot, save status and applied version |
| PUT | `/api/simulation` | Set `epoch_seconds` (0 follows host time) and boolean `stale` |
| GET | `/metrics` | Prometheus text format |

A 202 response means queued, not saved. Poll status until `applied_version` reaches the requested version, or `save_failed` becomes true. Failed saves leave the prior configuration active. In-progress saves return 409 to additional updates. Request bodies are limited to 1023 bytes.

The preview polls at approximately 20 Hz while visible and 1 Hz in a background tab. The model runs at 50 Hz independently. SVG shows an approximation of the tubes' light output, not a calibrated optical or electrical simulation.

## Validation on the development laptop

On 2026-11-06, clock policy tests and executable integration tests passed, including settings rejection, fixed-time rendering, stale-time blanking and persistence across restart. A short run of 200 scrapes with four concurrent clients plus one incomplete HTTP client completed without errors; the maximum measured request latency was 11.6 ms. This is a local smoke test, not a 24-hour soak or C3 performance result.

Chrome checks at 1440-pixel desktop and 390-pixel mobile widths showed connected clock state, no JavaScript exceptions and no horizontal page overflow. The SVG model was visually inspected at both sizes.

`CONFIG_HTTP_SERVER_MAX_HEADER_LEN=128` is intentional: the default response-header buffer in this Zephyr version truncated the longer Prometheus content type, resulting in malformed responses.
