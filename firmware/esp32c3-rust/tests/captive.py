#!/usr/bin/env python3
"""Exercise captive DNS and HTTP probes through the Linux setup-network harness."""
import http.client
import json
import os
from pathlib import Path
import socket
import struct
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]


def unused_port(kind):
    with socket.socket(socket.AF_INET, kind) as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def main():
    port = unused_port(socket.SOCK_STREAM)
    dns_port = unused_port(socket.SOCK_DGRAM)
    with tempfile.TemporaryDirectory(prefix="nixie-captive-") as temp:
        env = {
            **os.environ,
            "NIXIE_SETUP_AP": "1",
            "NIXIE_DNS_PORT": str(dns_port),
            "NIXIE_PORT": str(port),
            "NIXIE_CONFIG": str(Path(temp) / "settings.conf"),
            "NIXIE_WEATHER": "off",
        }
        with (Path(temp) / "server.log").open("w") as log:
            process = subprocess.Popen(
                [str(ROOT / "target/debug/clock-host")],
                cwd=ROOT,
                env=env,
                stdout=log,
                stderr=log,
            )

            def request(path, method="GET"):
                connection = http.client.HTTPConnection("127.0.0.1", port, timeout=3)
                connection.request(
                    method, path, headers={"Host": "connectivitycheck.gstatic.com"}
                )
                response = connection.getresponse()
                result = response.status, dict(response.getheaders()), response.read()
                connection.close()
                return result

            try:
                for _ in range(100):
                    try:
                        request("/")
                        break
                    except OSError:
                        time.sleep(0.03)
                else:
                    raise AssertionError("Setup harness did not start")
                for path in [
                    "/generate_204",
                    "/gen_204",
                    "/hotspot-detect.html",
                    "/connecttest.txt",
                    "/ncsi.txt",
                    "/vendor-probe",
                ]:
                    status, headers, body = request(path)
                    assert (
                        status == 302 and headers["Location"] == "http://192.168.4.1/"
                    ), (path, status, headers)
                    assert b"Open Nixie setup" in body
                status, headers, body = request("/generate_204", "HEAD")
                assert (
                    status == 302
                    and headers["Location"] == "http://192.168.4.1/"
                    and not body
                )
                for path, content_type in [
                    ("/", "text/html"),
                    ("/app.js", "application/javascript"),
                    ("/location.js", "application/javascript"),
                    ("/style.css", "text/css"),
                    ("/api/state", "application/json"),
                    ("/api/timezones", "application/json"),
                ]:
                    status, headers, body = request(path)
                    assert status == 200 and headers["Content-Type"].startswith(
                        content_type
                    ), (path, status, headers)
                    assert len(body) == int(headers["Content-Length"]) and body
                    assert "Location" not in headers
                assert request("/api/not-found")[0] == 404
                # A native HTML form works without executing any JavaScript.
                connection = http.client.HTTPConnection("127.0.0.1", port, timeout=3)
                connection.request(
                    "POST",
                    "/setup/wifi",
                    body="ssid=Test+WiFi&password=test-password",
                    headers={
                        "Host": "192.168.4.1",
                        "Origin": "http://192.168.4.1",
                        "Content-Type": "application/x-www-form-urlencoded",
                    },
                )
                response = connection.getresponse()
                body = response.read()
                assert response.status == 202
                assert b"test-password" not in body and b"Saving Wi-Fi settings" in body
                connection.close()
                for _ in range(100):
                    state = json.loads(request("/api/state")[2])
                    if state["version"] == 1:
                        break
                    time.sleep(0.02)
                else:
                    raise AssertionError("Native Wi-Fi form did not commit")
                with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as dns:
                    dns.settimeout(2)
                    for domain in [
                        "connectivitycheck.gstatic.com",
                        "clients3.google.com",
                        "captive.apple.com",
                        "www.msftconnecttest.com",
                        "nixie.test",
                    ]:
                        name = (
                            b"".join(
                                bytes([len(part)]) + part.encode()
                                for part in domain.split(".")
                            )
                            + b"\0"
                        )
                        for kind in (1, 28):
                            query = (
                                struct.pack("!HHHHHH", 0x1234, 0x0100, 1, 0, 0, 0)
                                + name
                                + struct.pack("!HH", kind, 1)
                            )
                            dns.sendto(query, ("127.0.0.1", dns_port))
                            answer, _ = dns.recvfrom(512)
                            (
                                transaction,
                                flags,
                                questions,
                                answers,
                                authority,
                                additional,
                            ) = struct.unpack_from("!HHHHHH", answer)
                            assert (
                                transaction,
                                flags,
                                questions,
                                authority,
                                additional,
                            ) == (0x1234, 0x8180, 1, 0, 0)
                            assert answers == (1 if kind == 1 else 0)
                            if kind == 1:
                                assert answer[-4:] == bytes([192, 168, 4, 1])
                print(
                    "Captive portal: wildcard A DNS, AAAA NODATA, Android/Apple/Windows HTTP redirects and HEAD; complete self-hosted assets/API responses passed."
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
