'use strict';
const $ = (id) => document.getElementById(id);
// IN-12: 31 x 21 mm face and 18 mm characters (archived data-book drawing).
// Coordinates use 5 SVG units/mm. Approximate contours from the IN-12B photo set:
// https://www.tube-tester.com/sites/nixie/data/in-12/in-12-comp.jpg
const digitPaths = [
  'M30 5 C18 5 8 25 8 50 C8 75 18 95 30 95 C42 95 52 75 52 50 C52 25 42 5 30 5 Z',
  // A straight line has a zero-width bounding box, so the glow filters use fixed regions in
  // the cathode's own units: a percentage of zero would hide the 1's glow.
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
// IN-15A and IN-15B cathodes on each driver digit (display-core's IN15A and IN15B), drawn
// in the digits' 60 x 100 box. Digits 3 and 8 reach the IN-15B's internal connections.
const symbolNames = {
  a: ['µ', 'n', '%', 'Π', 'k', 'M', 'm', '+', '−', 'P'],
  b: ['W', 'A', 'Ω', '?', 'S', 'V', 'H', 'Hz', '?', 'F'],
};
const unknownPath = 'M14 25 C14 12 22 5 31 5 C41 5 48 12 48 23 C48 38 31 42 31 62 M31 88 L31 92';
const symbolPaths = {
  a: [
    'M14 35 V98 M14 72 C14 84 21 92 31 92 C41 92 47 84 47 72 V35 M47 80 C47 88 50 92 55 92',
    'M14 35 V95 M14 55 C14 42 22 35 32 35 C42 35 48 42 48 55 V95',
    'M50 8 L10 92 M8 24 A10 14 0 1 0 28 24 A10 14 0 1 0 8 24 M32 76 A10 14 0 1 0 52 76 A10 14 0 1 0 32 76',
    'M12 95 V5 H48 V95',
    'M14 5 V95 M48 40 L14 72 M26 61 L50 95',
    'M8 95 V5 L30 60 L52 5 V95',
    'M8 95 V35 M8 52 C8 40 13 35 19 35 C25 35 30 40 30 52 V95 M30 52 C30 40 35 35 41 35 C47 35 52 40 52 52 V95',
    'M30 25 V75 M5 50 H55',
    'M5 50 H55',
    'M12 95 V5 H32 C44 5 51 13 51 27 C51 41 44 49 32 49 H12',
  ],
  b: [
    'M4 5 L16 95 L30 25 L44 95 L56 5',
    'M6 95 L30 5 L54 95 M14 65 H46',
    'M6 95 H22 V88 C12 80 7 66 7 50 C7 24 17 8 30 8 C43 8 53 24 53 50 C53 66 48 80 38 88 V95 H54',
    unknownPath,
    'M50 18 C46 9 39 5 30 5 C18 5 9 12 9 25 C9 52 51 45 51 72 C51 86 42 95 29 95 C19 95 11 90 8 81',
    'M6 5 L30 95 L54 5',
    'M10 5 V95 M50 5 V95 M10 50 H50',
    'M4 15 V85 M28 15 V85 M4 50 H28 M34 45 H56 L34 85 H56',
    unknownPath,
    'M14 95 V5 H50 M14 48 H42',
  ],
};
/** Glyph set per socket: 'digit' for IN-12, 'a'/'b' for the IN-15s in the seconds' place. */
let tubeKinds = Array(6).fill('digit');
const glyph = (i, d) => `#${tubeKinds[i]}-${d}`;
function ghosts(i) {
  return Array.from(
    { length: 10 },
    (_, d) =>
      `<use href="${glyph(i, d)}" transform="translate(${((d % 3) - 1) * 0.7} ${(d % 2) * 0.7})"/>`
  ).join('');
}
const svg = $('clock');
const menu = $('menu'),
  menuButton = $('menu-button');
let menuShown = false;
function setMenu(open) {
  menu.hidden = !open;
  menuButton.setAttribute('aria-expanded', String(open));
  if (open) {
    menu.focus({ preventScroll: true });
    loadMap();
  } else menuButton.focus({ preventScroll: true });
}
menu.hidden = true;
menuButton.onclick = () => setMenu(menu.hidden);
$('menu-close').onclick = () => setMenu(false);
document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape' && !menu.hidden) setMenu(false);
});
const bulb =
  'M0 42 C0 12 18 0 52.5 0 C87 0 105 12 105 42 L105 113 C105 143 87 155 52.5 155 C18 155 0 143 0 113 Z';
