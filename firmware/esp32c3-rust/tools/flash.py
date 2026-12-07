#!/usr/bin/env python3
"""Explicit serial deployment entry point; packaging never flashes on its own."""
import argparse
import os
from pathlib import Path
import subprocess
import package


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("elf", nargs="?", type=Path, default=package.DEFAULT_ELF)
    parser.add_argument("--port", default=os.environ.get("PORT", "/dev/ttyUSB0"))
    parser.add_argument(
        "--before",
        choices=["default_reset", "no_reset"],
        default="default_reset",
        help="Use no_reset with the physical UART/PROG toggle",
    )
    parser.add_argument(
        "--baud", type=int, default=int(os.environ.get("BAUD", "460800"))
    )
    parser.add_argument(
        "--keep-settings",
        action="store_true",
        help="Keep the saved settings. By default a USB flash blanks the settings "
        "partition: Wi-Fi, name, timezone and every other setting return to defaults, and "
        "the clock starts its setup network",
    )
    args = parser.parse_args()
    if not 9600 <= args.baud <= 3000000:
        parser.error("baud must be between 9600 and 3000000")
    output = package.build_image(args.elf)
    writes = [("0x0", output / "firmware.bin")]
    if not args.keep_settings:
        # Erased flash reads as 0xff; the firmware treats a blank partition as no settings.
        _, _, offset, size = package.read_partitions()["nixier"]
        blank = output / "blank-settings.bin"
        blank.write_bytes(b"\xff" * size)
        writes.append((hex(offset), blank))
    subprocess.run(
        [
            package.esptool(),
            "--chip",
            "esp32c3",
            "--port",
            args.port,
            "--before",
            args.before,
            "--baud",
            str(args.baud),
            "write_flash",
            *(str(x) for write in writes for x in write),
        ],
        check=True,
    )
    if args.before == "no_reset":
        # The chip restarts while the switch still selects PROG, so it waits in the ROM
        # loader; moving the switch does not reset it.
        print("Flashed. Set the switch to UART, then reset or power-cycle the clock.")


if __name__ == "__main__":
    main()
