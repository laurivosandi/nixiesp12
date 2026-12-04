#!/usr/bin/env python3
"""Run a real Zephyr process and test API, persistence and concurrent scrapes."""
import concurrent.futures
import datetime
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
PORT = 8081
BASE = f"http://127.0.0.1:{PORT}"

def request(path, data=None, expected=200):
    req = urllib.request.Request(BASE + path, data=None if data is None else json.dumps(data).encode(),
                                 method="GET" if data is None else "PUT",
                                 headers={"Content-Type": "application/json"})
    try:
        response = urllib.request.urlopen(req, timeout=4)
    except urllib.error.HTTPError as exc:
        response = exc
    with response:
        body = response.read()
        assert response.status == expected, (path, response.status, body)
        return json.loads(body) if path.startswith("/api/") else body

def wait_for(predicate):
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        try:
            result = predicate()
            if result:
                return result
        except (OSError, urllib.error.URLError):
            pass
        time.sleep(.03)
    raise AssertionError("Timed out")

def start(config, log):
    p = subprocess.Popen([str(ROOT / "build/zephyr/zephyr.exe")], cwd=ROOT,
                         env={**os.environ, "NIXIE_CONFIG": str(config), "NIXIE_PORT": str(PORT)}, stdout=log, stderr=log)
    try:
        wait_for(lambda: request("/api/status"))
    except Exception:
        stop(p)
        log.seek(0)
        print(log.read())
        raise
    assert p.poll() is None, "Simulator exited"
    return p

def stop(p):
    p.terminate()
    try:
        p.wait(timeout=4)
    except subprocess.TimeoutExpired:
        p.kill()
        p.wait()

def main():
    # Do not accidentally test or terminate an already running user instance.
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", PORT))
    with tempfile.TemporaryDirectory(prefix="nixie-test-") as tmp:
        config = Path(tmp) / "settings.conf"
        with open(Path(tmp) / "server.log", "w+") as log:
            p = start(config, log)
            try:
                assert b'<title>Nixie</title>' in request("/")
                c = request("/api/config")
                assert c["hour_format"] == 24
                c.update(timezone="UTC0", night_start=22, night_end=6, blend_ms=200)
                accepted = request("/api/config", c, 202)
                wait_for(lambda: request("/api/status")["applied_version"] == accepted["version"])
                assert config.exists()
                invalid = {**c, "hour_format": 0}
                request("/api/config", invalid, 400)
                request("/api/config", {"mode": 1}, 400)
                assert request("/api/config") == c
                epoch = int(datetime.datetime(2026, 11, 6, 23, 59, 59,
                                              tzinfo=datetime.timezone.utc).timestamp())
                request("/api/simulation", {"epoch_seconds": epoch, "stale": False})
                s = wait_for(lambda: (s if (s := request("/api/status"))["digits"] == "235959" else None))
                assert s["dimmed"] and s["brightness"] == 15
                request("/api/simulation", {"epoch_seconds": 0, "stale": True})
                wait_for(lambda: request("/api/status")["digits"] == "      ")
                request("/api/simulation", {"epoch_seconds": 0, "stale": False})
                slow = socket.create_connection(("127.0.0.1", PORT))
                slow.sendall(b"GET / HTTP/1.1\r\nHost: localhost\r\nX-Slow: ")
                try:
                    before = request("/api/status")["frames"]
                    def scrape(_):
                        t = time.monotonic()
                        body = request("/metrics")
                        assert b"nixie_display_frames_total" in body, repr(body)
                        return time.monotonic() - t
                    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
                        latency = list(pool.map(scrape, range(200)))
                    assert request("/api/status")["frames"] > before
                    print(f"200 scrapes, 4 concurrent clients plus slow client: max {max(latency)*1000:.1f} ms")
                finally:
                    slow.close()
            finally:
                stop(p)
            p = start(config, log)
            try:
                assert request("/api/config") == c
                assert not request("/api/status")["fixed_time"]
            finally:
                stop(p)
    print("HTTP, validation, simulation, concurrent metrics and restart persistence passed.")

if __name__ == "__main__":
    main()
