#!/usr/bin/env python3
"""Build bootloader, application, partition table and merged image using esptool."""
import csv
import hashlib
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tomllib
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
DEFAULT_ELF = ROOT / "target/riscv32imc-unknown-none-elf/release/clock-c3"
# Stock ESP-IDF v6.1 DIO bootloader (C3 rev 0.3+) from the pinned espflash release.
# It is downloaded once, checked against the pinned SHA-256 and cached under target/.
BOOTLOADER_PIN = ROOT / "tools/bootloader.json"
BOOTLOADER_CACHE = ROOT / "target/esp32c3-bootloader.bin"
PARTITIONS = ROOT / "partitions.csv"
TABLE_OFFSET = 0x8000


def esptool():
    tool = (
        os.environ.get("ESPTOOL")
        or shutil.which("esptool")
        or shutil.which("esptool.py")
    )
    if not tool:
        raise SystemExit("Install esptool or set ESPTOOL=/path/to/esptool")
    return tool


def verify_bootloader(data, metadata):
    if hashlib.sha256(data).hexdigest() != metadata["sha256"]:
        raise ValueError("Pinned bootloader checksum mismatch")
    if len(data) >= TABLE_OFFSET or data[0] != 0xE9 or data[12:14] != b"\x05\x00":
        raise ValueError("Invalid ESP32-C3 bootloader or partition overlap")


def bootloader():
    """Return the verified cached bootloader path and its pin, downloading it if needed."""
    metadata = json.loads(BOOTLOADER_PIN.read_text())
    if not BOOTLOADER_CACHE.exists():
        print(f"Downloading pinned bootloader from {metadata['url']}", flush=True)
        with urllib.request.urlopen(metadata["url"], timeout=30) as response:
            data = response.read(TABLE_OFFSET)
        verify_bootloader(data, metadata)
        BOOTLOADER_CACHE.parent.mkdir(parents=True, exist_ok=True)
        partial = BOOTLOADER_CACHE.with_suffix(".partial")
        partial.write_bytes(data)
        partial.replace(BOOTLOADER_CACHE)
    verify_bootloader(BOOTLOADER_CACHE.read_bytes(), metadata)
    return BOOTLOADER_CACHE, metadata


def read_partitions(path=PARTITIONS):
    """Parse partitions.csv, the single source of the flash layout, into name -> entry."""
    types = {"app": 0, "data": 1}
    subtypes = {"factory": 0}
    entries = {}
    end = 0x9000
    lines = (
        line
        for line in path.read_text().splitlines()
        if line.strip() and not line.lstrip().startswith("#")
    )
    for row in csv.reader(lines):
        if len(row) != 6:
            raise ValueError("Partition rows must have six fields")
        name, kind, subtype, offset, size, flags = (s.strip() for s in row)
        kind = types[kind] if kind in types else int(kind, 0)
        subtype = subtypes[subtype] if subtype in subtypes else int(subtype, 0)
        offset, size = int(offset, 0), int(size, 0)
        alignment = 0x10000 if kind == 0 else 0x1000
        if offset < end or offset % alignment or size <= 0 or size % 4096:
            raise ValueError("Partitions overlap or have invalid alignment/size")
        if not name or len(name.encode()) > 16 or flags or offset + size > 0x400000:
            raise ValueError("Invalid partition name, flags or flash bounds")
        if name in entries:
            raise ValueError(f"Duplicate partition {name}")
        entries[name] = (kind, subtype, offset, size)
        end = offset + size
    # Roles the firmware relies on: OTA metadata, two equal app slots, and the
    # two-record settings partition that clock-c3 looks up by label.
    required = {
        "otadata": lambda k, t, o, s: (k, t, s) == (1, 0, 0x2000),
        "ota_0": lambda k, t, o, s: (k, t) == (0, 0x10),
        "ota_1": lambda k, t, o, s: (k, t, s) == (0, 0x11, entries["ota_0"][3]),
        "nixier": lambda k, t, o, s: (k, t, s) == (1, 6, 8192),
    }
    for name, valid in required.items():
        if name not in entries or not valid(*entries[name]):
            raise ValueError(f"Partition {name} is missing or has the wrong type/size")
    return entries


def partition_table(path=PARTITIONS):
    table = b"".join(
        struct.pack("<HBBII16sI", 0x50AA, kind, subtype, offset, size, name.encode(), 0)
        for name, (kind, subtype, offset, size) in read_partitions(path).items()
    )
    table += b"\xeb\xeb" + b"\xff" * 14 + hashlib.md5(table).digest()
    return table.ljust(0xC00, b"\xff")


