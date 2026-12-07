'use strict';
const $ = (id) => document.getElementById(id);
let watching = false,
  watchSource = null,
  uploading = false,
  cancelled = false;
const token = () => $('update-token').value;
async function request(path, body, offset) {
  const headers = {
    'Content-Type': offset === undefined ? 'application/json' : 'application/octet-stream',
    Authorization: `Bearer ${token()}`,
  };
  if (offset !== undefined) headers['X-OTA-Offset'] = String(offset);
  const response = await fetch(path, {
    method: 'PUT',
    headers,
    body: offset === undefined ? JSON.stringify(body ?? {}) : body,
    signal: AbortSignal.timeout(30000),
  });
  const value = await response.json();
  if (!response.ok) throw Error(value.error || `HTTP ${response.status}`);
  return value;
}
function showReport(report) {
  const { logs, ...health } = report;
  $('debug-health').textContent = JSON.stringify(health, null, 2);
  $('debug-logs').textContent =
    logs.map((line) => line.message).join('\n') || 'No application logs yet.';
  $('debug-status').textContent = '';
}
async function refresh() {
  try {
    const response = await fetch('/api/debug', { signal: AbortSignal.timeout(5000) });
    if (!response.ok) throw Error(`HTTP ${response.status}`);
    showReport(await response.json());
  } catch (error) {
    $('debug-status').textContent = error.message;
  }
}
function watch() {
  watchSource?.close();
  watchSource = null;
  if (watching && !uploading) {
    watchSource = new EventSource('/api/debug/events');
    watchSource.addEventListener('debug', (event) => showReport(JSON.parse(event.data)));
    watchSource.onerror = () => {
      $('debug-status').textContent = 'Reconnecting to device…';
    };
  }
}
$('debug-refresh').onclick = refresh;
$('debug-watch').onclick = () => {
  watching = !watching;
  $('debug-watch').textContent = watching ? 'Stop watching' : 'Watch logs';
  $('debug-watch').setAttribute('aria-pressed', String(watching));
  watch();
};
$('device-reboot').onclick = async () => {
  try {
    await request('/api/reboot');
    $('debug-status').textContent = 'Restart requested.';
  } catch (error) {
    $('debug-status').textContent = error.message;
  }
};
$('device-forget-wifi').onclick = async () => {
  if (!confirm('Forget the saved Wi-Fi network? The clock restarts into its setup access point.'))
    return;
  try {
    await request('/api/wifi/forget');
    $('debug-status').textContent =
      'Wi-Fi forgotten; restarting. Join the clock’s setup network to reconnect.';
  } catch (error) {
    $('debug-status').textContent = error.message;
  }
};
$('update-cancel').onclick = async () => {
  cancelled = true;
  try {
    await request('/api/ota/cancel');
  } catch (error) {
    $('update-status').textContent = error.message;
  }
};
$('update-form').onsubmit = async (event) => {
  event.preventDefault();
  if (uploading) return;
  const file = $('update-file').files[0];
  if (!file) return;
  uploading = true;
  cancelled = false;
  watchSource?.close();
  $('update-submit').disabled = true;
  $('update-cancel').hidden = false;
  try {
    const image = new Uint8Array(await file.arrayBuffer());
    if (
      image.length < 288 ||
      image[0] !== 0xe9 ||
      image[12] !== 5 ||
      image[13] !== 0 ||
      image[23] !== 1 ||
      image[32] !== 0x32 ||
      image[33] !== 0x54 ||
      image[34] !== 0xcd ||
      image[35] !== 0xab
    )
      throw Error('Choose clock-c3.bin, the application image.');
    // ESP images carry a SHA-256 digest. Reading it also works on plain HTTP, where WebCrypto is unavailable.
    const digest = Array.from(image.slice(-32), (byte) => byte.toString(16).padStart(2, '0')).join(
      ''
    );
    await request('/api/ota/start', { size: image.length, image_sha256: digest });
    $('update-progress').hidden = false;
    for (let offset = 0; offset < image.length; offset += 2048) {
      if (cancelled) throw Error('Upload cancelled.');
      await request('/api/ota/chunk', image.slice(offset, offset + 2048), offset);
      const percent = Math.round((Math.min(offset + 2048, image.length) / image.length) * 100);
      $('update-progress').value = percent;
      $('update-status').textContent = `Uploading ${percent}%`;
    }
    $('update-status').textContent = 'Verifying image…';
    await request('/api/ota/finish');
    $('update-status').textContent =
      'Image verified. Device restarting; return to the clock in a few seconds.';
  } catch (error) {
    $('update-status').textContent = error.message;
    try {
      await request('/api/ota/cancel');
    } catch {}
  } finally {
    uploading = false;
    $('update-submit').disabled = false;
    $('update-cancel').hidden = true;
    if (watching) watch();
  }
};
async function init() {
  refresh();
  try {
    const response = await fetch('/api/ota/status');
    const status = await response.json();
    $('update-hint').textContent = status.enabled
      ? `Upload clock-c3.bin (up to ${status.slot_bytes.toLocaleString()} bytes). Settings are preserved. The display blanks during flash writes.`
      : 'Updates are disabled. Configure NIXIE_OTA_TOKEN when building the device firmware.';
    $('update-submit').disabled = !status.enabled;
  } catch (error) {
    $('update-hint').textContent = error.message;
  }
}
init();
