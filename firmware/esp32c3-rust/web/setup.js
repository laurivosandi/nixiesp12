'use strict';
// Live state for wifi.js: scan results, join progress, and the clock's new address.
(function () {
  var lent = false;
  var events = new EventSource('/api/events');
  events.addEventListener('state', function (event) {
    var state = JSON.parse(event.data);
    // No internet time on the setup network: lend the clock this phone's clock once.
    if (!lent && !state.health.time_synced) {
      lent = true;
      fetch('/api/time', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ epoch_ms: Date.now() }),
      }).catch(function () {});
    }
    window.nixieWifiState(state);
    progress(state);
  });

  // After Connect the form makes way for the steps of joining, live from the clock.
  var form = document.getElementById('wifi-settings'),
    hint = document.getElementById('form-hint'),
    panel = document.getElementById('progress'),
    detail = document.getElementById('progress-detail'),
    following = false,
    dismissed = false;
  function show(on) {
    following = on;
    panel.hidden = !on;
    form.hidden = on;
    hint.hidden = on;
  }
  form.addEventListener('submit', function () {
    var name = document.getElementById('wifi-ssid').value.trim();
    if (!name) return;
    document.getElementById('progress-ssid').textContent = name;
    dismissed = false;
    mark('connecting', false);
    detail.className = '';
    detail.textContent = 'Saving and starting the connection…';
    show(true);
  });
  document.getElementById('progress-back').onclick = function () {
    dismissed = true;
    show(false);
  };
  var order = ['saved', 'connecting', 'addressing', 'joined'];
  /** Steps before `step` done, `step` itself active (or failed), the rest pending. */
  function mark(step, failed) {
    var at = order.indexOf(step);
    panel.querySelectorAll('li').forEach(function (li) {
      var i = order.indexOf(li.dataset.step);
      li.className =
        i < at || (step === 'joined' && i === at)
          ? 'done'
          : i === at
            ? failed
              ? 'failed'
              : 'active'
            : '';
    });
  }
  var problems = {
    not_found:
      'The clock cannot find this network. Check the name, that the network is in range and offers 2.4 GHz.',
    wrong_password:
      'The network did not accept the clock. Usually the password is wrong: check it. Otherwise the router may not hear the clock.',
    unsupported:
      'The network uses security the clock does not support (it needs WPA2 or WPA3 Personal).',
    timeout: 'The network did not answer.',
    failed: 'The connection failed.',
  };
  function progress(state) {
    var health = state.health,
      join = health.join;
    // Saving failed: back to the form, where wifi.js explains.
    if (following && state.save_failed) return show(false);
    // A join already under way (a reload, another phone) shows its progress too.
    if (!following) {
      if (dismissed || join === 'idle' || (join === 'joined' && !health.connected)) return;
      show(true);
    }
    var attempt = health.join_attempts > 1 ? ' Attempt ' + health.join_attempts + '.' : '';
    detail.className = '';
    if (health.connected && health.ip) {
      mark('joined', false);
      var link = document.createElement('a');
      link.href = 'http://' + health.ip + '/';
      link.textContent = link.href;
      detail.replaceChildren(
        'The clock is on your network at ',
        link,
        '. Switch this phone back to that network; this page then opens the clock there by itself.'
      );
    } else if (join === 'addressing') {
      mark('addressing', false);
      detail.textContent = 'Joined; waiting for the router to give the clock an address…';
    } else if (problems[join]) {
      mark('connecting', true);
      detail.className = 'problem';
      detail.textContent = problems[join] + ' Retrying…' + attempt;
    } else {
      mark('connecting', false);
      detail.textContent = 'Connecting…' + attempt;
    }
  }
})();
