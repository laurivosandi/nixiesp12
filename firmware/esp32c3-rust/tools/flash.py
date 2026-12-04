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
    args = parser.parse_args()
    if not 9600 <= args.baud <= 3000000:
        parser.error("baud must be between 9600 and 3000000")
    output = package.build_image(args.elf)
    offset, image = "0x0", "firmware.bin"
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
            offset,
            str(output / image),
        ],
        check=True,
    )


if __name__ == "__main__":
    main()