const defs = `<defs>
 <linearGradient id="pcb" x1="0" y1="0" x2="0" y2="1"><stop class="pcb-top" offset="0"/><stop class="pcb-bottom" offset="1"/></linearGradient>
 <linearGradient id="under" x1="0" y1="0" x2="0" y2="1"><stop stop-color="#000" stop-opacity=".7"/><stop offset="1" stop-color="#000" stop-opacity=".35"/></linearGradient>
 <linearGradient id="leg-shade"><stop stop-color="#000" stop-opacity=".25"/><stop offset=".3" stop-color="#fff" stop-opacity=".12"/><stop offset=".6" stop-color="#fff" stop-opacity="0"/><stop offset="1" stop-color="#000" stop-opacity=".45"/></linearGradient>
 <linearGradient id="glass"><stop stop-color="#9fc8e8" stop-opacity=".22"/><stop offset=".12" stop-color="#a8cce7" stop-opacity=".06"/><stop offset=".45" stop-color="#95aaa1" stop-opacity=".015"/><stop offset=".85" stop-color="#dbe9e5" stop-opacity=".055"/><stop offset="1" stop-color="#a4c9e7" stop-opacity=".24"/></linearGradient>
 <linearGradient id="glass-edge" x1="0" y1="0" x2=".8" y2="1"><stop stop-color="#aebbb4" stop-opacity=".7"/><stop offset=".3" stop-color="#69766d" stop-opacity=".3"/><stop offset=".75" stop-color="#323f37"/><stop offset="1" stop-color="#9aa79d" stop-opacity=".6"/></linearGradient>
 <linearGradient id="plastic"><stop stop-color="#121510"/><stop offset=".5" stop-color="#1c2019"/><stop offset="1" stop-color="#090c08"/></linearGradient>
 <radialGradient id="warm"><stop stop-color="#ff6a1f" stop-opacity=".5"/><stop offset=".45" stop-color="#ff5a12" stop-opacity=".2"/><stop offset="1" stop-color="#ff5a12" stop-opacity="0"/></radialGradient>
 <filter id="glow" filterUnits="userSpaceOnUse" x="-25" y="-25" width="110" height="150"><feGaussianBlur stdDeviation="2.6"/></filter>
 <filter id="aura" filterUnits="userSpaceOnUse" x="-45" y="-45" width="150" height="190"><feGaussianBlur stdDeviation="7"/></filter>
 <filter id="soft" x="-10%" y="-400%" width="120%" height="900%"><feGaussianBlur stdDeviation="8"/></filter>
 <pattern id="mesh" x="15" y="17" width="10.7" height="10.1" patternUnits="userSpaceOnUse"><path d="M0 0H10.7 M0 0V10.1" stroke="#070907" stroke-opacity=".6" stroke-width="1.4"/><path d="M.5 .5H10.7 M.5 .5V10.1" stroke="#c4c7bf" stroke-opacity=".55" stroke-width=".7"/></pattern>
 ${digitPaths.map((d, i) => `<path id="digit-${i}" d="${i === 5 ? digitPaths[2] : d}" ${i === 5 ? 'transform="translate(60 0) scale(-1 1) rotate(180 30 50)"' : ''} fill="none" stroke-linecap="round" stroke-linejoin="round"/>`).join('')}
 ${Object.entries(symbolPaths)
   .flatMap(([kind, paths]) =>
     paths.map(
       (d, i) =>
         `<path id="${kind}-${i}" d="${d}" fill="none" stroke-linecap="round" stroke-linejoin="round"/>`
     )
   )
   .join('')}
 </defs>`;
