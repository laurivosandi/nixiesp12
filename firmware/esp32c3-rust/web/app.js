'use strict';
const $ = (id) => document.getElementById(id);
// IN-12: 31 x 21 mm face and 18 mm characters (archived data-book drawing).
// Coordinates use 5 SVG units/mm. Approximate contours from the IN-12B photo set:
// https://www.tube-tester.com/sites/nixie/data/in-12/in-12-comp.jpg
const digitPaths = [
  'M30 5 C18 5 8 25 8 50 C8 75 18 95 30 95 C42 95 52 75 52 50 C52 25 42 5 30 5 Z',
  'M30 5 L30 95',
  'M8 25 C8 13 17 5 30 5 C44 5 52 14 52 26 C52 40 42 49 29 61 C18 71 8 78 8 88 L8 95 L52 95',
  'M8 5 L51 5 L29 40 C42 39 52 49 52 65 C52 84 43 95 29 95 C17 95 9 89 6 79',
  'M43 95 L43 5 L7 66 L55 66',
  null, // Rotated 2 cathode, mirrored horizontally for the requested front view.
  'M43 5 L14 55 C10 62 8 68 8 74 C8 87 17 95 30 95 C44 95 52 85 52 72 C52 58 43 49 30 49 C18 49 8 59 8 73',
  'M7 5 L53 5 L24 95',
  'M24 46 C15 46 10 34 10 24 C10 12 18 5 30 5 C42 5 50 12 50 24 C50 34 45 46 36 46 H24 C14 46 7 59 7 73 C7 87 16 95 30 95 C44 95 53 87 53 73 C53 59 46 46 36 46',
  'M17 95 L46 45 C50 38 52 32 52 26 C52 13 43 5 30 5 C16 5 8 15 8 28 C8 42 17 51 30 51 C42 51 52 41 52 27',
];
const svg = $('clock');
const bulb =
  'M0 42 C0 12 18 0 52.5 0 C87 0 105 12 105 42 L105 113 C105 143 87 155 52.5 155 C18 155 0 143 0 113 Z';
const defs = `<defs>
 <linearGradient id="pcb" x1="0" y1="0" x2="0" y2="1"><stop stop-color="#292b27"/><stop offset="1" stop-color="#10120f"/></linearGradient>
 <linearGradient id="glass"><stop stop-color="#9fc8e8" stop-opacity=".22"/><stop offset=".12" stop-color="#a8cce7" stop-opacity=".06"/><stop offset=".45" stop-color="#95aaa1" stop-opacity=".015"/><stop offset=".85" stop-color="#dbe9e5" stop-opacity=".055"/><stop offset="1" stop-color="#a4c9e7" stop-opacity=".24"/></linearGradient>
 <linearGradient id="glass-edge" x1="0" y1="0" x2=".8" y2="1"><stop stop-color="#aebbb4" stop-opacity=".7"/><stop offset=".3" stop-color="#69766d" stop-opacity=".3"/><stop offset=".75" stop-color="#323f37"/><stop offset="1" stop-color="#9aa79d" stop-opacity=".6"/></linearGradient>
 <linearGradient id="plastic"><stop stop-color="#121510"/><stop offset=".5" stop-color="#1c2019"/><stop offset="1" stop-color="#090c08"/></linearGradient>
 <radialGradient id="warm"><stop stop-color="#ff641b" stop-opacity=".14"/><stop offset="1" stop-color="#ff641b" stop-opacity="0"/></radialGradient>
 <filter id="glow" x="-80%" y="-40%" width="260%" height="180%"><feGaussianBlur stdDeviation="2.2"/></filter>
 <filter id="soft"><feGaussianBlur stdDeviation="8"/></filter>
 <pattern id="mesh" width="8" height="9" patternUnits="userSpaceOnUse"><path d="M0 0H8 M0 0V9" stroke="#080a08" stroke-opacity=".65" stroke-width="1.25"/><path d="M.8 .8H8 M.8 .8V9" stroke="#b3b5a6" stroke-opacity=".45" stroke-width=".55"/></pattern>
 ${digitPaths.map((d, i) => `<path id="digit-${i}" d="${i === 5 ? digitPaths[2] : d}" ${i === 5 ? 'transform="translate(60 0) scale(-1 1) rotate(180 30 50)"' : ''} fill="none" stroke-linecap="round" stroke-linejoin="round"/>`).join('')}
 </defs>`;
