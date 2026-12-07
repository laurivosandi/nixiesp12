#!/usr/bin/env python3
"""Upload a clock-c3.bin application over HTTP; the device verifies flash before reboot."""
import argparse
import json
from pathlib import Path
import urllib.error
import time
import urllib.request
from build import token as read_token


# Never forward the bearer token through redirects to another endpoint/host.
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("url", help="Clock address, e.g. http://192.168.1.50")
    parser.add_argument(
        "image",
        nargs="?",
        type=Path,
        default=Path(__file__).resolve().parents[1]
        / "target/riscv32imc-unknown-none-elf/release/clock-c3.bin",
    )
    args = parser.parse_args()
    token = read_token()
    if not 16 <= len(token) <= 64:
        parser.error(
            "Set NIXIE_OTA_TOKEN to the token compiled into the device (16..64 characters)"
        )
    image = args.image.read_bytes()
    if (
        len(image) < 288
        or image[0] != 0xE9
        or image[12:14] != b"\x05\x00"
        or image[23] != 1
        or image[32:36] != b"\x32\x54\xcd\xab"
    ):
        parser.error("Expected clock-c3.bin, not merged firmware.bin")
    base = args.url.rstrip("/")
    opener = urllib.request.build_opener(NoRedirect)

    def request(path, data, offset=None):
        headers = {
            "Authorization": f"Bearer {token}",
            "Content-Type": (
                "application/json" if offset is None else "application/octet-stream"
            ),
        }
        if offset is None:
            data = json.dumps(data).encode()
        else:
            headers["X-OTA-Offset"] = str(offset)
        req = urllib.request.Request(
            base + path, data=data, headers=headers, method="PUT"
        )
        # The clock serves a few connections at a time; a browser tab can hold them all.
        # A refused connection never reached the clock, so retrying it is safe.
        for attempt in range(20):
            try:
                with opener.open(req, timeout=30) as response:
                    return json.load(response)
            except urllib.error.URLError as error:
                if not isinstance(error.reason, ConnectionRefusedError) or attempt == 19:
                    raise
                time.sleep(0.25)

    def status():
        req = urllib.request.Request(
            base + "/api/ota/status", headers={"Authorization": f"Bearer {token}"}
        )
        with opener.open(req, timeout=10) as response:
            return json.load(response)

    def resume_offset():
        """Where an unfinished upload of this image stands on the clock, else None.

        Only the size is compared: the clock checks the whole image's SHA-256 at the end,
        so resuming another image of the same size fails there instead of installing it.
        """
        state = status()
        if state.get("active") and state.get("size") == len(image):
            return state["received"]
        return None

    try:
        try:
            request(
                "/api/ota/start",
                {"size": len(image), "image_sha256": image[-32:].hex()},
            )
            offset = 0
        except urllib.error.HTTPError as error:
            offset = resume_offset()
            if error.code != 400 or offset is None:
                raise
            print(f"Resuming an unfinished upload at {offset * 100 // len(image)}%")
        # A dropped connection (weak signal, a reset) resumes where the clock got to.
        failures = 0
        while offset < len(image):
            try:
                request("/api/ota/chunk", image[offset : offset + 2048], offset)
            except (OSError, ValueError) as error:
                if isinstance(error, urllib.error.HTTPError) and error.code != 400:
                    raise
                failures += 1
                if failures > 10:
                    raise
                time.sleep(min(2 * failures, 10))
                resumed = resume_offset()
                if resumed is None:
                    raise
                print(f"Connection dropped ({error}); resuming at {resumed * 100 // len(image)}%")
                offset = resumed
                continue
            offset += 2048
            if offset % (128 * 1024) == 0:
                print(f"{offset * 100 // len(image)}%", flush=True)
        request("/api/ota/finish", {})
        print("100% — image verified; reboot requested.")
    except (OSError, ValueError) as error:
        if isinstance(error, urllib.error.HTTPError):
            print(error.read().decode(errors="replace"))
        raise SystemExit(f"Update failed: {error}") from error


if __name__ == "__main__":
    main()
