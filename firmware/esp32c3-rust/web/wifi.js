'use strict';
// Wi-Fi setup has no dependency on the clock, maps, or timezone initialization.
(function () {
  var form = document.getElementById('wifi-settings');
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
    seen = false,
    shown = '';
  manual.addEventListener('toggle', function () {
    if (manual.open) select('');
  });
  /** Signal strength in bars, 1..4. */
  function bars(rssi) {
    return rssi >= -55 ? 4 : rssi >= -65 ? 3 : rssi >= -75 ? 2 : 1;
  }
  function select(name) {
    var selected = detected.find(function (network) {
      return network.ssid === name;
    });
    if (name) ssid.value = name;
    networks.querySelectorAll('.wifi-row').forEach(function (row) {
      var on = row.dataset.ssid === name;
      row.classList.toggle('selected', on);
      row.setAttribute('aria-checked', String(on));
    });
    if (selected && !selected.secure) {
      password.value = '';
      password.placeholder = 'Open network — no password';
    } else password.placeholder = '';
  }
  /** Render scan results as rows; unchanged results are left alone. */
  function show(result) {
    var key = JSON.stringify(result.networks);
    if (key === shown) return;
    shown = key;
    detected = result.networks;
    var rows = detected.map(function (network) {
      var row = document.createElement('button');
      row.type = 'button';
      row.className = 'wifi-row';
      row.dataset.ssid = network.ssid;
      row.setAttribute('role', 'radio');
      var name = document.createElement('span');
      name.className = 'wifi-name';
      name.textContent = network.ssid;
      var lock = document.createElement('span');
      lock.className = 'wifi-lock';
      lock.textContent = network.secure ? '🔒' : 'Open';
      var level = bars(network.rssi_dbm);
      var meter = document.createElement('span');
      meter.className = 'wifi-bars';
      meter.title = network.rssi_dbm + ' dBm';
      for (var i = 1; i <= 4; i++) {
        var bar = document.createElement('i');
        if (i <= level) bar.className = 'on';
        meter.append(bar);
      }
      row.setAttribute(
        'aria-label',
        network.ssid + ', ' + level + ' of 4 bars' + (network.secure ? '' : ', open')
      );
      row.append(name, lock, meter);
      row.onclick = function () {
        manual.open = false;
        select(network.ssid);
        if (network.secure) password.focus();
      };
      return row;
    });
    networks.replaceChildren.apply(networks, rows);
    select(ssid.value);
    scanStatus.textContent = result.simulated
      ? 'Simulated networks for Linux development.'
      : detected.length
        ? 'Choose your Wi-Fi network.'
        : result.error || 'No networks found. Try again or enter a hidden network name.';
    if (!detected.length) manual.open = true;
    scanned = true;
  }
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
      show(result);
    } catch (error) {
      // Results may still arrive with the live state.
      if (!scanned) {
        scanStatus.textContent = error.message;
        manual.open = true;
      }
    } finally {
      clearTimeout(timer);
      scanning = false;
      scanButton.disabled = false;
    }
  }
  scanButton.onclick = scan;
  // The list is always shown: scan once the settings are opened, or straight away below
  // while the clock still needs setting up.
  var menuButton = document.getElementById('menu-button');
  if (menuButton)
    menuButton.addEventListener('click', function () {
      if (!scanned) scan();
    });
  // Without the main script the settings stay open: scan for the setup page anyway.
  setTimeout(function () {
    var menu = document.getElementById('menu');
    if (!seen && !scanned && !(menu && menu.hidden)) scan();
  }, 1500);
  // Handoff: on the setup AP, once the clock has joined the network, keep probing its new
  // address until this device can reach it (after switching back to that network), then go.
  var handoff = '';
  function probe() {
    var url = 'http://' + handoff + '/';
    var controller = typeof AbortController === 'function' ? new AbortController() : null;
    var timer = controller
      ? setTimeout(function () {
          controller.abort();
        }, 3000)
      : null;
    // no-cors: the response is opaque, but it only resolves once the clock answers.
    fetch(url + 'api/state', {
      mode: 'no-cors',
      cache: 'no-store',
      signal: controller ? controller.signal : undefined,
    }).then(
      function () {
        location.href = url;
      },
      function () {
        clearTimeout(timer);
        setTimeout(probe, 2000);
      }
    );
  }
  function startHandoff(ip) {
    if (handoff || location.hostname !== '192.168.4.1') return;
    handoff = ip;
    var link = document.createElement('a');
    link.href = 'http://' + ip + '/';
    link.textContent = link.href;
    message.replaceChildren(
      'Connected to your network as ',
      link,
      '. Switch this device back to that network; this page then opens it automatically.'
    );
    probe();
  }
  // Progress joining the saved network, live from the clock, with the reason when an attempt
  // fails. The setup network stays up meanwhile.
  var joinLine = document.getElementById('wifi-join');
  var joinText = {
    connecting: 'Connecting to the network…',
    addressing: 'Joined the network; waiting for an address…',
    not_found:
      'Network not found. Check the name, that it is in range, and that it offers 2.4 GHz. Retrying…',
    wrong_password: 'The network rejected the password. Retrying; correct it above if needed.',
    unsupported:
      'The network uses security the clock does not support (it needs WPA2 or WPA3 Personal).',
    timeout: 'No answer from the network. Retrying…',
    failed: 'Could not connect. Retrying…',
  };
  function showJoin(health) {
    if (!joinLine) return;
    var text = joinText[health.join];
    if (!text || health.connected) {
      joinLine.textContent = '';
      return;
    }
    joinLine.textContent =
      text + (health.join_attempts > 1 ? ' (attempt ' + health.join_attempts + ')' : '');
  }
  // Transmit power: a new setting goes on trial. The clock probes over the live stream and
  // this page answers each probe; enough answers keep it, otherwise the clock reverts.
  var power = document.getElementById('tx-power');
  var powerValue = document.getElementById('tx-power-value');
  var powerStatus = document.getElementById('tx-power-status');
  var answered = 0,
    tried = false;
  function dbm(q) {
    return q / 4 + ' dBm';
  }
  function sendPower(path, body) {
    return fetch(path, {
      method: 'PUT',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
    });
  }
  if (power) {
    power.addEventListener('input', function () {
      powerValue.textContent = dbm(+power.value);
    });
    power.addEventListener('change', function () {
      tryRadio({ tx_power_qdbm: +power.value });
    });
  }
  var powerSave = document.getElementById('power-save'),
    metrics = document.getElementById('metrics');
  if (powerSave)
    powerSave.addEventListener('change', function () {
      tryRadio({ power_save: powerSave.checked });
    });
  if (metrics)
    metrics.addEventListener('change', function () {
      tryRadio({ metrics: metrics.checked });
    });
  function tryRadio(change) {
    tried = true;
    answered = 0;
    powerStatus.textContent = 'Trying the change…';
    sendPower('/api/wifi/power', change).catch(function () {
      powerStatus.textContent = 'Could not reach the clock.';
    });
  }
  function describe(radio) {
    return (
      dbm(radio.tx_power_qdbm) +
      ', power save ' +
      (radio.power_save ? 'on' : 'off') +
      ', metrics ' +
      (radio.metrics ? 'on' : 'off')
    );
  }
  var trying = null;
  function showPower(state) {
    if (!power || !state.radio) return;
    var trial = state.radio_trial;
    if (trial) {
      trying = trial.radio;
      if (trial.probe !== answered) {
        answered = trial.probe;
        sendPower('/api/wifi/power/probe', { probe: trial.probe }).catch(function () {});
      }
      powerStatus.textContent =
        'Trying ' + describe(trial.radio) + ': ' + trial.answered + ' of 3 probes answered…';
      return;
    }
    var radio = state.radio;
    if (document.activeElement !== power) {
      power.value = radio.tx_power_qdbm;
      powerValue.textContent = dbm(radio.tx_power_qdbm);
    }
    if (powerSave) powerSave.checked = radio.power_save;
    if (metrics) metrics.checked = radio.metrics;
    if (tried && trying) {
      powerStatus.textContent =
        JSON.stringify(radio) === JSON.stringify(trying)
          ? 'Kept: ' + describe(radio) + '.'
          : 'Reverted to ' + describe(radio) + ': the clock lost contact with the change.';
      tried = false;
      trying = null;
    }
  }
  window.nixieWifiState = function (state) {
    showPower(state);
    showJoin(state.health);
    if (state.health.connected && state.health.ip) startHandoff(state.health.ip);
    if (state.wifi_scan) show(state.wifi_scan);
    if (!seen) {
      seen = true;
      if (!state.health.connected && !scanned) scan();
    }
    if (pending && state.version >= pending && !state.save_pending) {
      pending = 0;
      if (!handoff) message.textContent = 'Wi-Fi saved. The clock will connect to your network.';
      button.disabled = false;
    } else if (pending && state.save_failed) {
      pending = 0;
      message.textContent = 'Could not save Wi-Fi settings. Please retry.';
      button.disabled = false;
    }
  };
  form.addEventListener('submit', async function (event) {
    event.preventDefault();
    if (!ssid.value.trim()) {
      message.textContent = 'Choose a network or enter its name.';
      return;
    }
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
