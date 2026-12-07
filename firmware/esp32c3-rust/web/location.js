'use strict';
// Offline location picker: Natural Earth country outlines and the GeoNames place list,
// both served by the clock and drawn here. Nothing is fetched from elsewhere.
window.LocationPicker = class LocationPicker {
  constructor({ onChange }) {
    this.byId = (id) => document.getElementById(id);
    this.panel = this.byId('location-picker');
    this.map = this.byId('location-map');
    this.canvas = this.byId('location-canvas');
    this.latitude = this.byId('latitude');
    this.longitude = this.byId('longitude');
    this.status = this.byId('location-status');
    this.onChange = onChange;
    // View: centre and pixels per degree (plate carrée, so a click maps straight to degrees).
    this.center = null;
    this.scale = 90;
    this.pointers = new Map();
    this.gesture = null;
    this.places = null;
    this.outlines = null;
    this.searching = false;
    this.panel.addEventListener('toggle', () => {
      if (this.panel.open) this.sync();
    });
    for (const field of [this.latitude, this.longitude])
      field.addEventListener('change', () => this.sync());
    this.byId('location-zoom-in').onclick = () => this.zoomBy(2);
    this.byId('location-zoom-out').onclick = () => this.zoomBy(0.5);
    this.byId('location-search').onclick = () => this.search();
    // Results follow the typing; the button and Enter remain for habit.
    let typing = 0;
    this.byId('location-query').addEventListener('input', () => {
      clearTimeout(typing);
      typing = setTimeout(() => this.search(true), 250);
    });
    this.byId('location-query').addEventListener('keydown', (e) => {
      if (e.key === 'Enter') {
        e.preventDefault();
        this.search();
      }
    });
    this.map.addEventListener('pointerdown', (e) => this.down(e));
    this.map.addEventListener('pointermove', (e) => this.move(e));
    this.map.addEventListener('pointerup', (e) => this.up(e));
    this.map.addEventListener('pointercancel', (e) => this.pointers.delete(e.pointerId));
    this.map.addEventListener(
      'wheel',
      (e) => {
        e.preventDefault();
        const r = this.map.getBoundingClientRect();
        this.zoomBy(Math.exp(-e.deltaY / 300), e.clientX - r.left, e.clientY - r.top);
      },
      { passive: false }
    );
    this.map.addEventListener('keydown', (e) => this.key(e));
    const resize = () => this.draw();
    if (typeof ResizeObserver === 'function') new ResizeObserver(resize).observe(this.map);
    else window.addEventListener('resize', resize);
    Outlines.load().then(
      (rings) => {
        this.outlines = rings;
        this.draw();
      },
      () => (this.status.textContent = 'Map outlines unavailable. Search still works.')
    );
    Cities.load().then(
      (places) => {
        this.places = places;
        this.draw();
      },
      () => {}
    );
  }
  /** Pixels per degree of longitude: narrower away from the equator, so shapes look right. */
  get xScale() {
    return this.scale * Math.cos((Math.min(80, Math.abs(this.center.lat)) * Math.PI) / 180);
  }
  /** Map pixel position of a point, for the current view. */
  project(lat, lon) {
    const w = this.map.clientWidth,
      h = this.map.clientHeight;
    return {
      x: w / 2 + (lon - this.center.lon) * this.xScale,
      y: h / 2 - (lat - this.center.lat) * this.scale,
    };
  }
  unproject(x, y) {
    const w = this.map.clientWidth,
      h = this.map.clientHeight;
    return {
      lat: Math.max(-90, Math.min(90, this.center.lat - (y - h / 2) / this.scale)),
      lon: ((((this.center.lon + (x - w / 2) / this.xScale + 180) % 360) + 360) % 360) - 180,
    };
  }
  sync() {
    if (this.latitude.value === '' || this.longitude.value === '') return;
    const lat = Number(this.latitude.value),
      lon = Number(this.longitude.value);
    if (!Number.isFinite(lat) || !Number.isFinite(lon) || Math.abs(lat) > 90 || Math.abs(lon) > 180)
      return;
    this.selected = { lat, lon };
    this.center ??= { lat, lon };
    this.draw();
  }
  choose(lat, lon, name = '', timezone = null) {
    if (!Number.isFinite(lat) || !Number.isFinite(lon) || Math.abs(lat) > 90 || Math.abs(lon) > 180)
      return;
    this.latitude.value = lat.toFixed(4);
    this.longitude.value = lon.toFixed(4);
    this.selected = { lat, lon };
    this.draw();
    this.onChange({ latitude: lat, longitude: lon, timezone });
    this.status.textContent = `${name ? name + ' · ' : ''}${this.latitude.value}, ${this.longitude.value} · Selected.`;
  }
  /** Centre on a place and zoom in enough to see its surroundings. */
  focus(lat, lon) {
    this.center = { lat, lon };
    this.scale = Math.max(this.scale, 120);
    this.draw();
  }
  zoomBy(factor, x, y) {
    if (!this.center) return;
    x ??= this.map.clientWidth / 2;
    y ??= this.map.clientHeight / 2;
    const anchor = this.unproject(x, y);
    this.scale = Math.max(this.map.clientWidth / 360, Math.min(3000, this.scale * factor));
    // Keep the point under the cursor in place.
    this.center.lon = anchor.lon - (x - this.map.clientWidth / 2) / this.xScale;
    this.center.lat = anchor.lat + (y - this.map.clientHeight / 2) / this.scale;
    this.clamp();
    this.draw();
  }
  clamp() {
    const half = this.map.clientHeight / 2 / this.scale;
    this.center.lat = Math.max(-90 + half, Math.min(90 - half, this.center.lat)) || 0;
    this.center.lon = ((((this.center.lon + 180) % 360) + 360) % 360) - 180;
  }
  /** Places drawn as dots: the largest ones that fit, about 400 at any zoom. */
  visible() {
    const p = this.places;
    if (!p || !this.center) return [];
    const w = this.map.clientWidth,
      h = this.map.clientHeight,
      inside = [],
      byClass = new Array(10).fill(0),
      xScale = this.xScale;
    for (let k = 0; k < p.count; k++) {
      let dx = (p.lon[k] / 100 - this.center.lon) * xScale;
      const wrap = 360 * xScale;
      if (dx > wrap / 2) dx -= wrap;
      else if (dx < -wrap / 2) dx += wrap;
      const x = w / 2 + dx,
        y = h / 2 - (p.lat[k] / 100 - this.center.lat) * this.scale;
      if (x < -4 || y < -4 || x > w + 4 || y > h + 4) continue;
      inside.push([k, x, y]);
      byClass[p.size[k]]++;
    }
    let min = 9,
      total = byClass[9];
    while (min > 0 && total + byClass[min - 1] <= 400) total += byClass[--min];
    return inside.filter(([k]) => p.size[k] >= min).sort((a, b) => p.size[b[0]] - p.size[a[0]]);
  }
  draw() {
    if (!this.panel.open || !this.center) return;
    const w = this.map.clientWidth,
      h = this.map.clientHeight;
    if (!w || !h) return;
    this.clamp();
    const ratio = window.devicePixelRatio || 1;
    if (this.canvas.width !== Math.round(w * ratio)) this.canvas.width = Math.round(w * ratio);
    if (this.canvas.height !== Math.round(h * ratio)) this.canvas.height = Math.round(h * ratio);
    const ctx = this.canvas.getContext('2d');
    ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
    ctx.fillStyle = '#d7dfe0';
    ctx.fillRect(0, 0, w, h);
    if (this.outlines) {
      // Draw the world up to three times so panning across 180° shows no seam.
      for (const shift of [-360, 0, 360]) {
        const x0 = w / 2 + (shift - this.center.lon) * this.xScale;
        if (x0 + 180 * this.xScale < 0 || x0 - 180 * this.xScale > w) continue;
        ctx.save();
        ctx.translate(x0, h / 2 + this.center.lat * this.scale);
        ctx.scale(this.xScale, -this.scale);
        ctx.fillStyle = '#f3f1ea';
        ctx.strokeStyle = '#a9ad9f';
        ctx.lineWidth = 1 / this.scale;
        ctx.lineJoin = 'round';
        ctx.fill(this.outlines);
        ctx.stroke(this.outlines);
        ctx.restore();
      }
    }
    const dots = this.visible();
    this.dots = dots;
    ctx.fillStyle = '#5d6253';
    for (const [k, x, y] of dots) {
      ctx.beginPath();
      ctx.arc(x, y, 1.6 + this.places.size[k] * 0.35, 0, 2 * Math.PI);
      ctx.fill();
    }
    // Names for the largest places that do not overlap.
    ctx.font = '11px -apple-system, BlinkMacSystemFont, "Segoe UI", Arial, sans-serif';
    ctx.textBaseline = 'middle';
    const taken = [];
    for (const [k, x, y] of dots.slice(0, 60)) {
      const name = this.places.names[k],
        width = ctx.measureText(name).width,
        box = [x + 6, y - 7, x + 8 + width, y + 7];
      if (
        box[2] > w ||
        taken.some((b) => b[0] < box[2] && box[0] < b[2] && b[1] < box[3] && box[1] < b[3])
      )
        continue;
      taken.push(box);
      ctx.lineWidth = 3;
      ctx.strokeStyle = '#f3f1eacc';
      ctx.strokeText(name, x + 7, y);
      ctx.fillStyle = '#33362e';
      ctx.fillText(name, x + 7, y);
    }
    if (this.selected) {
      const s = this.project(this.selected.lat, this.selected.lon);
      ctx.beginPath();
      ctx.arc(s.x, s.y, 7, 0, 2 * Math.PI);
      ctx.fillStyle = '#bb4b26';
      ctx.fill();
      ctx.lineWidth = 2;
      ctx.strokeStyle = '#fff';
      ctx.stroke();
    }
  }
  down(e) {
    if (e.button !== 0 || e.target.closest('button,a') || !this.center) return;
    e.preventDefault();
    this.map.focus({ preventScroll: true });
    this.map.setPointerCapture(e.pointerId);
    this.pointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
    this.gesture = {
      moved: false,
      center: { ...this.center },
      scale: this.scale,
      start: [...this.pointers.values()].map((p) => ({ ...p })),
    };
  }
  move(e) {
    if (!this.pointers.has(e.pointerId) || !this.gesture) return;
    this.pointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
    const now = [...this.pointers.values()],
      g = this.gesture;
    if (now.length !== g.start.length) return;
    const mid = (ps) => ({
      x: ps.reduce((s, p) => s + p.x, 0) / ps.length,
      y: ps.reduce((s, p) => s + p.y, 0) / ps.length,
    });
    const a = mid(g.start),
      b = mid(now);
    if (Math.hypot(b.x - a.x, b.y - a.y) > 4) g.moved = true;
    if (now.length === 2) {
      // Pinch: zoom by the change in finger distance.
      const d = (ps) => Math.hypot(ps[0].x - ps[1].x, ps[0].y - ps[1].y) || 1;
      this.scale = Math.max(
        this.map.clientWidth / 360,
        Math.min(3000, (g.scale * d(now)) / d(g.start))
      );
      g.moved = true;
    }
    this.center = {
      lat: g.center.lat + (b.y - a.y) / this.scale,
      lon: g.center.lon - (b.x - a.x) / this.xScale,
    };
    this.draw();
  }
  up(e) {
    if (!this.pointers.has(e.pointerId)) return;
    this.pointers.delete(e.pointerId);
    const g = this.gesture;
    if (this.pointers.size) {
      // One finger lifted from a pinch: carry on panning from here.
      this.gesture = {
        moved: true,
        center: { ...this.center },
        scale: this.scale,
        start: [...this.pointers.values()].map((p) => ({ ...p })),
      };
      return;
    }
    this.gesture = null;
    if (!g || g.moved) return;
    const r = this.map.getBoundingClientRect(),
      x = e.clientX - r.left,
      y = e.clientY - r.top;
    // A tap on a dot picks that place; elsewhere picks the point itself.
    let best = null,
      bestDistance = 14 * 14;
    for (const [k, dx, dy] of this.dots || []) {
      const d = (dx - x) ** 2 + (dy - y) ** 2;
      if (d < bestDistance) [best, bestDistance] = [k, d];
    }
    if (best !== null) {
      const place = this.places.get(best);
      this.choose(
        place.latitude,
        place.longitude,
        `${place.name}, ${place.country}`,
        place.timezone
      );
    } else {
      const point = this.unproject(x, y);
      this.choose(point.lat, point.lon);
    }
  }
  key(e) {
    if (e.target !== this.map || !this.center) return;
    if (e.key === '+' || e.key === '=') {
      e.preventDefault();
      this.zoomBy(2);
      return;
    }
    if (e.key === '-') {
      e.preventDefault();
      this.zoomBy(0.5);
      return;
    }
    const direction = {
      ArrowLeft: [-1, 0],
      ArrowRight: [1, 0],
      ArrowUp: [0, 1],
      ArrowDown: [0, -1],
    }[e.key];
    if (direction && this.selected) {
      e.preventDefault();
      this.choose(
        this.selected.lat + (direction[1] * 32) / this.scale,
        this.selected.lon + (direction[0] * 32) / this.xScale
      );
    }
  }
  /** `live`: while typing; a newer query then waits for this one instead of being dropped. */
  async search(live = false) {
    const query = fold(this.byId('location-query').value.trim());
    if (this.searching) {
      if (live) this.again = true;
      return;
    }
    if (query.length < 2) {
      if (live) this.byId('location-results').replaceChildren();
      else this.status.textContent = 'Enter at least two characters to search.';
      return;
    }
    const results = this.byId('location-results');
    results.replaceChildren();
    this.searching = true;
    this.byId('location-search').disabled = true;
    this.status.textContent = 'Searching…';
    try {
      const places = await Cities.load();
      // Exact names first, then prefixes, then word starts; larger places first.
      const found = [];
      for (let i = 0; i < places.folded.length; i++) {
        const name = places.folded[i];
        const rank =
          name === query ? 0 : name.startsWith(query) ? 1 : name.includes(' ' + query) ? 2 : -1;
        if (rank >= 0) found.push([rank, -places.size[i], i]);
      }
      found.sort((a, b) => a[0] - b[0] || a[1] - b[1]);
      for (const [, , i] of found.slice(0, 8)) {
        const place = places.get(i);
        const button = document.createElement('button');
        button.type = 'button';
        button.className = 'secondary';
        const name = `${place.name}, ${place.country}`;
        button.textContent = name;
        button.onclick = () => {
          this.focus(place.latitude, place.longitude);
          this.choose(place.latitude, place.longitude, name, place.timezone);
          results.replaceChildren();
        };
        results.append(button);
      }
      this.status.textContent = found.length
        ? 'Choose a result, then refine it on the map.'
        : 'No places found. Try a nearby town or enter coordinates.';
    } catch (error) {
      this.status.textContent = 'Place list unavailable. Choose on the map or enter coordinates.';
    } finally {
      this.searching = false;
      this.byId('location-search').disabled = false;
      if (this.again) {
        this.again = false;
        this.search(true);
      }
    }
  }
  /** The timezone of the nearest listed place within about 150 km, else null. */
  async timezoneAt(latitude, longitude) {
    const places = await Cities.load(),
      i = places.nearest(latitude, longitude, 150);
    return i < 0 ? null : places.get(i).timezone;
  }
};