const positions = [101.5, 218.5, 376.5, 493.5, 651.5, 768.5];
function cathode(i, layer) {
  return `<g id="${layer}-${i}" transform="translate(22.5 27.5)"><use class="bloom" stroke="#ff4b0b" stroke-width="6" filter="url(#glow)"/><use class="wire" stroke="#ff7427" stroke-width="3.1"/><use class="core" stroke="#ffd294" stroke-width="1.2"/></g>`;
}
function tube(x, i) {
  return `<g transform="translate(${x} 76)">
 <ellipse cx="52.5" cy="83" rx="70" ry="98" fill="url(#warm)" id="halo-${i}"/>
 <rect x="9" y="164" width="87" height="22" rx="2" fill="#080a08" stroke="#353b30"/>
 ${Array.from({ length: 7 }, (_, p) => `<path d="M${18 + p * 11} 186v9" stroke="#8a8b78" stroke-width="2.5"/>`).join('')}
 <text x="52.5" y="178" text-anchor="middle" fill="#5f6657" font-size="6" font-family="monospace">К155ИД1</text>
 <path d="${bulb}" fill="#111510" stroke="#697269" stroke-opacity=".5"/>
 <rect x="14" y="16" width="77" height="123" rx="6" fill="#272a23" stroke="#5b6153" stroke-width=".9"/>
 <g stroke="#a09b82" stroke-opacity=".32" fill="none"><path d="M20 21V136 M85 21V136 M18 20L87 135 M87 20L18 135" stroke-width=".7"/><path d="M24 21H81 M24 136H81" stroke-width="2"/></g>
 <g transform="translate(22.5 27.5)" stroke="#8e8270" stroke-opacity=".24" stroke-width=".75">${digitPaths.map((_, d) => `<use href="#digit-${d}" transform="translate(${((d % 3) - 1) * 0.7} ${(d % 2) * 0.7})"/>`).join('')}</g>
 ${cathode(i, 'old')}${cathode(i, 'new')}
 <rect x="15" y="17" width="75" height="121" rx="5" fill="url(#mesh)"/>
 <path d="M16 18L29 9H76L89 18 M16 137L30 147H75L89 137" fill="none" stroke="#939788" stroke-opacity=".45" stroke-width="1.4"/>
 <circle cx="52.5" cy="13" r="4.7" fill="#969388"/><circle cx="52.5" cy="142" r="4.7" fill="#817e72"/>
 <circle cx="52.5" cy="13" r="1.4" fill="#575a50"/><circle cx="52.5" cy="142" r="1.4" fill="#4d5449"/>
 <path d="${bulb}" fill="url(#glass)" stroke="url(#glass-edge)" stroke-width="2.4"/>
 <path d="M7 46C5 20 20 8 43 6 M98 45V103" fill="none" stroke="#d3eaff" stroke-opacity=".42" stroke-width="2.4" stroke-linecap="round"/>
 <path d="M17 141Q51 159 87 140 M13 31Q15 16 33 12" fill="none" stroke="#b2c2b6" stroke-opacity=".24" stroke-width="2"/>
 </g>`;
}
function separator(x, index) {
  return `<g transform="translate(${x} 122)">${[0, 1].map((v) => `<g transform="translate(0 ${v * 48})"><path d="M-2 7V22 M2 7V22" stroke="#8c8b77" stroke-width="1"/><ellipse cy="0" rx="5.5" ry="9" fill="#3a3024" stroke="#b1a18a" stroke-opacity=".45"/><ellipse class="colon" data-bit="${1 << (index * 2 + (v === 0 ? 1 : 0))}" rx="2" ry="4" fill="#ffd29b"/><ellipse class="colon" data-bit="${1 << (index * 2 + (v === 0 ? 1 : 0))}" rx="3.5" ry="6" fill="#ff681c" filter="url(#glow)"/></g>`).join('')}</g>`;
}
// frame.scad: 9 mm extrusion, WRAPAROUND=2 mm; top lip 2 mm, bottom lip 6 mm.
// Front projection uses 5 SVG units/mm; triangular profile extends in depth.
function sideSupport(mirrored) {
  return `<g ${mirrored ? 'transform="translate(980 0) scale(-1 1)"' : ''}>
 <rect x="47" y="61" width="45" height="274" fill="url(#plastic)" stroke="#353d30" stroke-width="1.2"/>
 <path d="M50 64V332 M50 64H89" fill="none" stroke="#57604d" stroke-opacity=".35" stroke-width="1.3"/>
 <path d="M89 64V332" fill="none" stroke="#050704" stroke-width="2"/>
 </g>`;
}
svg.innerHTML =
  defs +
  `<ellipse cx="490" cy="339" rx="415" ry="10" fill="#050704" opacity=".65" filter="url(#soft)"/>
 <g id="lower-pcb"><path d="M92 266H888V299H92Z" fill="#161a13" stroke="#414936"/><path d="M92 299H888V305H92Z" fill="#090d07" stroke="#3a422f"/></g>
 <rect x="85" y="71" width="810" height="208" rx="3" fill="url(#pcb)" stroke="#454d3c"/>
 ${[96, 884].map((x) => `<circle cx="${x}" cy="85" r="3" fill="#0b1008" stroke="#6b7357"/>`).join('')}
 ${Array.from({ length: 6 }, (_, i) => `<g transform="translate(${116 + i * 128} 284)"><rect width="91" height="9" rx="1" fill="#070a05" stroke="#303829"/>${Array.from({ length: 9 }, (_, p) => `<rect x="${5 + p * 10}" y="3" width="3" height="3" fill="#74785d"/>`).join('')}</g>`).join('')}
 <g stroke="#677053" stroke-opacity=".13" fill="none">${positions.map((x) => `<path d="M${x + 23} 245v24h28v7 M${x + 71} 245v19h-17"/>`).join('')}</g>
 ${positions.map(tube).join('')}${separator(349, 0)}${separator(624, 1)}
 ${sideSupport(false)}${sideSupport(true)}
 <text x="490" y="274" fill="#646d56" font-family="monospace" font-size="5.5" letter-spacing="2.5" text-anchor="middle">NIXIESP12</text>`;