// Geometry from the KiCad design (web/board.js), 5 SVG units per millimetre.
const MM = 5,
  boardX = (980 - BOARD.width * MM) / 2,
  boardY = 71,
  boardW = BOARD.width * MM,
  boardH = BOARD.height * MM;
const at = (x, y) => [boardX + x * MM, boardY + y * MM];
function cathode(i, layer) {
  return `<g id="${layer}-${i}" transform="translate(22.5 27.5)"><use class="bloom" stroke="#ff5610" stroke-width="7" filter="url(#glow)"/><use class="wire" stroke="#ff7427" stroke-width="3.1"/><use class="core" stroke="#ffd294" stroke-width="1.2"/></g>`;
}
// Light the glass lets through: drawn above the mesh and glass, added like light.
function glow(i, layer) {
  return `<g id="${layer}-${i}-glow" class="light" transform="translate(22.5 27.5)"><use stroke="#ff4a08" stroke-width="16" stroke-opacity=".5" filter="url(#aura)"/><use stroke="#ff6a1c" stroke-width="5" stroke-opacity=".55" filter="url(#glow)"/></g>`;
}
// Tube i at its socket's centre; the drawing's own centre is (52.5, 77.5).
function tube([x, y], i) {
  const [cx, cy] = at(x, y);
  return `<g transform="translate(${cx - 52.5} ${cy - 77.5})">
 <ellipse cx="52.5" cy="80" rx="88" ry="112" fill="url(#warm)" id="halo-${i}"/>
 <path d="${bulb}" fill="#111510" stroke="#697269" stroke-opacity=".5"/>
 <rect x="14" y="16" width="77" height="123" rx="6" fill="#272a23" stroke="#5b6153" stroke-width=".9"/>
 <g stroke="#a09b82" stroke-opacity=".32" fill="none"><path d="M20 21V136 M85 21V136" stroke-width=".7"/><path d="M24 21H81 M24 136H81" stroke-width="2"/></g>
 <g id="ghosts-${i}" transform="translate(22.5 27.5)" stroke="#8e8270" stroke-opacity=".24" stroke-width=".75">${ghosts(i)}</g>
 ${cathode(i, 'old')}${cathode(i, 'new')}
 <rect x="15" y="17" width="75" height="121" rx="5" fill="url(#mesh)"/>
 <path d="M15 27.5${Array.from({ length: 7 }, (_, k) => `L${15 + (k + 0.5) * 10.7} 17L${15 + (k + 1) * 10.7} 27.5`).join('')} M15 127.5${Array.from({ length: 7 }, (_, k) => `L${15 + (k + 0.5) * 10.7} 138L${15 + (k + 1) * 10.7} 127.5`).join('')}" fill="none" stroke="#c4c7bf" stroke-opacity=".5" stroke-width=".7"/>
 <rect x="15" y="17" width="75" height="121" rx="5" fill="none" stroke="#c9ccc4" stroke-opacity=".7" stroke-width="2.2"/>
 <path d="M16 18L29 9H76L89 18 M16 137L30 147H75L89 137" fill="none" stroke="#939788" stroke-opacity=".45" stroke-width="1.4"/>
 <circle class="spacer" cx="52.5" cy="13" r="5.5"/><circle class="spacer" cx="52.5" cy="142" r="5.5"/>
 <circle cx="52.5" cy="13" r="1.6" fill="#8d9089"/><circle cx="52.5" cy="142" r="1.6" fill="#8d9089"/>
 <path d="${bulb}" fill="url(#glass)" stroke="url(#glass-edge)" stroke-width="2.4"/>
 ${glow(i, 'old')}${glow(i, 'new')}
 <path d="M7 46C5 20 20 8 43 6 M98 45V103" fill="none" stroke="#d3eaff" stroke-opacity=".42" stroke-width="2.4" stroke-linecap="round"/>
 <path d="M17 141Q51 159 87 140 M13 31Q15 16 33 12" fill="none" stroke="#b2c2b6" stroke-opacity=".24" stroke-width="2"/>
 </g>`;
}
// colon-stand.scad: a 4 x 17 mm post seen end-on, holding two lamps 10 mm apart.
function separator([x, y], index) {
  const lamp = (y, bit) =>
    `<g transform="translate(0 ${y})"><circle r="6" fill="#3a3024" stroke="#b1a18a" stroke-opacity=".45"/><circle class="colon" data-bit="${bit}" r="9" fill="#ff5a12" fill-opacity=".55" filter="url(#aura)"/><circle class="colon" data-bit="${bit}" r="4.6" fill="#ff681c" filter="url(#glow)"/><circle class="colon" data-bit="${bit}" r="2.6" fill="#ffd29b"/></g>`;
  return `<g transform="translate(${x} ${y})"><rect x="-10" y="-42.5" width="20" height="85" rx="10" fill="url(#plastic)" stroke="#353d30" stroke-width="1.2"/>${lamp(-25, 1 << (index * 2 + 1))}${lamp(25, 1 << (index * 2))}</g>`;
}
// frame.scad: 9 mm extrusion, WRAPAROUND=2 mm; top lip 2 mm, bottom lip 6 mm.
// Front projection uses 5 SVG units/mm; triangular profile extends in depth.
function sideSupport(mirrored) {
  const x = boardX - 7 * MM,
    top = boardY - 2 * MM,
    h = boardH + 8 * MM + 33;
  return `<g ${mirrored ? 'transform="translate(980 0) scale(-1 1)"' : ''}>
 <rect class="leg" x="${x}" y="${top}" width="${9 * MM}" height="${h}" stroke-width="1.2"/>
 <rect x="${x}" y="${top}" width="${9 * MM}" height="${h}" fill="url(#leg-shade)"/>
 <path d="M${x + 3} ${top + 3}V${top + h - 3} M${x + 3} ${top + 3}H${x + 42}" fill="none" stroke="#fff" stroke-opacity=".12" stroke-width="1.3"/>
 <path d="M${x + 42} ${top + 3}V${top + h - 3}" fill="none" stroke="#000" stroke-opacity=".5" stroke-width="2"/>
 </g>`;
}
/** Tracks as one path per width; `side` is front (B.Cu, facing you) or back (seen through bare board). */
function tracks(side, cls) {
  const byWidth = new Map();
  for (const [x1, y1, x2, y2, w] of BOARD.tracks[side]) {
    const [a, b] = at(x1, y1),
      [c, d] = at(x2, y2);
    byWidth.set(
      w,
      (byWidth.get(w) || '') + `M${a.toFixed(1)} ${b.toFixed(1)}L${c.toFixed(1)} ${d.toFixed(1)}`
    );
  }
  return [...byWidth]
    .map(([w, d]) => `<path class="${cls}" d="${d}" stroke-width="${w * MM}"/>`)
    .join('');
}
function pads() {
  return BOARD.pads
    .map(([x, y, shape, w, h, drill]) => {
      const [cx, cy] = at(x, y),
        pw = w * MM,
        ph = h * MM,
        hole = drill
          ? `<circle cx="${cx}" cy="${cy}" r="${(drill * MM) / 2}" fill="#060706"/>`
          : '';
      const pad =
        shape === 'c'
          ? `<circle class="pad" cx="${cx}" cy="${cy}" r="${pw / 2}"/>`
          : `<rect class="pad" x="${cx - pw / 2}" y="${cy - ph / 2}" width="${pw}" height="${ph}" rx="${shape === 'o' ? Math.min(pw, ph) / 2 : 0}"/>`;
      return pad + hole;
    })
    .join('');
}
/** К155ИД1 drivers: DIP-16 lying flat, pins in two rows 7.62 mm apart. */
function chip([x, y]) {
  const [cx, cy] = at(x, y),
    w = 20.3 * MM,
    h = 6.4 * MM;
  const pins = Array.from({ length: 8 }, (_, k) => {
    const px = cx + (k - 3.5) * 2.54 * MM;
    return `<path d="M${px} ${cy - 3.81 * MM}V${cy - h / 2} M${px} ${cy + h / 2}V${cy + 3.81 * MM}" stroke="#b8bab4" stroke-width="${0.5 * MM}"/>`;
  }).join('');
  return `${pins}<rect x="${cx - w / 2}" y="${cy - h / 2}" width="${w}" height="${h}" rx="2" fill="#0b0c0b" stroke="#2c2e2b"/><circle cx="${cx - w / 2 + 6}" cy="${cy}" r="2.4" fill="#050505"/><text x="${cx}" y="${cy + 2}" text-anchor="middle" fill="#6d706a" font-size="6" font-family="monospace">К155ИД1</text>`;
}
/** Axial resistors, standing between pads 7.62 mm apart. */
function resistor([x, y, , vertical]) {
  const [cx, cy] = at(x, y),
    long = 6.3 * MM,
    wide = 2.5 * MM;
  const [w, h] = vertical ? [wide, long] : [long, wide];
  const lead = vertical
    ? `M${cx} ${cy - 3.81 * MM}V${cy + 3.81 * MM}`
    : `M${cx - 3.81 * MM} ${cy}H${cx + 3.81 * MM}`;
  const bands = [0.22, 0.36, 0.5, 0.75]
    .map((t, k) => {
      const color = ['#7a4a1c', '#111', '#c9452b', '#b5923a'][k];
      return vertical
        ? `<rect x="${cx - w / 2}" y="${cy - h / 2 + t * h - 1.2}" width="${w}" height="2.4" fill="${color}"/>`
        : `<rect x="${cx - w / 2 + t * w - 1.2}" y="${cy - h / 2}" width="2.4" height="${h}" fill="${color}"/>`;
    })
    .join('');
  return `<path d="${lead}" stroke="#b8bab4" stroke-width="${0.6 * MM}"/><rect x="${cx - w / 2}" y="${cy - h / 2}" width="${w}" height="${h}" rx="${wide / 2}" fill="#4f84b8"/>${bands}`;
}
/** TO-92 transistors: a small black flat-faced body over three leads. */
function transistor([x, y]) {
  const [cx, cy] = at(x, y);
  return `<rect x="${cx - 2 * MM}" y="${cy - 2.6 * MM}" width="${4 * MM}" height="${5.2 * MM}" rx="${1.6 * MM}" fill="#101110" stroke="#2c2e2b"/>`;
}
/** Right-angle pin headers sit behind the board: only their pins show, between its bottom
 * edge and the sockets on the driver board. */
