#!/usr/bin/env python3
"""Check the real shared UI in headless Chrome, without modifying the interactive server."""
import asyncio
import base64
import json
import os
from urllib.parse import urlparse, parse_qs
from pathlib import Path
import socket
import subprocess
import tempfile
import time
import urllib.request
import websockets

ROOT = Path(__file__).resolve().parents[1]


async def main():
    with tempfile.TemporaryDirectory(prefix="nixie-browser-", ignore_cleanup_errors=True) as temp:
        temp = Path(temp)
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            port = s.getsockname()[1]
        fixture = temp / "weather.json"
        fixture.write_text(
            json.dumps(
                {
                    "current": {"temperature_2m": -2.4, "time": int(time.time())},
                    "current_units": {"temperature_2m": "°C", "time": "unixtime"},
                }
            )
        )
        env = {
            **os.environ,
            "NIXIE_CONFIG": str(temp / "settings.conf"),
            "NIXIE_PORT": str(port),
            "NIXIE_WEATHER_FIXTURE": str(fixture),
            "NIXIE_OTA_TOKEN": "browser-test-token-not-for-production",
        }
        with (temp / "server.log").open("w") as log, (temp / "chrome.log").open(
            "w"
        ) as chrome_log:
            server = subprocess.Popen(
                [str(ROOT / "target/debug/clock-host")],
                cwd=ROOT,
                env=env,
                stdout=log,
                stderr=log,
            )
            chrome = subprocess.Popen(
                [
                    "google-chrome",
                    "--headless",
                    "--no-sandbox",
                    "--disable-gpu",
                    "--disable-dev-shm-usage",
                    "--disable-background-networking",
                    f"--user-data-dir={temp}/chrome",
                    "--remote-debugging-port=0",
                    "about:blank",
                ],
                stdout=chrome_log,
                stderr=chrome_log,
            )
            try:
                active = temp / "chrome/DevToolsActivePort"
                for _ in range(100):
                    if active.exists():
                        break
                    await asyncio.sleep(0.1)
                debug_port = active.read_text().splitlines()[0]
                req = urllib.request.Request(
                    f"http://127.0.0.1:{debug_port}/json/new?http://127.0.0.1:{port}",
                    method="PUT",
                )
                target = json.load(urllib.request.urlopen(req))
                async with websockets.connect(
                    target["webSocketDebuggerUrl"], max_size=10_000_000
                ) as ws:
                    seq = 0
                    errors = []
                    requests = []
                    tile_requests = []
                    searches = []
                    timezone_requests = []
                    writes = []

                    async def call(method, params=None):
                        nonlocal seq
                        seq += 1
                        current = seq
                        await ws.send(
                            json.dumps(
                                {
                                    "id": current,
                                    "method": method,
                                    "params": params or {},
                                }
                            )
                        )
                        while True:
                            message = json.loads(await ws.recv())
                            if message.get("method") == "Fetch.requestPaused":
                                details = message["params"]
                                url = details["request"]["url"]
                                if url.endswith("/app.js"):
                                    content = b""
                                    content_type = "application/javascript"
                                elif url.endswith("/location.js"):
                                    content = b'window.LocationPicker=class {constructor(){throw new Error("map initialization failed")}};'
                                    content_type = "application/javascript"
                                elif url.endswith("/api/timezones"):
                                    content = b'{"error":"timezone list unavailable"}'
                                    content_type = "application/json"
                                elif "tile.openstreetmap.org" in url:
                                    tile_requests.append(url)
                                    content = base64.b64decode(
                                        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
                                    )
                                    content_type = "image/png"
                                elif "api.open-meteo.com/v1/forecast" in url:
                                    timezone_requests.append(url)
                                    content = json.dumps(
                                        {"timezone": "Europe/Berlin"}
                                    ).encode()
                                    content_type = "application/json"
                                else:
                                    searches.append(url)
                                    content = json.dumps(
                                        {
                                            "results": [
                                                {
                                                    "name": "Berlin",
                                                    "admin1": "Berlin",
                                                    "country": "Germany",
                                                    "latitude": 52.52,
                                                    "longitude": 13.405,
                                                    "timezone": "Europe/Berlin",
                                                }
                                            ]
                                        }
                                    ).encode()
                                    content_type = "application/json"
                                seq += 1
                                await ws.send(
                                    json.dumps(
                                        {
                                            "id": seq,
                                            "method": "Fetch.fulfillRequest",
                                            "params": {
                                                "requestId": details["requestId"],
                                                "responseCode": (
                                                    503
                                                    if url.endswith(
                                                        ("/api/timezones", "/app.js")
                                                    )
                                                    else 200
                                                ),
                                                "responseHeaders": [
                                                    {
                                                        "name": "Content-Type",
                                                        "value": content_type,
                                                    },
                                                    {
                                                        "name": "Access-Control-Allow-Origin",
                                                        "value": "*",
                                                    },
                                                ],
                                                "body": base64.b64encode(
                                                    content
                                                ).decode(),
                                            },
                                        }
                                    )
                                )
                            if message.get("method") == "Runtime.exceptionThrown":
                                errors.append(message)
                            if message.get("method") == "Network.requestWillBeSent":
                                request = message["params"]["request"]
                                requests.append(request["url"])
                                if request["method"] == "PUT" and request[
                                    "url"
                                ].endswith("/api/config"):
                                    writes.append(request)
                            if message.get("id") == current:
                                assert "error" not in message, message
                                return message.get("result", {})

                    async def evaluate(expression):
                        result = await call(
                            "Runtime.evaluate",
                            {
                                "expression": expression,
                                "returnByValue": True,
                                "awaitPromise": True,
                            },
                        )
                        assert "exceptionDetails" not in result, result
                        return result["result"].get("value")

                    async def wait(expression):
                        for _ in range(100):
                            if await evaluate(expression):
                                return
                            await asyncio.sleep(0.1)
                        status = await evaluate(
                            "document.getElementById('save-message').textContent"
                        )
                        raise AssertionError(f"{expression} (save message: {status!r})")

                    await call(
                        "Page.addScriptToEvaluateOnNewDocument",
                        {
                            "source": "window.structuredClone=undefined;window.ResizeObserver=undefined;"
                        },
                    )
                    await call("Runtime.enable")
                    await call("Network.enable")
                    await call("Page.enable")
                    # No automated requests to public map/search services: deterministic fixtures.
                    await call(
                        "Fetch.enable",
                        {
                            "patterns": [
                                {"urlPattern": "https://tile.openstreetmap.org/*"},
                                {
                                    "urlPattern": "https://geocoding-api.open-meteo.com/*"
                                },
                                {
                                    "urlPattern": "https://api.open-meteo.com/v1/forecast*"
                                },
                            ]
                        },
                    )
                    await call("Page.navigate", {"url": f"http://127.0.0.1:{port}"})
                    await wait(
                        "document.getElementById('connection')?.textContent==='Connected'"
                    )
                    await wait(
                        "document.getElementById('weather-status').textContent.includes('-2.4 °C')"
                    )
                    assert (
                        not tile_requests and not searches
                    ), "Nothing may be fetched from outside the clock"
                    # Settings live in the menu; the landing page is the clock.
                    assert await evaluate("document.getElementById('menu').hidden")
                    await evaluate("document.getElementById('menu-button').click();true")
                    assert await evaluate(
                        "!document.getElementById('menu').hidden&&document.getElementById('menu-button').getAttribute('aria-expanded')==='true'"
                    )
                    assert await evaluate(
                        "document.getElementById('timezones').options.length>500"
                    )
                    assert await evaluate(
                        "document.getElementById('wifi-panel').hidden===false&&document.getElementById('location-picker').open"
                    )
                    await evaluate(
                        "document.getElementById('wifi-panel').open=true;true"
                    )
                    await wait(
                        "document.querySelectorAll('#wifi-network .wifi-row').length===2&&document.querySelector('#wifi-network .wifi-bars')!==null"
                    )
                    await evaluate(
                        "document.querySelector('#wifi-network .wifi-row[data-ssid=\"Home Wi-Fi\"]').click();document.getElementById('wifi-password').value='scan-test-password';document.querySelector('#wifi-settings button[type=submit]').click();true"
                    )
                    await wait(
                        "document.getElementById('wifi-message').textContent.includes('Wi-Fi saved')"
                    )
                    assert await evaluate(
                        "document.getElementById('wifi-ssid').value==='Home Wi-Fi'&&!document.getElementById('wifi-manual').open"
                    )
                    # Rapid slider edits coalesce to one persisted update, with immediate visual feedback.
                    before = len(writes)
                    visual = await evaluate(
                        "(async()=>{const slider=document.getElementById('brightness');for(const value of [61,72,83]){slider.value=value;slider.dispatchEvent(new Event('input',{bubbles:true}));await new Promise(r=>setTimeout(r,40));}return document.getElementById('halo-0').style.opacity;})()"
                    )
                    assert abs(float(visual) - 0.83) < 0.001, visual
                    assert (
                        len(writes) == before
                    ), "Autosave ran before the debounce elapsed"
                    await wait(
                        "document.getElementById('save-message').textContent==='Saved'&&state.config.brightness===83"
                    )
                    assert len(writes) == before + 1

                    await evaluate(
                        "document.getElementById('location-picker').open=true;document.getElementById('location-query').value='Berlin';true"
                    )
                    await wait(
                        "locationPicker!==null&&locationPicker.outlines!==null&&locationPicker.places!==null"
                    )
                    assert await evaluate(
                        "[[59.3,24.4],[52.52,13.405],[-33.86,151.2],[0,-179.9]].every(([lat,lon])=>{const p=locationPicker.project(lat,lon),c=locationPicker.unproject(p.x,p.y);return Math.abs(c.lat-lat)<1e-7&&Math.abs(c.lon-lon)<1e-7})"
                    )
                    assert not tile_requests and not searches
                    # Dots for the larger places are drawn and can be tapped.
                    assert await evaluate("locationPicker.dots.length>50")
                    await evaluate(
                        "document.getElementById('location-search').click();true"
                    )
                    # Offline: the clock's own place list, nothing sent to a geocoder.
                    await wait(
                        "document.querySelector('#location-results button')?.textContent==='Berlin, Germany'"
                    )
                    assert not searches
                    await evaluate(
                        "document.querySelector('#location-results button').click();true"
                    )
                    assert await evaluate(
                        "Number(document.getElementById('latitude').value)===52.52&&Number(document.getElementById('longitude').value)===13.41&&document.getElementById('timezone').value==='Europe/Berlin'"
                    )
                    # Accents and case are ignored.
                    await evaluate(
                        "document.getElementById('location-query').value='parnu';document.getElementById('location-search').click();true"
                    )
                    await wait(
                        "document.querySelector('#location-results button')?.textContent==='Pärnu, Estonia'"
                    )
                    await evaluate(
                        "document.getElementById('location-results').replaceChildren();document.getElementById('location-query').value='Berlin';true"
                    )
                    await evaluate(
                        "document.getElementById('location-map').scrollIntoView({block:'center'});true"
                    )
                    position = await evaluate(
                        "(()=>{const r=document.getElementById('location-map').getBoundingClientRect();return {x:r.left+r.width*.55,y:r.top+r.height*.5}})()"
                    )
                    await call(
                        "Input.dispatchMouseEvent",
                        {
                            "type": "mousePressed",
                            "button": "left",
                            "clickCount": 1,
                            **position,
                        },
                    )
                    await call(
                        "Input.dispatchMouseEvent",
                        {
                            "type": "mouseReleased",
                            "button": "left",
                            "clickCount": 1,
                            **position,
                        },
                    )
                    assert await evaluate(
                        "Number(document.getElementById('longitude').value)>13.41"
                    )
                    await evaluate(
                        "window.mapTestLongitude=Number(document.getElementById('longitude').value);true"
                    )
                    await evaluate(
                        "for(const slider of [...document.querySelectorAll('.rotation-seconds')].slice(0,2)){slider.value=0;slider.dispatchEvent(new Event('input',{bubbles:true}));}document.getElementById('dst').value='on';document.getElementById('dst').dispatchEvent(new Event('input',{bubbles:true}));true"
                    )
                    await wait(
                        "document.getElementById('save-message').textContent==='Saved'"
                    )
                    await wait(
                        "document.getElementById('clock').getAttribute('aria-label').startsWith('outdoor')"
                    )
                    assert await evaluate(
                        "Math.abs(state.config.weather.longitude-window.mapTestLongitude)<.0001&&state.config.timezone==='Europe/Berlin'&&state.config.dst==='on'&&state.config.timezone_from_location"
                    )
                    # The nearest listed place gave the timezone; no lookup was needed.
                    assert not timezone_requests
                    assert await evaluate(
                        "state.config.rotations.map(r=>`${r.source}:${r.seconds}:${r.enabled}`).join(',')==='time:10:false,date:3:false,outdoor:5:true,humidity:5:false'"
                    )
                    assert await evaluate(
                        "document.querySelector('.rotation-row output').textContent==='Never'"
                    )
                    await evaluate(
                        "document.getElementById('timezone').value='Asia/Tokyo';document.getElementById('timezone').dispatchEvent(new Event('input',{bubbles:true}));true"
                    )
                    await wait(
                        "state.config.timezone==='Asia/Tokyo'&&!state.config.timezone_from_location&&document.getElementById('save-message').textContent==='Saved'"
                    )
                    await evaluate(
                        "document.getElementById('dst').value='off';document.getElementById('dst').dispatchEvent(new Event('input',{bubbles:true}));true"
                    )
                    await wait(
                        "state.config.dst==='off'&&document.getElementById('save-message').textContent==='Saved'"
                    )
                    # Repeated explicit search uses the page's result cache.
                    await evaluate(
                        "document.getElementById('location-search').click();true"
                    )
                    await wait(
                        "document.querySelector('#location-results button')?.textContent==='Berlin, Germany'"
                    )
                    assert not searches
                    await evaluate(
                        "document.getElementById('location-results').replaceChildren();window.scrollTo(0,0);true"
                    )
                    for label, width, height in [
                        ("desktop", 1440, 1000),
                        ("mobile", 390, 844),
                    ]:
                        await call(
                            "Emulation.setDeviceMetricsOverride",
                            {
                                "width": width,
                                "height": height,
                                "deviceScaleFactor": 1,
                                "mobile": width < 500,
                            },
                        )
                        await asyncio.sleep(0.3)
                        assert await evaluate(
                            "document.documentElement.scrollWidth<=innerWidth"
                        ), f"{label}: horizontal overflow"
                        image = await call(
                            "Page.captureScreenshot",
                            {"format": "png", "captureBeyondViewport": True},
                        )
                        (ROOT / f"target/preview-{label}.png").write_bytes(
                            base64.b64decode(image["data"])
                        )
                    assert not errors, errors
                    assert not any("/api/status" in url for url in requests), requests
                    assert sum("/api/events" in url for url in requests) == 1, requests
                    # A map initializer failure and unavailable timezone endpoint cannot block Wi-Fi or the clock.
                    await call(
                        "Fetch.enable",
                        {
                            "patterns": [
                                {"urlPattern": "*/location.js"},
                                {"urlPattern": "*/api/timezones"},
                            ]
                        },
                    )
                    await call("Page.navigate", {"url": f"http://127.0.0.1:{port}"})
                    await wait(
                        "document.getElementById('connection')?.textContent==='Connected'"
                    )
                    await wait(
                        "document.getElementById('timezone-status').textContent.includes('unavailable')"
                    )
                    # The map loads with the settings; here its script fails.
                    await evaluate(
                        "document.getElementById('menu-button').click();true"
                    )
                    await wait(
                        "document.getElementById('location-status').textContent.includes('Map unavailable')"
                    )
                    await evaluate(
                        "document.getElementById('wifi-panel').open=true;document.getElementById('wifi-manual').open=true;document.getElementById('wifi-ssid').value='Browser Test WiFi';document.getElementById('wifi-password').value='browser-test-password';document.querySelector('#wifi-settings button[type=submit]').click();true"
                    )
                    await wait(
                        "document.getElementById('wifi-message').textContent.includes('Wi-Fi saved')"
                    )
                    assert await evaluate(
                        "document.getElementById('wifi-password').value===''&&document.getElementById('connection').textContent==='Connected'"
                    )
                    assert not errors, errors
                    await call(
                        "Page.navigate", {"url": f"http://127.0.0.1:{port}/device"}
                    )
                    await wait(
                        "document.getElementById('debug-health')?.textContent.includes('linux')"
                    )
                    await wait(
                        "document.getElementById('update-hint').textContent.includes('clock-c3.bin')"
                    )
                    assert await evaluate(
                        "document.getElementById('debug-logs').textContent.includes('Nixie Rust')"
                    )
                    await evaluate(
                        "document.getElementById('debug-watch').click();true"
                    )
                    await wait("watchSource?.readyState===EventSource.OPEN")
                    await evaluate(
                        "document.getElementById('update-token').value='browser-test-token-not-for-production';true"
                    )
                    await call("DOM.enable")
                    document = await call("DOM.getDocument")
                    file_node = await call(
                        "DOM.querySelector",
                        {
                            "nodeId": document["root"]["nodeId"],
                            "selector": "#update-file",
                        },
                    )
                    await call(
                        "DOM.setFileInputFiles",
                        {
                            "nodeId": file_node["nodeId"],
                            "files": [
                                str(
                                    ROOT
                                    / "target/riscv32imc-unknown-none-elf/release/clock-c3.bin"
                                )
                            ],
                        },
                    )
                    await evaluate(
                        "document.getElementById('update-submit').click();true"
                    )
                    await wait(
                        "document.getElementById('update-status').textContent.includes('Image verified')"
                    )
                    assert await evaluate(
                        "document.getElementById('update-progress').value===100"
                    )
                    await wait("watchSource?.readyState===EventSource.OPEN")
                    assert await evaluate(
                        "document.documentElement.scrollWidth<=innerWidth"
                    ), "Device page: horizontal overflow"
                    assert not errors, errors
                    # Even a failed main script leaves the small independent Wi-Fi form usable.
                    await call(
                        "Fetch.enable", {"patterns": [{"urlPattern": "*/app.js"}]}
                    )
                    await call("Page.navigate", {"url": f"http://127.0.0.1:{port}"})
                    await wait(
                        "!document.getElementById('menu').hidden&&document.getElementById('wifi-panel').offsetHeight>0&&typeof window.nixieWifiState==='function'"
                    )
                    version = await evaluate(
                        "fetch('/api/state').then(r=>r.json()).then(s=>s.version)"
                    )
                    await evaluate(
                        "document.getElementById('wifi-manual').open=true;document.getElementById('wifi-ssid').value='Independent WiFi';document.getElementById('wifi-password').value='independent-password';document.querySelector('#wifi-settings button[type=submit]').click();true"
                    )
                    await wait(
                        "document.getElementById('wifi-message').textContent.includes('Connecting')"
                    )
                    await wait(
                        f"fetch('/api/state').then(r=>r.json()).then(s=>s.version>{version})"
                    )
                    assert not errors, errors
                    # The setup network's page: Wi-Fi only, in four files.
                    await call("Fetch.disable")
                    requests.clear()
                    await call(
                        "Page.navigate", {"url": f"http://127.0.0.1:{port}/setup.html"}
                    )
                    await wait(
                        "document.querySelectorAll('#wifi-network .wifi-row').length>0&&typeof window.nixieWifiState==='function'"
                    )
                    await wait(
                        "document.getElementById('wifi-password').autocomplete==='current-password'"
                    )
                    files = [
                        url
                        for url in requests
                        if url.startswith(f"http://127.0.0.1:{port}/")
                        and "/api/" not in url
                    ]
                    assert sorted(files) == sorted(
                        f"http://127.0.0.1:{port}{path}"
                        for path in ("/setup.html", "/style.css", "/wifi.js", "/setup.js")
                    ), files
                    # Connect swaps the form for the steps of joining; the button brings it back.
                    await evaluate(
                        "document.getElementById('wifi-manual').open=true;document.getElementById('wifi-ssid').value='Setup WiFi';document.getElementById('wifi-password').value='setup-password';document.querySelector('#wifi-settings button[type=submit]').click();true"
                    )
                    await wait(
                        "!document.getElementById('progress').hidden&&document.getElementById('wifi-settings').hidden&&document.getElementById('progress-ssid').textContent==='Setup WiFi'&&document.querySelector('#progress li.done')!==null"
                    )
                    await evaluate("document.getElementById('progress-back').click();true")
                    await wait(
                        "document.getElementById('progress').hidden&&!document.getElementById('wifi-settings').hidden"
                    )
                    # It stays dismissed while the live state keeps arriving.
                    await asyncio.sleep(2.5)
                    assert await evaluate(
                        "document.getElementById('progress').hidden"
                    ), "Setup page: progress reappeared after going back"
                    assert await evaluate(
                        "document.documentElement.scrollWidth<=innerWidth"
                    ), "Setup page: horizontal overflow"
                    assert not errors, errors
                    print(
                        "Chrome: debounced autosave, visual brightness, IANA/DST controls, map timezone detection, fixed rotations, SSE; desktop/mobile layouts, device diagnostics SSE and browser firmware upload, Wi-Fi with failed map/timezone initialization, and the one-file setup page passed. External map/search requests were mocked."
                    )
            finally:
                chrome.terminate()
                server.terminate()
                for p in (chrome, server):
                    try:
                        p.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        p.kill()
                        p.wait()


asyncio.run(main())