// 24 is the sun event at the weather location: sunset for the start, sunrise for the end.
for (const [id, sun] of [
  ['night_start', 'Sunset'],
  ['night_end', 'Sunrise'],
]) {
  $(id).add(new Option(sun, 24));
  for (let h = 0; h < 24; h++) $(id).add(new Option(`${String(h).padStart(2, '0')}:00`, h));
}
const numericKeys = [
  'hour_format',
  'brightness',
  'night_brightness',
  'night_start',
  'night_end',
  'night_fade_minutes',
  'blend_ms',
];
const rotationTypes = [
  ['time', 'time', 'Time', 10],
  ['date', 'date', 'Date', 3],
  ['outdoor', 'number', 'Weather', 5],
];
let config = null,
  state = null,
  received = 0,
  events = null,
  dirty = false,
  waitingVersion = 0,
  shownVersion = -1;
let saveTimer = null,
  saveInFlight = false,
  retryDelay = 1000,
  brightnessPreview = null;
let timezoneNames = new Set(),
  timezonePending = false,
  timezoneTimer = null,
  timezoneController = null,
  timezoneToken = 0;
const timezoneCache = new Map();
let locationPicker = null,
  mapLoading = false;
$('location-picker').addEventListener('toggle', async () => {
  if (!$('location-picker').open || mapLoading || locationPicker) return;
  mapLoading = true;
  try {
    await new Promise((resolve, reject) => {
      const script = document.createElement('script');
      script.src = '/location.js';
      script.onload = resolve;
      script.onerror = () => reject(new Error('Map script unavailable'));
      const timer = setTimeout(() => reject(new Error('Map script timed out')), 8000);
      script.addEventListener('load', () => clearTimeout(timer));
      script.addEventListener('error', () => clearTimeout(timer));
      document.head.append(script);
    });
    locationPicker = new window.LocationPicker({ onChange: locationChanged });
    if (locationPicker) locationPicker.sync();
  } catch (error) {
    $('location-status').textContent = 'Map unavailable. Enter latitude and longitude above.';
  } finally {
    mapLoading = false;
  }
});
function message(text, error = false) {
  $('save-message').textContent = text;
  $('save-message').classList.toggle('error', error);
}
async function api(path, body) {
  const response = await fetch(
    path,
    body === undefined
      ? { cache: 'no-store' }
      : {
          method: 'PUT',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(body),
        }
  );
  const data = await response.json();
  if (!response.ok) {
    const error = new Error(data.error || `HTTP ${response.status}`);
    error.status = response.status;
    throw error;
  }
  return data;
}
/** Rotation dwell slider: 0 is "Never" (disabled), up to 30 s. */
const ROTATION_MAX = 30;
function rotationRow(source, format, label, seconds, enabled) {
  const row = document.createElement('div');
  row.className = 'rotation-row';
  row.dataset.source = source;
  row.dataset.format = format;
  // Kept for disabled rows, whose slider shows 0.
  row.dataset.seconds = seconds;
  const id = `rotation-${source}`;
  const heading = document.createElement('div');
  heading.className = 'range-label';
  const name = document.createElement('label');
  name.htmlFor = id;
  name.textContent = label;
  const value = document.createElement('output');
  value.htmlFor = id;
  const slider = document.createElement('input');
  slider.type = 'range';
  slider.id = id;
  slider.className = 'rotation-seconds';
  slider.min = 0;
  slider.max = ROTATION_MAX;
  slider.step = 1;
  slider.value = enabled ? Math.min(seconds, ROTATION_MAX) : 0;
  const show = () => {
    const n = Number(slider.value);
    value.textContent = n ? `${n} s` : 'Never';
    slider.setAttribute('aria-valuetext', value.textContent);
    if (n) row.dataset.seconds = n;
  };
  slider.addEventListener('input', show);
  show();
  heading.append(name, value);
  row.append(heading, slider);
  $('rotations').append(row);
}
function loadConfig(c) {
  for (const [key, value] of Object.entries(c))
    if ($(key)) {
      $(key).value = value;
      $(key).dispatchEvent(new Event('input'));
    }
  $('timezone-from-location').checked = c.timezone_from_location;
  $('dst').value = c.dst;
  $('weather-enabled').checked = c.weather.enabled;
  $('latitude').value = c.weather.latitude;
  $('longitude').value = c.weather.longitude;
  $('weather-age').value = c.weather.max_age_minutes;
  if (locationPicker) locationPicker.sync();
  $('rotations').replaceChildren();
  for (const [source, format, label, seconds] of rotationTypes) {
    const saved = c.rotations.find((r) => r.source === source && r.format === format);
    rotationRow(source, format, label, saved?.seconds ?? seconds, saved?.enabled ?? false);
  }
  dirty = false;
}
function draft() {
  const c = JSON.parse(JSON.stringify(config));
  for (const key of numericKeys) c[key] = Number($(key).value);
  c.timezone = $('timezone').value.trim();
  c.dst = $('dst').value;
  c.timezone_from_location = $('timezone-from-location').checked;
  c.ntp_server = $('ntp_server').value.trim();
  c.weather = {
    enabled: $('weather-enabled').checked,
    latitude: Number($('latitude').value),
    longitude: Number($('longitude').value),
    max_age_minutes: Number($('weather-age').value),
  };
  c.rotations = [...$('rotations').children].map((row) => {
    const seconds = Number(row.querySelector('.rotation-seconds').value);
    return {
      source: row.dataset.source,
      format: row.dataset.format,
      seconds: seconds || Number(row.dataset.seconds),
      enabled: seconds > 0,
    };
  });
  return c;
}
function changed() {
  dirty = true;
  clearTimeout(saveTimer);
  message(timezonePending ? 'Finding timezone…' : '');
  saveTimer = setTimeout(saveChanges, 200);
}
function retry() {
  clearTimeout(saveTimer);
  saveTimer = setTimeout(saveChanges, retryDelay);
  retryDelay = Math.min(retryDelay * 2, 30000);
}
function acknowledge(next) {
  if (!waitingVersion) return;
  if (next.version >= waitingVersion && !next.save_pending) {
    waitingVersion = 0;
    retryDelay = 1000;
    if (dirty) {
      clearTimeout(saveTimer);
      saveTimer = setTimeout(saveChanges, 200);
    } else {
      loadConfig(next.config);
      shownVersion = next.version;
      message('Saved');
    }
  } else if (next.save_failed) {
    waitingVersion = 0;
    dirty = true;
    message('Couldn’t save. Retrying…', true);
    retry();
  }
}
async function saveChanges() {
  if (!config || !dirty || saveInFlight || waitingVersion || timezonePending) return;
  if (!$('settings').checkValidity()) {
    message('Complete the highlighted settings.');
    return;
  }
  const c = draft();
  if (!timezoneNames.has(c.timezone) && c.timezone !== config.timezone) {
    message('Choose a timezone from the list.');
    return;
  }
  dirty = false;
  saveInFlight = true;
  message('Saving…');
  try {
    const accepted = await api('/api/config', c);
    waitingVersion = accepted.version;
    if (state) acknowledge(state);
  } catch (error) {
    dirty = true;
    message(error.message, true);
    if (error.status !== 400) retry();
  } finally {
    saveInFlight = false;
  }
}
function cancelTimezone() {
  clearTimeout(timezoneTimer);
  timezoneController?.abort();
  timezoneController = null;
  timezoneToken++;
  timezonePending = false;
}
function applyTimezone(zone, token) {
  if (token !== timezoneToken || !$('timezone-from-location').checked) return;
  timezonePending = false;
  if (typeof zone === 'string' && timezoneNames.has(zone)) {
    $('timezone').value = zone;
    $('timezone-status').textContent = `Detected ${zone}`;
    changed();
  } else {
    $('timezone').value = '';
    $('timezone-status').textContent = 'Couldn’t detect a supported timezone. Choose one manually.';
    message('Choose a timezone.', true);
  }
}
function locationChanged(location) {
  changed();
  if (!$('timezone-from-location').checked) return;
  cancelTimezone();
  const token = timezoneToken;
  if (typeof location.timezone === 'string') {
    applyTimezone(location.timezone, token);
    return;
  }
  const lat = location.latitude,
    lon = location.longitude;
  if (!Number.isFinite(lat) || !Number.isFinite(lon) || Math.abs(lat) > 90 || Math.abs(lon) > 180)
    return;
  const key = `${lat.toFixed(4)},${lon.toFixed(4)}`;
  if (timezoneCache.has(key)) {
    applyTimezone(timezoneCache.get(key), token);
    return;
  }
  timezonePending = true;
  message('Finding timezone…');
  $('timezone-status').textContent = 'Detecting timezone…';
  timezoneTimer = setTimeout(async () => {
    const controller = new AbortController();
    timezoneController = controller;
    const timeout = setTimeout(() => controller.abort(), 10000);
    try {
      const url = new URL('https://api.open-meteo.com/v1/forecast');
      url.search = new URLSearchParams({
        latitude: lat.toFixed(4),
        longitude: lon.toFixed(4),
        timezone: 'auto',
        forecast_days: '1',
      });
      const response = await fetch(url, { signal: controller.signal, credentials: 'omit' });
      if (!response.ok) throw new Error('Timezone lookup failed');
      const data = await response.json();
      if (timezoneCache.size >= 32) timezoneCache.delete(timezoneCache.keys().next().value);
      timezoneCache.set(key, data.timezone);
      applyTimezone(data.timezone, token);
    } catch (error) {
      if (token === timezoneToken) applyTimezone(null, token);
    } finally {
      clearTimeout(timeout);
    }
  }, 350);
}
$('settings').addEventListener('input', (event) => {
  const id = event.target.id;
  if (id === 'location-query') return;
  if (id === 'timezone') {
    cancelTimezone();
    $('timezone-from-location').checked = false;
    $('timezone-status').textContent = '';
  }
  if (id === 'timezone-from-location') {
    cancelTimezone();
    if (event.target.checked)
      locationChanged({
        latitude: Number($('latitude').value),
        longitude: Number($('longitude').value),
      });
    else $('timezone-status').textContent = '';
  }
  if (
    (id === 'latitude' || id === 'longitude') &&
    $('latitude').value !== '' &&
    $('longitude').value !== ''
  )
    locationChanged({
      latitude: Number($('latitude').value),
      longitude: Number($('longitude').value),
    });
  if (id === 'brightness' || id === 'night_brightness') {
    brightnessPreview = {
      value: Number(event.target.value),
      night: id === 'night_brightness',
      until: performance.now() + 1500,
    };
    render();
  }
  changed();
});
$('settings').addEventListener('submit', (event) => event.preventDefault());
const units = { blend_ms: ' ms', night_fade_minutes: ' min' };
for (const id of ['brightness', 'night_brightness', 'blend_ms', 'night_fade_minutes'])
  $(id).addEventListener(
    'input',
    () => ($(id + '-value').textContent = $(id).value + (units[id] ?? '%'))
  );
