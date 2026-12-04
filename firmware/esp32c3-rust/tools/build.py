#!/usr/bin/env python3
"""Build the C3 with a private OTA token; retain that token for subsequent updates."""
import os
from pathlib import Path
import secrets
import subprocess

ROOT = Path(__file__).resolve().parents[1]
TOKEN_FILE = ROOT / ".ota-token"


def token(create=False):
    value = os.environ.get("NIXIE_OTA_TOKEN")
    if value is None:
        if not TOKEN_FILE.exists():
            if not create:
                raise SystemExit(
                    "OTA token missing: set NIXIE_OTA_TOKEN or copy the device OTA token file"
                )
            descriptor = os.open(
                TOKEN_FILE, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600
            )
            with os.fdopen(descriptor, "w") as stream:
                stream.write(secrets.token_hex(24) + "\n")
            print(
                "Created private OTA token in .ota-token; keep it for future updates.",
                flush=True,
            )
        value = TOKEN_FILE.read_text().strip()
    if (
        not 16 <= len(value) <= 64
        or not value.isascii()
        or any(c.isspace() for c in value)
    ):
        raise SystemExit("OTA token must be 16..64 non-whitespace ASCII characters")
    return value


if __name__ == "__main__":
    subprocess.run(
        [
            "cargo",
            "build",
            "--locked",
            "-p",
            "clock-c3",
            "--release",
            "--target",
            "riscv32imc-unknown-none-elf",
        ],
        cwd=ROOT,
        env={**os.environ, "NIXIE_OTA_TOKEN": token(create=True)},
        check=True,
    )
