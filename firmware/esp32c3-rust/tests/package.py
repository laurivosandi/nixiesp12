#!/usr/bin/env python3
"""Verify real esptool images, partition bytes and pinned bootloader integrity."""
import hashlib
import importlib.util
import json
from pathlib import Path
import struct
import unittest
from esptool.bin_image import LoadFirmwareImage

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location(
    "nixie_package", ROOT / "tools/package.py"
)
package = importlib.util.module_from_spec(spec)
spec.loader.exec_module(package)


class PackageTests(unittest.TestCase):
    def test_partition_checksum_and_layout(self):
        table = package.partition_table()
        self.assertEqual(len(table), 0xC00)
        self.assertEqual(table[128:144], b"\xeb\xeb" + b"\xff" * 14)
        self.assertEqual(table[144:160], hashlib.md5(table[:128]).digest())
        self.assertEqual(
            struct.unpack_from("<HBBII", table), (0x50AA, 1, 0, 0xE000, 0x2000)
        )
        self.assertEqual(
            struct.unpack_from("<HBBII", table, 32),
            (0x50AA, 0, 0x10, 0x10000, 0x1F0000),
        )

    def test_tampered_bootloader_is_rejected(self):
        path, metadata = package.bootloader()
        raw = bytearray(path.read_bytes())
        raw[100] ^= 1
        with self.assertRaisesRegex(ValueError, "checksum mismatch"):
            package.verify_bootloader(bytes(raw), metadata)

    def test_esptool_images_and_merged_offsets(self):
        output = package.DEFAULT_ELF.parent
        if not (output / "manifest.json").exists():
            self.skipTest("Run make image first")
        source = LoadFirmwareImage("esp32c3", str(package.bootloader()[0]))
        boot = LoadFirmwareImage("esp32c3", str(output / "bootloader.bin"))
        self.assertEqual((boot.flash_mode, boot.flash_size_freq), (2, 0x20))
        self.assertEqual(source.entrypoint, boot.entrypoint)
        self.assertEqual(
            [(s.addr, s.data) for s in source.segments],
            [(s.addr, s.data) for s in boot.segments],
        )
        for name in ["bootloader.bin", "clock-c3.bin"]:
            data = (output / name).read_bytes()
            self.assertEqual(data[23], 1, "Image must have a validation digest")
            self.assertEqual(hashlib.sha256(data[:-32]).digest(), data[-32:])
        merged = (output / "firmware.bin").read_bytes()
        boot_bytes = (output / "bootloader.bin").read_bytes()
        table = (output / "partitions.bin").read_bytes()
        app = (output / "clock-c3.bin").read_bytes()
        self.assertEqual(merged[: len(boot_bytes)], boot_bytes)
        self.assertEqual(merged[0x8000 : 0x8000 + len(table)], table)
        self.assertEqual(merged[0x10000:], app)
        self.assertLessEqual(len(app), 0x1F0000)
        self.assertLessEqual(len(merged), 0x200000)
        self.assertEqual(merged[0xE000:0x10000], b"\xff" * 8192)
        self.assertEqual(
            struct.unpack_from("<HBBII", table, 64),
            (0x50AA, 0, 0x11, 0x200000, 0x1F0000),
        )
        self.assertEqual(
            struct.unpack_from("<HBBII", table, 96), (0x50AA, 1, 6, 0x3F0000, 8192)
        )
        descriptor_sha = app[0xB0:0xD0]
        self.assertEqual(
            descriptor_sha, hashlib.sha256(package.DEFAULT_ELF.read_bytes()).digest()
        )
        manifest = json.loads((output / "manifest.json").read_text())
        self.assertIn("esptool", manifest)
        self.assertNotIn("espflash", manifest)
        for name, metadata in manifest["artifacts"].items():
            data = (output / name).read_bytes()
            self.assertEqual(hashlib.sha256(data).hexdigest(), metadata["sha256"])


if __name__ == "__main__":
    unittest.main()