/** Lower case, accents removed: "Pärnu" matches "parnu". */
function fold(text) {
  return text.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase();
}
/** The firmware's place list (data/cities.txt, format in tools/cities.py), loaded once. */
const Cities = {
  promise: null,
  load() {
    this.promise ??= fetch('/cities.txt?v=@CITIES_VERSION@')
      .then((response) => {
        if (!response.ok) throw new Error('Place list unavailable');
        return response.text();
      })
      .then(parse)
      .catch((error) => {
        this.promise = null;
        throw error;
      });
    return this.promise;
  },
};
function parse(text) {
  const [, countryLines, zoneLines, nameLines, coordLines, zoneOverrides, classes] = text
    .split('\n\f\n')
    .map((section) => section.replace(/\n$/, ''));
  const zones = zoneLines.split('\n'),
    names = nameLines.split('\n'),
    overrides = zoneOverrides.split('\n'),
    count = names.length,
    lat = new Int16Array(count),
    lon = new Int16Array(count),
    country = new Uint16Array(count),
    countries = [],
    defaults = [];
  let i = 0;
  for (const line of countryLines.split('\n')) {
    const [, name, n, zone] = line.split('\t');
    for (let k = 0; k < Number(n); k++) country[i++] = countries.length;
    countries.push(name);
    defaults.push(Number(zone));
  }
  let la = 0,
    lo = 0;
  coordLines.split('\n').forEach((line, k) => {
    const comma = line.indexOf(',');
    la += Number(line.slice(0, comma));
    lo += Number(line.slice(comma + 1));
    lat[k] = la;
    lon[k] = lo;
  });
  const size = Uint8Array.from(classes, Number);
  return {
    folded: names.map(fold),
    names,
    count,
    lat,
    lon,
    size,
    get(k) {
      const zone = overrides[k] === '' ? defaults[country[k]] : Number(overrides[k]);
      return {
        name: names[k],
        country: countries[country[k]],
        latitude: lat[k] / 100,
        longitude: lon[k] / 100,
        timezone: zones[zone],
      };
    },
    nearest(latitude, longitude, km) {
      let best = -1,
        bestDistance = (km / 111) ** 2;
      const scale = Math.cos((latitude * Math.PI) / 180) ** 2;
      for (let k = 0; k < count; k++) {
        const dy = lat[k] / 100 - latitude;
        if (dy * dy >= bestDistance) continue;
        let dx = Math.abs(lon[k] / 100 - longitude);
        if (dx > 180) dx = 360 - dx;
        const d = dy * dy + dx * dx * scale;
        if (d < bestDistance) {
          bestDistance = d;
          best = k;
        }
      }
      return best;
    },
  };
}
/** Country outlines (data/countries.txt, format in tools/map.py) as one path in degrees. */
const Outlines = {
  promise: null,
  load() {
    this.promise ??= fetch('/countries.txt?v=@COUNTRIES_VERSION@')
      .then((response) => {
        if (!response.ok) throw new Error('Map outlines unavailable');
        return response.text();
      })
      .then((text) => {
        const path = new Path2D();
        let x = 0,
          y = 0;
        for (const line of text.split('\n')) {
          if (!line || line.startsWith('#')) continue;
          let first = true;
          for (const pair of line.split(' ')) {
            const comma = pair.indexOf(',');
            x += Number(pair.slice(0, comma));
            y += Number(pair.slice(comma + 1));
            if (first) path.moveTo(x / 20, y / 20);
            else path.lineTo(x / 20, y / 20);
            first = false;
          }
          path.closePath();
        }
        return path;
      })
      .catch((error) => {
        this.promise = null;
        throw error;
      });
    return this.promise;
  },
};
