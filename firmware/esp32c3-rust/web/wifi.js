'use strict';
// Wi-Fi setup has no dependency on the clock, maps, or timezone initialization.
(function () {
  var form = document.getElementById('wifi-settings');
  var panel = document.getElementById('wifi-panel');
  var message = document.getElementById('wifi-message');
  var button = form.querySelector('button[type=submit]');
  var networks = document.getElementById('wifi-network'),
    manual = document.getElementById('wifi-manual'),
    scanButton = document.getElementById('wifi-scan');
  var ssid = document.getElementById('wifi-ssid'),
    password = document.getElementById('wifi-password'),
    scanStatus = document.getElementById('wifi-scan-status');
  var scanning = false,
    scanned = false,
    detected = [];
  document.getElementById('wifi-networks').hidden = false;
  manual.open = false;
  var pending = 0,
    seen = false;
  function mode() {
    networks.required = !manual.open;
    ssid.required = manual.open;
  }
  manual.addEventListener('toggle', function () {
    if (manual.open) networks.value = '';
    mode();
  });
  mode();
  networks.addEventListener('change', function () {
    ssid.value = networks.value;
    var selected = detected.find(function (network) {
      return network.ssid === networks.value;
    });
    if (selected && !selected.secure) {
      password.value = '';
      password.placeholder = 'Open network — no password';
    } else password.placeholder = '';
  });
  async function scan() {
    if (scanning) return;
    scanning = true;
    scanButton.disabled = true;
    scanStatus.textContent = 'Scanning…';
    var controller = typeof AbortController === 'function' ? new AbortController() : null;
    var timer = controller
      ? setTimeout(function () {
          controller.abort();
        }, 15000)
      : null;
    try {
      var response = await fetch('/api/wifi/scan', {
        signal: controller ? controller.signal : undefined,
      });
      var result = await response.json();
      if (!response.ok || result.error) throw new Error(result.error || 'HTTP ' + response.status);
      detected = result.networks;
      var selected = ssid.value;
      networks.replaceChildren(new Option('Choose a network', ''));
      detected.forEach(function (network) {
        networks.append(
          new Option(
            network.ssid + ' · ' + network.rssi_dbm + ' dBm' + (network.secure ? '' : ' · Open'),
            network.ssid
          )
        );
      });
      if (
        detected.some(function (network) {
          return network.ssid === selected;
        })
      )
        networks.value = selected;
      scanStatus.textContent = result.simulated
        ? 'Simulated networks for Linux development.'
        : detected.length
          ? 'Choose your Wi-Fi network.'
          : 'No networks found. Try again or enter a hidden network name.';
      if (!detected.length) manual.open = true;
      scanned = true;
    } catch (error) {
      scanStatus.textContent = error.message;
      manual.open = true;
    } finally {
      clearTimeout(timer);
      scanning = false;
      scanButton.disabled = false;
    }
  }
  scanButton.onclick = scan;
  panel.addEventListener('toggle', function () {
    if (panel.open && !scanned) scan();
  });
  setTimeout(function () {
    if (panel.open && !scanned) scan();
  }, 1500);
  window.nixieWifiState = function (state) {
    if (!seen) {
      seen = true;
      panel.open = !state.health.connected;
      if (panel.open && !scanned) scan();
    }
    if (pending && state.version >= pending && !state.save_pending) {
      pending = 0;
      message.textContent = 'Wi-Fi saved. The clock will connect to your network.';
      button.disabled = false;
    } else if (pending && state.save_failed) {
      pending = 0;
      message.textContent = 'Could not save Wi-Fi settings. Please retry.';
      button.disabled = false;
    }
  };
  form.addEventListener('submit', async function (event) {
    event.preventDefault();
    button.disabled = true;
    message.textContent = 'Saving Wi-Fi settings…';
    var controller = typeof AbortController === 'function' ? new AbortController() : null;
    var timeout = controller
      ? setTimeout(function () {
          controller.abort();
        }, 8000)
      : null;
    try {
      var response = await fetch('/api/wifi', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        signal: controller ? controller.signal : undefined,
        body: JSON.stringify({
          ssid: document.getElementById('wifi-ssid').value,
          password: document.getElementById('wifi-password').value,
        }),
      });
      var result = await response.json();
      if (!response.ok) throw new Error(result.error || 'HTTP ' + response.status);
      document.getElementById('wifi-password').value = '';
      pending = result.version;
      message.textContent =
        'Connecting… If setup Wi-Fi disconnects, reconnect your phone to your home network.';
      // Saving stays usable even when the main clock script did not initialize.
      button.disabled = false;
    } catch (error) {
      message.textContent =
        error.name === 'AbortError' ? 'Connection timed out. Please retry.' : error.message;
      button.disabled = false;
    } finally {
      clearTimeout(timeout);
    }
  });
})();
