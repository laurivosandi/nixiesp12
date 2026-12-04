SHELL := /bin/bash
.PHONY: build run test integration

build:
	@test -n "$(ZEPHYR_BASE)" || { echo 'Set ZEPHYR_BASE to a Zephyr 4.4 checkout'; exit 1; }
	cmake -S . -B build -GNinja -DBOARD=native_sim/native/64 \
	  -DZEPHYR_BASE="$(ZEPHYR_BASE)" -DZephyr_DIR="$(ZEPHYR_BASE)/share/zephyr-package/cmake" \
	  -DZEPHYR_TOOLCHAIN_VARIANT=host -DZEPHYR_MODULES= \
	  -DUSER_CACHE_DIR="$(CURDIR)/build/cache" -DBUILD_VERSION=nixie-native-prototype
	cmake --build build

run:
	./build/zephyr/zephyr.exe

test:
	@mkdir -p build
	$(CC) -std=gnu11 -Wall -Wextra -Werror -Isrc tests/clock_model_test.c src/clock_model.c -o build/clock_model_test
	./build/clock_model_test

integration:
	python3 tests/integration.py