def build_image(elf=DEFAULT_ELF):
    elf = Path(elf).resolve()
    if not elf.is_file():
        raise SystemExit("Run make c3 first")
    if elf.read_bytes()[:4] != b"\x7fELF":
        raise ValueError("Expected an ELF application")
    tool = esptool()
    output = elf.parent
    bootloader_source, provenance = bootloader()
    layout = read_partitions()
    otadata, app_offset, app_size = (
        layout["otadata"][2],
        layout["ota_0"][2],
        layout["ota_0"][3],
    )
    settings_offset = layout["nixier"][2]
    (output / "partitions.bin").write_bytes(partition_table())
    (output / "otadata.bin").write_bytes(b"\xff" * layout["otadata"][3])
    command = [tool, "--chip", "esp32c3"]
    flash_parameters = [
        "--flash_mode",
        "dio",
        "--flash_freq",
        "40m",
        "--flash_size",
        "4MB",
    ]
    # merge_bin leaves digest-protected headers unchanged; the image writer
    # updates the flash parameters and regenerates the validation digest.
    from esptool import __version__ as image_api_version
    from esptool.bin_image import LoadFirmwareImage

    boot_image = LoadFirmwareImage("esp32c3", str(bootloader_source))
    # esptool 4.7's writer expects section names even for parsed binary segments.
    for segment in boot_image.segments:
        if not hasattr(segment, "name"):
            segment.name = ""
    boot_image.flash_mode = 2  # DIO
    boot_image.flash_size_freq = 0x20  # 4 MiB, 40 MHz
    boot_image.save(str(output / "bootloader.bin"))
    subprocess.run(
        [
            *command,
            "elf2image",
            *flash_parameters,
            "--min-rev-full",
            "3",
            "--elf-sha256-offset",
            "0xb0",
            "--output",
            str(output / "clock-c3.bin"),
            str(elf),
        ],
        check=True,
    )
    image = (output / "clock-c3.bin").read_bytes()
    if len(image) > app_size or struct.unpack_from("<I", image, 0x20)[0] != 0xABCD5432:
        raise ValueError(
            "Application exceeds its partition or lacks an ESP-IDF descriptor"
        )
    subprocess.run(
        [
            *command,
            "merge_bin",
            "--output",
            str(output / "firmware.bin"),
            "0x0",
            str(output / "bootloader.bin"),
            hex(TABLE_OFFSET),
            str(output / "partitions.bin"),
            hex(otadata),
            str(output / "otadata.bin"),
            hex(app_offset),
            str(output / "clock-c3.bin"),
        ],
        check=True,
    )
    merged = (output / "firmware.bin").read_bytes()
    if len(merged) > settings_offset or merged[app_offset:] != image:
        raise ValueError(
            "Merged image overlaps settings or differs from the application"
        )
    maps = list((output / "build").rglob("clock-c3.map"))
    if not maps:
        raise SystemExit("Linker map is missing")
    shutil.copyfile(max(maps, key=lambda p: p.stat().st_mtime), output / "clock-c3.map")
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
    packages = [
        {"name": p["name"], "version": p["version"], "checksum": p.get("checksum")}
        for p in lock["package"]
        if p["name"].startswith(("esp-", "embassy-"))
    ]
    version = (
        subprocess.check_output([tool, "version"], text=True).strip().splitlines()[-1]
    )
    manifest = {
        "target": "esp32c3",
        "flash_bytes": 0x400000,
        "esptool": version,
        "esptool_image_api": image_api_version,
        "bootloader_source": provenance,
        "rustc": subprocess.check_output(["rustc", "--version"], text=True).strip(),
        "packages": packages,
        "artifacts": {},
    }
    for name in [
        "clock-c3",
        "bootloader.bin",
        "clock-c3.bin",
        "firmware.bin",
        "partitions.bin",
        "otadata.bin",
        "clock-c3.map",
    ]:
        path = elf if name == "clock-c3" else output / name
        manifest["artifacts"][name] = {
            "bytes": path.stat().st_size,
            "sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
        }
    (output / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    print(
        f"Packaged {len(image):,}-byte application and bootable firmware.bin in {output}"
    )
    print("No device was flashed.")
    return output


if __name__ == "__main__":
    build_image()
