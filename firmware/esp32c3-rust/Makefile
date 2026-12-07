.PHONY: run check test integration browser c3 image flash package-test tls-probe ota-test captive-test

run:
	cargo run -p clock-host --locked

check:
	cargo fmt --all -- --check
	cargo clippy --locked --all-targets -- -D warnings
	# web/board.js is generated from the KiCad design; fail if it is stale.
	python3 -I tools/board.py --check

# Shared code runs locally without a device or Zephyr.
test:
	cargo test --locked -p display-core -p clock-app --features clock-app/tls
	cargo test --locked -p clock-host --test ota_layout

integration:
	cargo build --locked -p clock-host
	python3 tests/integration.py

browser:
	cargo build --locked -p clock-host
	python3 tests/browser.py

c3:
	python3 tools/build.py

image: c3
	python3 tools/package.py

package-test: image
	python3 tests/package.py

flash: c3
	python3 tools/flash.py

tls-probe:
	cargo run --locked -p clock-host --example weather-tls --features tls-probe

ota-test:
	cargo build --locked -p clock-host
	python3 tests/ota.py

captive-test:
	cargo build --locked -p clock-host
	python3 tests/captive.py