function header([x, y]) {
  const n = BOARD.pads.filter(([px, py]) => Math.abs(py - y) < 0.1 && Math.abs(px - x) < 9).length;
  const [cx] = at(x, y),
    edge = boardY + boardH;
  return Array.from({ length: n }, (_, k) => {
    const px = cx + (k - (n - 1) / 2) * 2.54 * MM;
    return `<path d="M${px} ${edge}V${edge + 6}" stroke="#bfc1bb" stroke-width="${0.64 * MM}"/>`;
  }).join('');
}
/** Upright socket strips on the driver board, under the board's bottom edge. */
function socket([x, n]) {
  const [cx] = at(x, 0),
    w = n * 2.54 * MM,
    top = boardY + boardH + 5;
  const holes = Array.from({ length: n }, (_, k) => {
    const px = cx + (k - (n - 1) / 2) * 2.54 * MM;
    return `<rect x="${px - 2}" y="${top + 2}" width="4" height="3" fill="#000"/>`;
  }).join('');
  return `<rect x="${cx - w / 2}" y="${top}" width="${w}" height="${8.5 * MM - 12}" rx="1.5" fill="#101110" stroke="#2c2e2b"/><path d="M${cx - w / 2 + 2} ${top + 1.5}H${cx + w / 2 - 2}" stroke="#fff" stroke-opacity=".1"/>${holes}`;
}
/** Colon lamps in pairs, top then bottom, left to right. */
function colonStands() {
  const c = BOARD.parts.colons;
  const stands = [];
  for (let k = 0; k + 1 < c.length; k += 2) stands.push(at(c[k][0], (c[k][1] + c[k + 1][1]) / 2));
  return stands.map(separator).join('');
}
svg.innerHTML =
  defs +
  `<ellipse cx="490" cy="${boardY + boardH + 48}" rx="415" ry="10" fill="#000" opacity=".8" filter="url(#soft)"/>
 <g id="lower-pcb"><path class="pcb-face" d="M${boardX + 7} ${boardY + boardH}H${boardX + boardW - 7}V${boardY + boardH + 33}H${boardX + 7}Z"/><path class="pcb-side" d="M${boardX + 7} ${boardY + boardH + 33}H${boardX + boardW - 7}V${boardY + boardH + 39}H${boardX + 7}Z"/><path d="M${boardX + 7} ${boardY + boardH}H${boardX + boardW - 7}V${boardY + boardH + 39}H${boardX + 7}Z" fill="url(#under)"/></g>
 <rect class="pcb-face" x="${boardX}" y="${boardY}" width="${boardW}" height="${boardH}" rx="3" fill="url(#pcb)"/>
 <g fill="none" stroke-linecap="round" stroke-linejoin="round">${tracks('back', 'trace-back')}${tracks('front', 'trace')}<g transform="translate(-.5 -.6)">${tracks('front', 'trace-sheen')}</g></g>
 ${BOARD.parts.sockets.map(socket).join('')}
 ${pads()}
 ${BOARD.parts.resistors.map(resistor).join('')}${BOARD.parts.transistors.map(transistor).join('')}
 ${BOARD.parts.headers.map(header).join('')}${BOARD.parts.chips.map(chip).join('')}
 ${BOARD.parts.tubes.map(tube).join('')}${colonStands()}
 ${sideSupport(false)}${sideSupport(true)}
 <text class="silk" x="490" y="${boardY + boardH - 6}" font-family="monospace" font-size="5.5" letter-spacing="2.5" text-anchor="middle">NIXIESP12</text>`;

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
  ['humidity', 'number', 'Humidity', 5],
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
$('location-picker').addEventListener('toggle', loadMap);
/** The map script loads with the settings, so the clock page itself stays light. */
async function loadMap() {
  if (menu.hidden || !$('location-picker').open || mapLoading || locationPicker) return;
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
    $('location-status').textContent = 'Map unavailable. Search for a place instead.';
  } finally {
    mapLoading = false;
  }
}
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
// How this clock is built: only for the picture, so it is kept in this browser.
const appearanceKeys = ['board', 'legs', 'spacers'];
function loadAppearance() {
  let saved = {};
  try {
    saved = JSON.parse(localStorage.getItem('nixie-appearance')) || {};
  } catch (error) {}
  for (const key of appearanceKeys) {
    const select = $(`look-${key}`);
    if ([...select.options].some((o) => o.value === saved[key])) select.value = saved[key];
    svg.dataset[key] = select.value;
  }
}
for (const key of appearanceKeys)
  $(`look-${key}`).addEventListener('change', () => {
    svg.dataset[key] = $(`look-${key}`).value;
    try {
      localStorage.setItem(
        'nixie-appearance',
        JSON.stringify(Object.fromEntries(appearanceKeys.map((k) => [k, $(`look-${k}`).value])))
      );
    } catch (error) {}
  });
