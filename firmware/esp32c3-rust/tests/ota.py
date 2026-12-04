#!/usr/bin/env python3
"""Exercise the shared OTA protocol with a real C3 image, plus remote/serial log parity."""
import http.client
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time
import urllib.error
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
TOKEN = "local-test-token-not-for-deployment"


def main():
    image = (
        ROOT / "target/riscv32imc-unknown-none-elf/release/clock-c3.bin"
    ).read_bytes()
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    base = f"http://127.0.0.1:{port}"
    with tempfile.TemporaryDirectory(prefix="nixie-ota-") as temp:
        temp = Path(temp)
        env = {
            **os.environ,
            "NIXIE_PORT": str(port),
            "NIXIE_CONFIG": str(temp / "settings.conf"),
            "NIXIE_WEATHER": "off",
            "NIXIE_OTA_TOKEN": TOKEN,
        }
        with (temp / "serial.log").open("w+") as serial:
            process = subprocess.Popen(
                [str(ROOT / "target/debug/clock-host")],
                cwd=ROOT,
                env=env,
                stdout=serial,
                stderr=serial,
            )

            def request(path, data=None, expected=200, token=TOKEN, offset=None):
                headers = {"Authorization": f"Bearer {token}"}
                if data is not None:
                    headers["Content-Type"] = (
                        "application/json"
                        if offset is None
                        else "application/octet-stream"
                    )
                    if offset is None:
                        data = json.dumps(data).encode()
                    else:
                        headers["X-OTA-Offset"] = str(offset)
                req = urllib.request.Request(
                    base + path,
                    data=data,
                    method="GET" if data is None else "PUT",
                    headers=headers,
                )
                try:
                    response = urllib.request.urlopen(req, timeout=10)
                except urllib.error.HTTPError as error:
                    response = error
                with response:
                    body = response.read()
                    assert response.status == expected, (path, response.status, body)
                    return json.loads(body)

            try:
                for _ in range(100):
                    try:
                        initial = request("/api/config")
                        break
                    except OSError:
                        time.sleep(0.03)
                else:
                    raise AssertionError("Server did not start")
                manifest = {"size": len(image), "image_sha256": image[-32:].hex()}
                request("/api/ota/start", manifest, 401, token="bad-token")
                request("/api/ota/start", {**manifest, "size": 0x200000}, 400)
                request("/api/ota/start", manifest)
                request("/api/ota/chunk", image[:2048], 400, offset=2048)
                request("/api/ota/chunk", image[:2048], offset=0)
                request("/api/ota/finish", {}, 400)
                assert not request("/api/ota/status")["ready"]
                request("/api/ota/cancel", {})
                # Corrupt flash contents in transit while retaining the genuine image digest.
                bad = bytearray(image)
                bad[1000] ^= 1
                request("/api/ota/start", manifest)
                for offset in range(0, len(bad), 2048):
                    request(
                        "/api/ota/chunk",
                        bytes(bad[offset : offset + 2048]),
                        offset=offset,
                    )
                rejected = request("/api/ota/finish", {}, 400)
                assert "digest" in rejected["error"]
                assert not request("/api/ota/status")["ready"]
                # Use the actual deployment CLI for the successful upload.
                subprocess.run(
                    ["python3", str(ROOT / "tools/ota.py"), base],
                    env=env,
                    cwd=ROOT,
                    check=True,
                    stdout=subprocess.PIPE,
                )
                assert request("/api/ota/status")["ready"]
                assert request("/api/config") == initial
                report = request("/api/debug")
                assert (
                    report["platform"] == "linux" and report["build"] and report["logs"]
                )
                serial.flush()
                serial.seek(0)
                lines = serial.read()
                for entry in report["logs"]:
                    assert entry["message"] in lines, entry
                assert TOKEN not in json.dumps(report) and TOKEN not in lines
                connection = http.client.HTTPConnection("127.0.0.1", port, timeout=3)
                connection.request("GET", "/api/debug/events")
                response = connection.getresponse()
                assert response.status == 200
                assert response.readline() == b"event: debug\n"
                streamed = json.loads(response.readline().removeprefix(b"data: "))
                assert streamed["build"] == report["build"] and streamed["logs"]
                connection.close()
                request("/api/reboot", {}, 401, token="wrong")
                print(
                    f"OTA: real {len(image):,}-byte image verified; corruption, incomplete uploads, offsets and auth rejected; settings preserved; SSE diagnostics match serial logs."
                )
            finally:
                process.terminate()
                try:
                    process.wait(timeout=4)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()


if __name__ == "__main__":
    main()
