'use strict';
// Small browser-only OSM picker. No map data, geocoding or extra state on the MCU.
window.LocationPicker = class LocationPicker {
  constructor({ onChange }) {
    this.byId = (id) => document.getElementById(id);
    this.panel = this.byId('location-picker');
    this.map = this.byId('location-map');
    this.layer = this.byId('location-tiles');
    this.latitude = this.byId('latitude');
    this.longitude = this.byId('longitude');
    this.status = this.byId('location-status');
    this.onChange = onChange;
    this.zoom = 11;
    this.center = null;
    this.drag = null;
    this.tiles = new Map();
    this.cache = new Map();
    this.searching = false;
    this.panel.addEventListener('toggle', () => {
      if (this.panel.open) this.sync();
    });
    for (const field of [this.latitude, this.longitude])
      field.addEventListener('change', () => this.sync());
    this.byId('location-zoom-in').onclick = () => this.setZoom(this.zoom + 1);
    this.byId('location-zoom-out').onclick = () => this.setZoom(this.zoom - 1);
    this.byId('location-search').onclick = () => this.search();
    this.byId('location-query').addEventListener('keydown', (e) => {
      if (e.key === 'Enter') {
        e.preventDefault();
        this.search();
      }
    });
    this.map.addEventListener('pointerdown', (e) => this.down(e));
    this.map.addEventListener('pointermove', (e) => this.move(e));
    this.map.addEventListener('pointerup', (e) => this.up(e));
    this.map.addEventListener('pointercancel', () => this.cancel());
    this.map.addEventListener('lostpointercapture', () => this.cancel());
    this.map.addEventListener('keydown', (e) => this.key(e));
    const resize = () => {
      if (this.panel.open && !this.drag) this.draw();
    };
    if (typeof ResizeObserver === 'function') {
      this.resize = new ResizeObserver(resize);
      this.resize.observe(this.map);
    } else window.addEventListener('resize', resize);
  }
  project(lat, lon) {
    const size = 256 * 2 ** this.zoom;
    const sin = Math.sin((Math.max(-85.05112878, Math.min(85.05112878, lat)) * Math.PI) / 180);
    return {
      x: ((lon + 180) / 360) * size,
      y: (0.5 - Math.log((1 + sin) / (1 - sin)) / (4 * Math.PI)) * size,
    };
  }
  unproject(x, y) {
    const size = 256 * 2 ** this.zoom;
    y = Math.max(0, Math.min(size, y));
    return {
      lat: (Math.atan(Math.sinh(Math.PI * (1 - (2 * y) / size))) * 180) / Math.PI,
      lon: (((((x / size) * 360) % 360) + 360) % 360) - 180,
    };
  }
  sync() {
    if (this.latitude.value === '' || this.longitude.value === '') return;
    const lat = Number(this.latitude.value),
      lon = Number(this.longitude.value);
    if (!Number.isFinite(lat) || !Number.isFinite(lon) || Math.abs(lat) > 90 || Math.abs(lon) > 180)
      return;
    this.center = { lat, lon };
    if (this.panel.open) this.draw();
  }
  choose(lat, lon, name = '', timezone = null) {
    if (!Number.isFinite(lat) || !Number.isFinite(lon) || Math.abs(lat) > 90 || Math.abs(lon) > 180)
      return;
    this.latitude.value = lat.toFixed(4);
    this.longitude.value = lon.toFixed(4);
    this.sync();
    this.onChange({ latitude: lat, longitude: lon, timezone });
    this.status.textContent = `${name ? name + ' · ' : ''}${this.latitude.value}, ${this.longitude.value} · Selected.`;
  }
  draw() {
    if (!this.panel.open || !this.center) return;
    const width = this.map.clientWidth,
      height = this.map.clientHeight;
    if (!width || !height) return;
    const center = this.project(this.center.lat, this.center.lon),
      count = 2 ** this.zoom;
    const left = center.x - width / 2,
      top = center.y - height / 2,
      visible = new Map(),
      fragment = document.createDocumentFragment();
    for (
      let y = Math.max(0, Math.floor(top / 256));
      y <= Math.min(count - 1, Math.floor((top + height - 1) / 256));
      y++
    ) {
      for (let x = Math.floor(left / 256); x <= Math.floor((left + width - 1) / 256); x++) {
        const tileX = ((x % count) + count) % count,
          key = `${this.zoom}/${tileX}/${y}`;
        let tile = this.tiles.get(key);
        if (!tile) {
          tile = new Image(256, 256);
          tile.alt = '';
          tile.draggable = false;
          tile.referrerPolicy = 'strict-origin-when-cross-origin';
          tile.onerror = () => {
            this.status.textContent =
              'Map tiles unavailable. You can still search or enter coordinates.';
          };
          // Normal browser image caching honours the OSM tile response headers.
          tile.src = `https://tile.openstreetmap.org/${key}.png`;
        }
        tile.style.left = `${Math.round(x * 256 - left)}px`;
        tile.style.top = `${Math.round(y * 256 - top)}px`;
        visible.set(key, tile);
        fragment.append(tile);
      }
    }
    this.layer.style.transform = '';
    this.layer.replaceChildren(fragment);
    this.tiles = visible;
  }
  setZoom(zoom) {
    this.zoom = Math.max(3, Math.min(18, zoom));
    this.draw();
  }
  down(e) {
    if (e.button !== 0 || e.target.closest('button,a') || !this.center) return;
    e.preventDefault();
    this.map.focus({ preventScroll: true });
    this.drag = {
      id: e.pointerId,
      x: e.clientX,
      y: e.clientY,
      world: this.project(this.center.lat, this.center.lon),
    };
    this.map.setPointerCapture(e.pointerId);
    this.map.classList.add('dragging');
  }
  move(e) {
    if (!this.drag || e.pointerId !== this.drag.id) return;
    this.layer.style.transform = `translate(${e.clientX - this.drag.x}px,${e.clientY - this.drag.y}px)`;
  }
  up(e) {
    if (!this.drag || e.pointerId !== this.drag.id) return;
    const drag = this.drag,
      dx = e.clientX - drag.x,
      dy = e.clientY - drag.y;
    this.drag = null;
    this.map.classList.remove('dragging');
    const rect = this.map.getBoundingClientRect();
    const point =
      Math.hypot(dx, dy) < 4
        ? this.unproject(
            drag.world.x + e.clientX - rect.left - rect.width / 2,
            drag.world.y + e.clientY - rect.top - rect.height / 2
          )
        : this.unproject(drag.world.x - dx, drag.world.y - dy);
    this.choose(point.lat, point.lon);
  }
  cancel() {
    if (!this.drag) return;
    this.drag = null;
    this.map.classList.remove('dragging');
    this.draw();
  }
  key(e) {
    if (e.target !== this.map || !this.center) return;
    if (e.key === '+' || e.key === '=') {
      e.preventDefault();
      this.setZoom(this.zoom + 1);
      return;
    }
    if (e.key === '-') {
      e.preventDefault();
      this.setZoom(this.zoom - 1);
      return;
    }
    const direction = {
      ArrowLeft: [-64, 0],
      ArrowRight: [64, 0],
      ArrowUp: [0, -64],
      ArrowDown: [0, 64],
    }[e.key];
    if (direction) {
      e.preventDefault();
      const p = this.project(this.center.lat, this.center.lon),
        c = this.unproject(p.x + direction[0], p.y + direction[1]);
      this.choose(c.lat, c.lon);
    }
  }
  async search() {
    const query = this.byId('location-query').value.trim();
    if (this.searching) return;
    if (query.length < 2) {
      this.status.textContent = 'Enter at least two characters to search.';
      return;
    }
    const results = this.byId('location-results');
    results.replaceChildren();
    this.searching = true;
    this.byId('location-search').disabled = true;
    this.status.textContent = 'Searching…';
    const controller = new AbortController(),
      timer = setTimeout(() => controller.abort(), 10000);
    try {
      const key = query.toLocaleLowerCase();
      let places = this.cache.get(key);
      if (!places) {
        const url = new URL('https://geocoding-api.open-meteo.com/v1/search');
        url.search = new URLSearchParams({
          name: query,
          count: '5',
          language: 'en',
          format: 'json',
        });
        const response = await fetch(url, {
          signal: controller.signal,
          credentials: 'omit',
          referrerPolicy: 'strict-origin-when-cross-origin',
        });
        if (!response.ok) throw new Error('Search failed');
        const data = await response.json();
        places = (Array.isArray(data.results) ? data.results : [])
          .slice(0, 5)
          .filter(
            (p) =>
              Number.isFinite(p.latitude) &&
              Number.isFinite(p.longitude) &&
              Math.abs(p.latitude) <= 90 &&
              Math.abs(p.longitude) <= 180
          );
        if (this.cache.size >= 32) this.cache.delete(this.cache.keys().next().value);
        this.cache.set(key, places);
      }
      for (const place of places) {
        const button = document.createElement('button');
        button.type = 'button';
        button.className = 'secondary';
        const name = [place.name, place.admin1, place.country].filter(Boolean).join(', ');
        button.textContent = name;
        button.onclick = () => {
          this.zoom = 12;
          this.choose(place.latitude, place.longitude, name, place.timezone);
          results.replaceChildren();
        };
        results.append(button);
      }
      this.status.textContent = places.length
        ? 'Choose a result, then refine it on the map.'
        : 'No places found. Try a nearby town or enter coordinates.';
    } catch (error) {
      this.status.textContent = 'Place search unavailable. Choose on the map or enter coordinates.';
    } finally {
      clearTimeout(timer);
      this.searching = false;
      this.byId('location-search').disabled = false;
    }
  }
};