loadAppearance();
// Time sync interval slider: positions map to these hours; 0 means once per boot.
const ntpIntervals = [1, 4, 12, 24, 72, 168, 0];
const ntpLabels = ['1 h', '4 h', '12 h', '24 h', '3 days', '1 week', 'never'];
$('ntp-interval').addEventListener(
  'input',
  () => ($('ntp-interval-value').textContent = ntpLabels[$('ntp-interval').value])
);
function loadConfig(c) {
  for (const [key, value] of Object.entries(c))
    if ($(key)) {
      $(key).value = value;
      $(key).dispatchEvent(new Event('input'));
    }
  $('timezone-from-location').checked = c.timezone_from_location;
  $('dst').value = c.dst;
  $('cathode-cycle').checked = c.cathode_cycle;
  $('cathode-one-tube').checked = c.cathode_one_tube;
  $('ntp-interval').value = Math.max(0, ntpIntervals.indexOf(c.ntp_interval_hours));
  $('ntp-interval').dispatchEvent(new Event('input'));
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
  c.name = $('name').value.trim();
  c.blink = $('blink').value;
  c.ntp_server = $('ntp_server').value.trim();
  c.ntp_interval_hours = ntpIntervals[$('ntp-interval').value];
  c.tubes = $('tubes').value;
  c.cathode_cycle = $('cathode-cycle').checked;
  c.cathode_one_tube = $('cathode-one-tube').checked;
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
  if (locationPicker && !timezoneCache.has(key)) {
    // Offline first: the timezone of the nearest listed place.
    timezonePending = true;
    $('timezone-status').textContent = 'Detecting timezone…';
    locationPicker.timezoneAt(lat, lon).then(
      (zone) => {
        if (token !== timezoneToken) return;
        timezonePending = false;
        if (zone) {
          timezoneCache.set(key, zone);
          applyTimezone(zone, token);
        } else lookupTimezone(lat, lon, key, token);
      },
      () => {
        if (token === timezoneToken) lookupTimezone(lat, lon, key, token);
      }
    );
    return;
  }
  lookupTimezone(lat, lon, key, token);
}
/** Ask Open-Meteo for the timezone at a point, when the place list has nothing near. */
function lookupTimezone(lat, lon, key, token) {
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
  if (id === 'location-query' || id.startsWith('look-')) return;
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
/** On the setup AP there is no internet time: lend the device this browser's clock. */
let timeOffered = -Infinity;
function offerTime(next) {
  if (next.health.time_synced || performance.now() - timeOffered < 5000) return;
  timeOffered = performance.now();
  api('/api/time', { epoch_ms: Date.now() }).catch(() => {});
}
function accept(next) {
  offerTime(next);
  document.title = next.config.name ? `${next.config.name} · Nixie` : 'Nixie';
  // Wi-Fi setup comes first while the clock has no network, last once it is connected.
  const wifi = $('wifi-panel');
  if (next.health.connected) $('menu').insertBefore(wifi, $('menu').querySelector('footer'));
  else $('menu-head').after(wifi);
  // Without a network the clock needs setting up: show the settings straight away.
  if (!menuShown && !next.health.connected) setMenu(true);
  menuShown = true;
  $('hostname-hint').textContent = next.health.hostname
    ? `On the network as ${next.health.hostname}`
    : '';
  if (state && next.uptime_ms < state.uptime_ms && waitingVersion) {
    waitingVersion = 0;
    dirty = true;
    retry();
  }
  state = next;
  received = performance.now();
  config = next.config;
  setTubes(next.config.tubes);
  showCathodeTest(next.cathode_test);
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
      ? `${(reading.value_centi / 100).toFixed(1)} °C · ${Math.max(0, Math.floor((next.epoch_seconds - reading.sampled_at) / 60))} min old${fresh ? '' : ' · expired'}`
      : next.weather.error || 'Waiting for first reading…';
  render();
}
/** What each tube shows, as text: digits, or the IN-15 symbols. */
function shown(digits) {
  return digits
    .split('')
    .map((d, i) => (d === ' ' || tubeKinds[i] === 'digit' ? d : symbolNames[tubeKinds[i]][d]));
}
function setTubes(tubes) {
  const kinds = Array(6).fill('digit');
  if (tubes === 'in15_seconds') kinds.splice(4, 2, 'a', 'b');
  if (kinds.join() === tubeKinds.join()) return;
  tubeKinds = kinds;
  for (let i = 0; i < 6; i++) $(`ghosts-${i}`).innerHTML = ghosts(i);
  showCathodeButtons();
}
// Anti-poisoning: run the cycle, or hold one driver digit on every tube.
function showCathodeButtons() {
  $('cathode-digits').replaceChildren(
    ...Array.from({ length: 10 }, (_, d) => {
      const button = document.createElement('button');
      button.type = 'button';
      button.className = 'secondary';
      button.dataset.digit = d;
      button.textContent = d;
      button.title =
        tubeKinds[4] === 'a' ? `IN-15A ${symbolNames.a[d]}, IN-15B ${symbolNames.b[d]}` : '';
      button.onclick = () => cathodeTest({ run: true, hold: d });
      return button;
    })
  );
}
showCathodeButtons();
function cathodeTest(body) {
  api('/api/display/test', body).catch(
    (error) => ($('cathode-status').textContent = error.message)
  );
}
$('cathode-run').onclick = () => cathodeTest({ run: true });
$('cathode-stop').onclick = () => cathodeTest({ run: false });
function showCathodeTest(test) {
  for (const b of $('cathode-digits').children)
    b.classList.toggle('on', test?.hold === Number(b.dataset.digit));
  if (!test) {
    $('cathode-status').textContent = '';
    return;
  }
  let what = test.hold === null ? 'Sweeping every cathode' : `Holding ${test.hold} on every tube`;
  if (test.hold !== null && tubeKinds[4] === 'a')
    what += ` (IN-15A ${symbolNames.a[test.hold]}, IN-15B ${
      symbolNames.b[test.hold] === '?' ? 'an internal connection' : symbolNames.b[test.hold]
    })`;
  $('cathode-status').textContent = `${what}, until stopped.`;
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
      for (const g of [$(`${layer}-${i}`), $(`${layer}-${i}-glow`)]) {
        g.style.opacity = digit === ' ' ? 0 : brightness * amount;
        if (digit !== ' ') for (const use of g.children) use.setAttribute('href', glyph(i, digit));
      }
    }
    $('halo-' + i).style.opacity = brightness;
    // The anti-poisoning sweep lights every cathode in turn, faster than the eye.
    $(`ghosts-${i}`).classList.toggle('sweep', Boolean(f.sweep && f.sweep.hold === null));
  }
  for (const lamp of document.querySelectorAll('.colon'))
    lamp.style.opacity = brightness * (f.colons & Number(lamp.dataset.bit) ? 1 : 0);
  $('clock').setAttribute(
    'aria-label',
    `${f.source} ${f.negative ? 'negative ' : ''}${shown(f.digits).join(' ')} ${f.unit}; brightness ${percent} percent`
  );
  $('display-text').textContent = shown(f.digits).join('');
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
    // The live stream holds a connection for as long as it is open, and the setup AP has
    // only two: open it once the page and its other requests have finished.
    await loadTimezones();
    if (document.readyState !== 'complete')
      await new Promise((resolve) => addEventListener('load', resolve, { once: true }));
    subscribe();
  } catch (error) {
    message(error.message, true);
    setTimeout(start, 3000);
  }
}
start();
