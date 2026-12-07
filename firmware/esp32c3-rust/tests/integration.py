#!/usr/bin/env python3
"""Exercise the actual Linux binary and the shared production HTTP/SSE handlers."""
import concurrent.futures
import datetime
import http.client
import gzip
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
BINARY = ROOT / "target/debug/clock-host"


def main():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    base = f"http://127.0.0.1:{port}"

    def request(path, data=None, expected=200):
        req = urllib.request.Request(
            base + path,
            data=None if data is None else json.dumps(data).encode(),
            method="GET" if data is None else "PUT",
            headers={"Content-Type": "application/json"},
        )
        try:
            response = urllib.request.urlopen(req, timeout=4)
        except urllib.error.HTTPError as error:
            response = error
        with response:
            body = response.read()
            if response.headers.get("Content-Encoding") == "gzip":
                body = gzip.decompress(body)
            assert response.status == expected, (response.status, body)
            return json.loads(body) if path.startswith("/api/") else body

    def wait(predicate):
        end = time.monotonic() + 6
        while time.monotonic() < end:
            try:
                value = predicate()
                if value:
                    return value
            except (OSError, urllib.error.URLError):
                pass
            time.sleep(0.03)
        raise AssertionError("Timed out")

    def stop(p):
        p.terminate()
        try:
            p.wait(timeout=4)
        except subprocess.TimeoutExpired:
            p.kill()
            p.wait()

    with tempfile.TemporaryDirectory(prefix="nixie-rust-") as temp:
        temp = Path(temp)
        epoch = int(time.time())
        fixture = temp / "weather.json"
        fixture.write_text(
            json.dumps(
                {
                    "current": {"temperature_2m": -2.4, "time": epoch},
                    "current_units": {"temperature_2m": "°C", "time": "unixtime"},
                }
            )
        )
        env = {
            **os.environ,
            "NIXIE_CONFIG": str(temp / "settings.conf"),
            "NIXIE_PORT": str(port),
            "NIXIE_WEATHER_FIXTURE": str(fixture),
            "NIXIE_RECORD": str(temp / "frames.jsonl"),
        }
        with (temp / "server.log").open("w+") as log:
            p = subprocess.Popen([BINARY], env=env, cwd=ROOT, stdout=log, stderr=log)
            streams = []
            try:
                state = wait(lambda: request("/api/state"))
                assert state["simulation"]
                assert b"<title>Nixie</title>" in request("/")
                assert b"EventSource" in request("/app.js")
                state = wait(
                    lambda: (s if (s := request("/api/state"))["readings"] else None)
                )
                assert state["readings"][0]["value_centi"] == -240
                c = state["config"]
                c["timezone"] = "UTC0"
                c["rotations"] = [
                    {
                        "source": "outdoor",
                        "format": "number",
                        "seconds": 5,
                        "enabled": True,
                    }
                ]
                accepted = request("/api/config", c, 202)
                wait(lambda: request("/api/state")["version"] == accepted["version"])
                s = wait(
                    lambda: (
                        s
                        if (s := request("/api/state"))["display"]["frame"]["source"]
                        == "outdoor"
                        else None
                    )
                )
                assert s["display"]["frame"]["digits"] == "   24 "
                assert s["display"]["frame"]["negative"]
                assert s["display"]["frame"]["colons"] == 6
                request("/api/config", {**c, "hour_format": 0}, 400)
                request("/api/config", {"hour_format": 24}, 400)
                assert request("/api/config") == c
                # Two streams are allowed; a third must leave room for other endpoints.
                for _ in range(2):
                    connection = http.client.HTTPConnection(
                        "127.0.0.1", port, timeout=3
                    )
                    connection.request("GET", "/api/events")
                    response = connection.getresponse()
                    assert response.status == 200
                    assert response.readline().startswith(b"id: ")
                    assert response.readline() == b"event: state\n"
                    payload = response.readline()
                    assert (
                        json.loads(payload.removeprefix(b"data: "))["version"]
                        == accepted["version"]
                    )
                    streams.append((connection, response))
                request("/api/events", expected=503)
                idle = socket.create_connection(("127.0.0.1", port))
                idle.settimeout(5)
                slow = socket.create_connection(("127.0.0.1", port))
                slow.settimeout(5)
                slow.sendall(b"GET / HTTP/1.1\r\nHost: localhost\r\nX-Slow: ")
                before = request("/api/state")["ticks"]

                def scrape(_):
                    begin = time.monotonic()
                    assert b'nixie_task_wakeups_total{task="application"}' in request("/metrics")
                    return time.monotonic() - begin

                with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
                    times = list(pool.map(scrape, range(200)))
                assert request("/api/state")["ticks"] > before
                # Idle preconnects and abandoned partial requests close without a queued 400.
                assert idle.recv(1) == b""
                assert slow.recv(1) == b""
                idle.close()
                slow.close()
                print(
                    f"200 scrapes + 2 SSE streams + slow request: max {max(times)*1000:.1f} ms"
                )
                assert b"nixie_weather_temperature_celsius -2.40" in request("/metrics")
                c["rotations"] = [
                    {"source": "time", "format": "time", "seconds": 10, "enabled": True}
                ]
                accepted = request("/api/config", c, 202)
                wait(lambda: request("/api/state")["version"] == accepted["version"])
                frozen = int(
                    datetime.datetime(
                        2026, 11, 6, 23, 59, 59, tzinfo=datetime.timezone.utc
                    ).timestamp()
                )
                request("/api/simulation", {"epoch_seconds": frozen, "stale": False})
                wait(
                    lambda: request("/api/state")["display"]["frame"]["digits"]
                    == "235959"
                )
                request(
                    "/api/simulation", {"epoch_seconds": frozen + 1, "stale": False}
                )
                wait(
                    lambda: request("/api/state")["display"]["frame"]["digits"]
                    == "000000"
                )
                request(
                    "/api/wifi", {"ssid": "example", "password": "example-pass"}, 202
                )
                wait(lambda: not request("/api/state")["save_pending"])
                assert "example-pass" not in json.dumps(request("/api/state"))
                assert "example-pass" not in json.dumps(request("/api/config"))
                assert (temp / "frames.jsonl").stat().st_size > 0
                for line in (temp / "frames.jsonl").read_text().splitlines():
                    plan = json.loads(line)
                    phases = plan["phases"][: plan["len"]]
                    assert phases[-1]["until_us"] == 9216
            finally:
                for connection, response in streams:
                    response.close()
                    connection.close()
                stop(p)
            p = subprocess.Popen([BINARY], env=env, cwd=ROOT, stdout=log, stderr=log)
            try:
                state = wait(lambda: request("/api/state"))
                assert state["config"] == c
                assert not state["display"]["fixed_time"]
            finally:
                stop(p)
    print(
        "Shared UI, weather, signed rotations, SSE bounds, configuration, traces and restart persistence passed."
    )


if __name__ == "__main__":
    main()