function accept(next) {
  if (state && next.uptime_ms < state.uptime_ms && waitingVersion) {
    waitingVersion = 0;
    dirty = true;
    retry();
  }
  state = next;
  received = performance.now();
  config = next.config;
  $('connection').textContent = 'Connected';
  $('connection').className = 'connection online';
  if (window.nixieWifiState) window.nixieWifiState(next);
  if (!dirty && !saveInFlight && !waitingVersion && shownVersion !== next.version) {
    loadConfig(next.config);
    shownVersion = next.version;
  }
  acknowledge(next);
  const reading = next.readings.find((r) => r.source === 'outdoor');
  const fresh =
    reading &&
    reading.valid &&
    next.epoch_seconds - reading.sampled_at <= reading.max_age_ms / 1000 &&
    next.uptime_ms - reading.received_ms <= reading.max_age_ms &&
    reading.sampled_at <= next.epoch_seconds + 120;
  $('weather-status').textContent = !next.config.weather.enabled
    ? 'Disabled'
    : reading
      ? `${(reading.value_centi / 100).toFixed(2)} °C · ${Math.max(0, Math.floor((next.epoch_seconds - reading.sampled_at) / 60))} min old${fresh ? '' : ' · expired'}`
      : next.weather.error || 'Waiting for first reading…';
  render();
}
function render() {
  if (!state || document.hidden) return;
  const d = state.display,
    f = d.frame,
    p = d.previous;
  const mix = Math.min(
    1,
    d.mix / 1000 + (d.blend_ms ? Math.max(0, performance.now() - received) / d.blend_ms : 1)
  );
  const preview =
    brightnessPreview && performance.now() < brightnessPreview.until ? brightnessPreview : null;
  const percent = preview ? preview.value : f.brightness;
  const brightness = percent / 100;
  for (let i = 0; i < 6; i++) {
    const same = p.digits[i] === f.digits[i];
    for (const [layer, digit, amount] of [
      ['old', p.digits[i], same ? 0 : 1 - mix],
      ['new', f.digits[i], same ? 1 : mix],
    ]) {
      const g = $(`${layer}-${i}`);
      g.style.opacity = digit === ' ' ? 0 : brightness * amount;
      if (digit !== ' ') for (const use of g.children) use.setAttribute('href', `#digit-${digit}`);
    }
    $('halo-' + i).style.opacity = brightness;
  }
  for (const lamp of document.querySelectorAll('.colon'))
    lamp.style.opacity = brightness * (f.colons & Number(lamp.dataset.bit) ? 1 : 0);
  $('clock').setAttribute(
    'aria-label',
    `${f.source} ${f.negative ? 'negative ' : ''}${f.digits.split('').join(' ')} ${f.unit}; brightness ${percent} percent`
  );
  $('display-text').textContent = f.digits;
  $('mode-label').textContent = f.source;
  $('brightness-label').textContent =
    `${(preview ? preview.night : f.dimmed) ? 'Night · ' : ''}${percent}%`;
  if (mix < 1 || preview) requestAnimationFrame(render);
}
function subscribe() {
  if (events || document.hidden) return;
  events = new EventSource('/api/events');
  events.addEventListener('state', (event) => {
    try {
      accept(JSON.parse(event.data));
    } catch (error) {
      $('connection').textContent = 'Update failed';
      $('connection').className = 'connection offline';
    }
  });
  events.onerror = () => {
    $('connection').textContent = 'Reconnecting';
    $('connection').className = 'connection offline';
  };
}
document.addEventListener('visibilitychange', () => {
  if (document.hidden) {
    events?.close();
    events = null;
  } else {
    subscribe();
    render();
  }
});
async function loadTimezones() {
  try {
    const names = await api('/api/timezones');
    timezoneNames = new Set(names);
    const options = document.createDocumentFragment();
    for (const name of names) options.append(new Option(name, name));
    $('timezones').replaceChildren(options);
  } catch (error) {
    $('timezone-status').textContent =
      'Timezone list unavailable. Your current timezone still works.';
  }
}
async function start() {
  try {
    const next = await api('/api/state');
    accept(next);
    message('');
    subscribe();
    loadTimezones();
  } catch (error) {
    message(error.message, true);
    setTimeout(start, 3000);
  }
}
start();
