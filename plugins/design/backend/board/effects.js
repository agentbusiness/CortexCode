/*
 * Fills and effects: three sections of the style box (Fill, Line, Effects).
 *
 * Everything is chosen by swatch, by named step or by dragging, and ends as set_style Ops on the
 * selected parts (through board.editor.applyProps), so a mockup stays plain HTML and CSS:
 *
 *   solid            background-color
 *   linear           background-image: linear-gradient(<angle>deg, <colour> <place>%, …)
 *   radial           background-image: radial-gradient(circle at <x>% <y>%, …)
 *   conic            background-image: conic-gradient(from <angle>deg at <x>% <y>%, …)
 *   mesh             several radial-gradient layers, each a colour fading out round its own point
 *   picture          background-image: url("data:…") with background-size, -position and -repeat
 *   pattern          a procedural fill drawn ONCE on a canvas and kept as a data URL, so the
 *                    screen needs no script to show it
 *   line             border-style, border-width
 *   effects          box-shadow (outer and inner), filter, backdrop-filter, opacity
 *
 * Colours are the project's tokens (board.editor.stepsFor). A drag (the angle dial, a colour stop,
 * a point on the part, the picture inside its box) is shown on the page while the pointer is down
 * and written as one step when it is let go. What a fill is, is read back from the part's own
 * style; two custom properties keep what a picture cannot say: `--cx-fill` (mesh, or which
 * pattern) and `--cx-fill-a` / `--cx-fill-b` (a pattern's two colours).
 */

const SVG_NS = 'http://www.w3.org/2000/svg';
const KINDS = [['solid', 'Solid'], ['linear', 'Linear'], ['radial', 'Radial'], ['conic', 'Conic'], ['mesh', 'Mesh'], ['image', 'Picture'], ['shader', 'Pattern']];
const KIND_WORDS = { solid: 'a solid colour', linear: 'a linear gradient', radial: 'a radial gradient', conic: 'a conic gradient', mesh: 'a mesh gradient', image: 'a picture', shader: 'a pattern' };
const ZOOMS = [1, 1.5, 2];
const TILES = [48, 96, 192];
const SPREADS = [['Tight', 40], ['Regular', 60], ['Wide', 85]];
const MESH_SPOTS = [[22, 24], [78, 30], [50, 84], [84, 78], [16, 76], [50, 18]];
const LONGEST_SIDE = 1600;             // a larger picture is made smaller before it is kept
const OUTER_SHADOWS = { Soft: '0 1px 2px rgba(0,0,0,.14)', Lifted: '0 4px 12px rgba(0,0,0,.16)', Floating: '0 14px 36px rgba(0,0,0,.22)' };
const INNER_SHADOWS = [['Off', ''], ['Light', 'inset 0 1px 2px rgba(0,0,0,.18)'], ['Strong', 'inset 0 2px 8px rgba(0,0,0,.34)']];
const LAYER_BLURS = [['Off', ''], ['Light', 'blur(2px)'], ['Strong', 'blur(8px)']];
const BACK_BLURS = [['Off', ''], ['Light', 'blur(6px)'], ['Strong', 'blur(18px)']];
const OPACITIES = [['Solid', 1], ['Soft', 0.72], ['Faint', 0.44], ['Ghost', 0.16]];
const LINE_STYLES = [['None', 'none'], ['Solid', 'solid'], ['Dashed', 'dashed'], ['Dotted', 'dotted']];
const LINE_WEIGHTS = [['Hairline', 1], ['Regular', 2], ['Bold', 4]];
const CLEAR_FILL = { 'background-image': '', 'background-size': '', 'background-position': '', 'background-repeat': '', '--cx-fill': '', '--cx-fill-a': '', '--cx-fill-b': '' };

/* The patterns: each has named variations; `full` ones are drawn at the part's own shape. */
const SHADERS = {
  grain: { title: 'Grain', variants: [['Soft', 0.07], ['Regular', 0.14], ['Heavy', 0.26]] },
  dots: { title: 'Dots', variants: [['Fine', 8], ['Regular', 14], ['Bold', 24]] },
  lines: { title: 'Lines', variants: [['Level', 'level'], ['Slant', 'slant'], ['Cross', 'cross']] },
  waves: { title: 'Waves', variants: [['Calm', 3], ['Rolling', 6], ['Steep', 10]] },
  noise: { title: 'Noise', full: true, variants: [['Soft', 1.4], ['Marbled', 3], ['Dense', 6]] },
  glow: { title: 'Glow', full: true, variants: [['Centre', [0.5, 0.5]], ['Corner', [0.12, 0.1]], ['Low', [0.5, 1.05]]] },
};

// ─── reading and writing CSS values ─────────────────────────────────────────

function splitTop(text, sep) {
  const out = [];
  let depth = 0, quote = '', from = 0;
  for (let i = 0; i < text.length; i++) {
    const ch = text[i];
    if (quote) { if (ch === quote) quote = ''; continue; }
    if (ch === '"' || ch === "'") quote = ch;
    else if (ch === '(') depth++;
    else if (ch === ')') depth = Math.max(0, depth - 1);
    else if (ch === sep && !depth) { out.push(text.slice(from, i)); from = i + 1; }
  }
  out.push(text.slice(from));
  return out;
}

const words = (text) => splitTop(String(text).trim(), ' ').map((s) => s.trim()).filter(Boolean);
const whole = (n) => Math.round(n);
const turn = (deg) => ((whole(deg) % 360) + 360) % 360;

function toDegrees(text) {
  const m = /^(-?[\d.]+)(deg|turn|rad|grad)$/i.exec(String(text).trim());
  if (!m) return NaN;
  const n = parseFloat(m[1]);
  const unit = m[2].toLowerCase();
  return unit === 'deg' ? n : unit === 'turn' ? n * 360 : unit === 'rad' ? (n * 180) / Math.PI : n * 0.9;
}

const SIDES = { top: 0, right: 90, bottom: 180, left: 270 };

/** "to right" → 90, "to bottom left" → 225. */
function sideAngle(text) {
  const named = words(text.replace(/^to\s+/i, '')).map((w) => w.toLowerCase()).filter((w) => w in SIDES);
  if (!named.length) return 180;
  if (named.length === 1) return SIDES[named[0]];
  const [a, b] = named.map((w) => SIDES[w]);
  // the two sides of a corner are a quarter turn apart; top and left meet across zero
  return Math.abs(a - b) === 270 ? 315 : (a + b) / 2;
}

/** "30% 70%", "center", "left top" → [x, y] in percent. */
function parsePosition(text) {
  const named = { left: [0, null], right: [100, null], top: [null, 0], bottom: [null, 100], center: [null, null] };
  let x = null, y = null;
  const parts = words(String(text || ''));
  parts.forEach((part, i) => {
    const key = part.toLowerCase();
    if (key in named) {
      if (named[key][0] != null) x = named[key][0];
      if (named[key][1] != null) y = named[key][1];
      return;
    }
    const n = parseFloat(part);
    if (!Number.isFinite(n) || !/%$/.test(part)) return;
    if (i === 0 && x == null) x = n; else if (y == null) y = n;
  });
  return [x == null ? 50 : x, y == null ? 50 : y];
}

/** One gradient function as {type, angle, cx, cy, stops: [{color, pos}]}, or null for anything else. */
function parseGradient(layer) {
  const m = /^(linear|radial|conic)-gradient\(([\s\S]*)\)$/i.exec(String(layer).trim());
  if (!m) return null;
  const type = m[1].toLowerCase();
  const args = splitTop(m[2], ',').map((s) => s.trim()).filter(Boolean);
  let angle = type === 'linear' ? 180 : 0, cx = 50, cy = 50;
  const head = args[0] || '';
  if (type === 'linear') {
    if (Number.isFinite(toDegrees(head))) { angle = toDegrees(head); args.shift(); }
    else if (/^to\s/i.test(head)) { angle = sideAngle(head); args.shift(); }
  } else if (/(^|\s)at\s|^from\s|^(circle|ellipse|closest|farthest)/i.test(head)) {
    const from = /from\s+(-?[\d.]+(?:deg|turn|rad|grad))/i.exec(head);
    if (from) angle = toDegrees(from[1]);
    const at = /(?:^|\s)at\s+(.+)$/i.exec(head);
    if (at) [cx, cy] = parsePosition(at[1]);
    args.shift();
  }
  const stops = args.map((arg) => {
    const parts = words(arg);
    let pos = null;
    while (parts.length > 1 && /^-?[\d.]+(%|deg)$/i.test(parts[parts.length - 1])) {
      const last = parts.pop();
      pos = /deg$/i.test(last) ? parseFloat(last) / 3.6 : parseFloat(last);
    }
    return { color: parts.join(' '), pos };
  }).filter((s) => s.color);
  if (stops.length < 2) return null;
  // stops written without a place are spread evenly between their neighbours
  if (stops[0].pos == null) stops[0].pos = 0;
  if (stops[stops.length - 1].pos == null) stops[stops.length - 1].pos = 100;
  for (let i = 1; i < stops.length - 1; i++) {
    if (stops[i].pos != null) continue;
    let j = i;
    while (stops[j].pos == null) j++;
    const from = stops[i - 1].pos, step = (stops[j].pos - from) / (j - i + 1);
    for (let k = i; k < j; k++) stops[k].pos = from + step * (k - i + 1);
  }
  return { type, angle: turn(angle), cx: whole(cx), cy: whole(cy), stops: stops.map((s) => ({ color: s.color, pos: Math.min(100, Math.max(0, whole(s.pos))) })) };
}

const isClear = (color) => /^(transparent|rgba\(\s*0\s*,\s*0\s*,\s*0\s*,\s*0\s*\))$/i.test(String(color).trim());
const ordered = (stops) => stops.map((s, i) => ({ s, i })).sort((a, b) => a.s.pos - b.s.pos || a.i - b.i).map((x) => x.s);
const stopList = (stops, paint = (c) => c) => ordered(stops).map((s) => `${paint(s.color)} ${whole(s.pos)}%`).join(', ');

function gradientCss(fill) {
  if (fill.kind === 'linear') return `linear-gradient(${turn(fill.angle)}deg, ${stopList(fill.stops)})`;
  if (fill.kind === 'radial') return `radial-gradient(circle at ${whole(fill.cx)}% ${whole(fill.cy)}%, ${stopList(fill.stops)})`;
  if (fill.kind === 'conic') return `conic-gradient(from ${turn(fill.angle)}deg at ${whole(fill.cx)}% ${whole(fill.cy)}%, ${stopList(fill.stops)})`;
  return fill.points.map((p) => `radial-gradient(circle at ${whole(p.x)}% ${whole(p.y)}%, ${p.color} 0%, transparent ${whole(p.spread)}%)`).join(', ');
}

// ─── patterns, drawn once ───────────────────────────────────────────────────

/** A small repeatable random source, so the same pattern is the same picture every time. */
function randomFrom(seed) {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6D2B79F5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const mix = (a, b, t) => [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t];
const ease = (t) => t * t * (3 - 2 * t);
const rgb = (c) => `rgb(${whole(c[0])}, ${whole(c[1])}, ${whole(c[2])})`;

function canvasOf(w, hgt) {
  const canvas = document.createElement('canvas');
  canvas.width = Math.max(1, whole(w));
  canvas.height = Math.max(1, whole(hgt));
  return { canvas, ctx: canvas.getContext('2d') };
}

/** Smooth noise in [0, 1]: random values on a lattice, eased between, a few octaves summed. */
function noiseField(seed) {
  const rand = randomFrom(seed);
  const SIZE = 64;
  const lattice = new Float32Array(SIZE * SIZE);
  for (let i = 0; i < lattice.length; i++) lattice[i] = rand();
  const at = (x, y) => lattice[(((y % SIZE) + SIZE) % SIZE) * SIZE + (((x % SIZE) + SIZE) % SIZE)];
  const smooth = (x, y) => {
    const x0 = Math.floor(x), y0 = Math.floor(y);
    const fx = ease(x - x0), fy = ease(y - y0);
    const top = at(x0, y0) + (at(x0 + 1, y0) - at(x0, y0)) * fx;
    const bottom = at(x0, y0 + 1) + (at(x0 + 1, y0 + 1) - at(x0, y0 + 1)) * fx;
    return top + (bottom - top) * fy;
  };
  return (x, y) => (smooth(x, y) * 4 + smooth(x * 2 + 17, y * 2 + 5) * 2 + smooth(x * 4 + 3, y * 4 + 29)) / 7;
}

/**
 * Draw one pattern with two colours. Answers the style it is kept as: {url, size, repeat}.
 * `a` is the figure's colour and `b` the ground's, both [r, g, b]; `box` is the part's size.
 */
function drawShader(name, variant, a, b, box) {
  const value = SHADERS[name].variants[variant][1];
  if (name === 'grain') {
    const { canvas, ctx } = canvasOf(96, 96);
    const image = ctx.createImageData(96, 96);
    const rand = randomFrom(7);
    for (let i = 0; i < 96 * 96; i++) {
      const n = rand();
      const c = mix(b, a, Math.min(1, n * n * value * 4));
      image.data[i * 4] = c[0]; image.data[i * 4 + 1] = c[1]; image.data[i * 4 + 2] = c[2]; image.data[i * 4 + 3] = 255;
    }
    ctx.putImageData(image, 0, 0);
    return { url: canvas.toDataURL('image/png'), size: '96px 96px', repeat: 'repeat' };
  }
  if (name === 'dots' || name === 'lines' || name === 'waves') {
    // drawn at twice the size they are shown, so they stay crisp on a dense display
    const tw = name === 'dots' ? value : name === 'waves' ? 48 : 12;
    const th = name === 'dots' ? value : name === 'waves' ? value * 2 + 10 : 12;
    const { canvas, ctx } = canvasOf(tw * 2, th * 2);
    ctx.scale(2, 2);
    ctx.fillStyle = rgb(b);
    ctx.fillRect(0, 0, tw, th);
    ctx.fillStyle = rgb(a);
    ctx.strokeStyle = rgb(a);
    ctx.lineWidth = 1;
    if (name === 'dots') {
      ctx.beginPath();
      ctx.arc(tw / 2, th / 2, tw * 0.17, 0, Math.PI * 2);
      ctx.fill();
    } else if (name === 'lines') {
      ctx.beginPath();
      if (value === 'level') { ctx.moveTo(0, th / 2); ctx.lineTo(tw, th / 2); }
      // each diagonal is drawn three times, one tile apart, so the tile's edges meet
      if (value === 'slant' || value === 'cross') for (const k of [-1, 0, 1]) { ctx.moveTo(k * tw, th); ctx.lineTo(k * tw + tw, 0); }
      if (value === 'cross') for (const k of [-1, 0, 1]) { ctx.moveTo(k * tw, 0); ctx.lineTo(k * tw + tw, th); }
      ctx.stroke();
    } else {
      ctx.lineWidth = 1.25;
      ctx.beginPath();
      for (let x = -2; x <= tw + 2; x++) {
        const y = th / 2 + Math.sin((x / tw) * Math.PI * 2) * value;
        if (x === -2) ctx.moveTo(x, y); else ctx.lineTo(x, y);
      }
      ctx.stroke();
    }
    return { url: canvas.toDataURL('image/png'), size: `${tw}px ${th}px`, repeat: 'repeat' };
  }
  // noise and glow follow the part's own shape and are stretched over it
  const W = 240;
  const H = Math.min(480, Math.max(60, whole((W * (box.h || 1)) / (box.w || 1))));
  const { canvas, ctx } = canvasOf(W, H);
  const image = ctx.createImageData(W, H);
  const rand = randomFrom(11);
  const field = name === 'noise' ? noiseField(23) : null;
  const reach = 0.78 * Math.max(W, H);
  for (let y = 0; y < H; y++) {
    for (let x = 0; x < W; x++) {
      let t;
      if (name === 'noise') {
        const u = (x / W) * value, v = (y / W) * value;
        t = field(u, v);
        // the middle variation folds the field into bands
        if (variant === 1) t = 0.5 + 0.5 * Math.sin((u * 0.8 + t * 3.2) * Math.PI);
        t = ease(Math.min(1, Math.max(0, (t - 0.2) / 0.6)));
      } else {
        const d = Math.hypot(x - value[0] * W, y - value[1] * H);
        t = ease(Math.min(1, Math.max(0, 1 - d / reach)));
      }
      const c = mix(b, a, t);
      const dither = (rand() - 0.5) * 3;           // a little noise, so the steps of a slow fade do not show
      const i = (y * W + x) * 4;
      image.data[i] = c[0] + dither; image.data[i + 1] = c[1] + dither; image.data[i + 2] = c[2] + dither; image.data[i + 3] = 255;
    }
  }
  ctx.putImageData(image, 0, 0);
  return { url: canvas.toDataURL('image/jpeg', 0.92), size: '100% 100%', repeat: 'no-repeat' };
}

// ─── the board's own chrome for these sections ──────────────────────────────

const STYLE_ID = 'cx-effects-style';
const CSS = `
.cx-sec{margin-top:10px;padding-top:2px;border-top:1px solid var(--rule);}
.cx-fold{display:flex;align-items:center;gap:7px;width:100%;height:22px;padding:0;border:0;background:transparent;cursor:pointer;text-align:left;}
.cx-fold:hover .ap{color:var(--ink);}
.cx-fold .ap:last-child{margin-left:auto;}
.cx-choices{display:flex;flex-wrap:wrap;margin-top:8px;border-top:1px solid var(--rule-2);border-left:1px solid var(--rule-2);}
.cx-choices button{height:22px;padding:0 7px;border:0;border-right:1px solid var(--rule-2);border-bottom:1px solid var(--rule-2);background:transparent;color:var(--ink-3);
  font-family:var(--font-apparatus);font-size:9.5px;font-weight:600;letter-spacing:.1em;text-transform:uppercase;cursor:pointer;white-space:nowrap;}
.cx-choices button:hover{color:var(--ink);}
.cx-choices button[aria-pressed="true"]{color:var(--rubric);box-shadow:inset 0 -1px 0 var(--rubric);}
.cx-fx-stops{position:relative;height:36px;margin:10px 5px 0;touch-action:none;}
.cx-fx-bar{position:absolute;left:0;right:0;top:0;height:16px;border:1px solid var(--rule-2);cursor:copy;}
.cx-fx-stop{position:absolute;top:21px;width:11px;height:11px;margin-left:-5.5px;padding:0;border:1px solid var(--rule-2);cursor:ew-resize;touch-action:none;}
.cx-fx-stop::before{content:"";position:absolute;left:4px;top:-6px;width:1px;height:5px;background:var(--rule-2);}
.cx-fx-stop.on{outline:1px solid var(--rubric);outline-offset:2px;}
.cx-fx-stop.on::before{background:var(--rubric);}
.cx-fx-stop.off{opacity:.25;}
.cx-fx-dial{position:relative;width:40px;height:40px;flex:0 0 40px;border:1px solid var(--rule-2);cursor:grab;touch-action:none;}
.cx-fx-dial::after{content:"";position:absolute;left:17px;top:17px;width:5px;height:5px;box-shadow:inset 0 0 0 1px var(--ink-3);}
.cx-fx-dial i{position:absolute;left:19px;top:4px;width:1px;height:16px;background:var(--rubric);transform-origin:50% 100%;}
.cx-fx-dial i::before{content:"";position:absolute;left:-2px;top:-2px;width:5px;height:5px;background:var(--rubric);}
.cx-fx-hint{display:block;margin-top:8px;line-height:1.45;}
.cx-fx-drop{margin-top:8px;padding:9px;border:1px dashed var(--rule-2);display:flex;align-items:center;gap:8px;flex-wrap:wrap;}
.cx-fx-drop.over{border-color:var(--rubric);background:var(--rubric-wash);}
.cx-fx-dots{display:flex;gap:6px;flex-wrap:wrap;}
.cx-fx-pt{position:absolute;width:9px;height:9px;padding:0;border:1px solid var(--rubric);background:var(--ground);cursor:move;touch-action:none;}
.cx-fx-pt.on{background:var(--rubric);}
.cx-fx-pt.off{opacity:.25;}
.cx-fx-crop{position:absolute;padding:0;border:1px dashed var(--rubric);background:transparent;cursor:grab;touch-action:none;}
`;

function addStyles() {
  if (document.getElementById(STYLE_ID)) return;
  const node = document.createElement('style');
  node.id = STYLE_ID;
  node.textContent = CSS;
  document.head.appendChild(node);
}

function readAsDataUrl(file) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = () => reject(reader.error || new Error('The file could not be read.'));
    reader.readAsDataURL(file);
  });
}

function loadPicture(url) {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error('That file is not a picture this board can show.'));
    img.src = url;
  });
}

// ─── install ────────────────────────────────────────────────────────────────

export function install(board) {
  if (!board.editor) return;
  const { h, place, clamp, partId } = board.util;
  const state = board.state;
  const editor = board.editor;
  addStyles();

  const ui = {
    open: { fill: false, line: false, effects: false },
    key: '',              // the part the sections were last drawn for
    stop: 0,              // the chosen colour stop of a gradient
    point: 0,             // the chosen point of a mesh
    slot: 'a',            // which of a pattern's two colours the swatches set
    crop: false,          // is the picture being moved inside its box
    pending: '',          // a kind picked that has nothing to show yet (a picture before its file)
  };
  let fill = { kind: 'solid' };   // the fill of the first selected part, as it is edited
  let subject = null;             // {frame, el}: whose fill that is
  let live = null;                // styles shown on the page during a drag: Map of element → what it had
  const sizes = new Map();        // a picture's url → {w, h}

  // ─── colours ──────────────────────────────────────────────────────────────

  const probe = document.createElement('span');
  probe.hidden = true;
  document.body.appendChild(probe);

  /** A value as the browser writes it back, so two ways of writing one thing compare equal. */
  function normal(prop, value) {
    probe.style.removeProperty(prop);
    if (value) probe.style.setProperty(prop, value);
    return probe.style.getPropertyValue(prop);
  }

  function palette(frame) {
    const colors = editor.stepsFor(frame).colors.slice(0, 28);
    return colors.length ? colors : [{ label: 'Ink', css: '#15181B', value: '#15181B' }, { label: 'Paper', css: '#FFFFFF', value: '#FFFFFF' }];
  }

  /** A colour as it is written in the screen (maybe var(--token)), as a colour this page can paint. */
  function shown(frame, color) {
    const text = String(color || '').trim();
    const known = palette(frame).find((sw) => sw.css === text);
    if (known) return known.value;
    const ref = /^var\(\s*(--[\w-]+)\s*(?:,[\s\S]*)?\)$/.exec(text);
    if (ref) return frame.win.getComputedStyle(frame.doc.documentElement).getPropertyValue(ref[1]).trim() || 'transparent';
    return text || 'transparent';
  }

  const sameColor = (frame, sw, color) => !!color && (sw.css === color || normal('color', sw.value) === normal('color', shown(frame, color)));

  /** A colour as [r, g, b], whatever notation it was written in. */
  function channels(frame, color) {
    const { ctx } = canvasOf(1, 1);
    ctx.fillStyle = '#000';
    ctx.fillStyle = shown(frame, color);
    ctx.fillRect(0, 0, 1, 1);
    const d = ctx.getImageData(0, 0, 1, 1).data;
    return [d[0], d[1], d[2]];
  }

  function swatches(frame, label, current, pick, none) {
    return h('div', { class: 'swatches', role: 'group', 'aria-label': label },
      palette(frame).map((sw) => h('button', {
        type: 'button', class: 'cx-sw', title: sw.label, 'aria-label': sw.label,
        'aria-pressed': sameColor(frame, sw, current) ? 'true' : 'false', style: { background: sw.value }, onclick: () => pick(sw),
      })),
      none ? h('button', { type: 'button', class: 'cx-sw none', title: 'None', 'aria-label': 'No colour', 'aria-pressed': 'false', onclick: none }) : null);
  }

  function choices(name, options) {
    return h('div', { class: 'cx-choices', role: 'group', 'aria-label': name },
      options.map((o) => h('button', { type: 'button', 'aria-pressed': o.on ? 'true' : 'false', onclick: o.pick }, o.label)));
  }

  function fold(name, title, summary, body) {
    const box = h('div', { class: 'cx-sec' });
    const isOpen = ui.open[name];
    box.append(h('button', { type: 'button', class: 'cx-fold', 'aria-expanded': isOpen ? 'true' : 'false', onclick: () => { ui.open[name] = !isOpen; editor.refresh(); } },
      h('span', { class: `pip${isOpen ? '' : ' hollow'}` }), h('span', { class: 'ap', text: title }), h('span', { class: 'ap faint', text: summary })));
    if (isOpen) box.append(...body().filter(Boolean));
    return box;
  }

  // ─── reading a part's fill ────────────────────────────────────────────────

  function readFill(el) {
    const image = el.style.getPropertyValue('background-image').trim();
    const hint = el.style.getPropertyValue('--cx-fill').trim();
    if (!image || image === 'none') return { kind: 'solid' };
    const layers = splitTop(image, ',').map((s) => s.trim()).filter(Boolean);
    const url = /^url\(\s*(["']?)([\s\S]*?)\1\s*\)$/i.exec(layers[0]);
    if (url && layers.length === 1) {
      const size = el.style.getPropertyValue('background-size').trim();
      const [px, py] = parsePosition(el.style.getPropertyValue('background-position') || '50% 50%');
      const shader = /^shader\s+([a-z]+)\s+(\d)$/.exec(hint);
      if (shader && SHADERS[shader[1]] && SHADERS[shader[1]].variants[Number(shader[2])]) {
        return {
          kind: 'shader', name: shader[1], variant: Number(shader[2]),
          a: el.style.getPropertyValue('--cx-fill-a').trim(), b: el.style.getPropertyValue('--cx-fill-b').trim(),
        };
      }
      const repeat = el.style.getPropertyValue('background-repeat').trim();
      const tiled = !!repeat && !/^no-repeat/.test(repeat);
      const fit = tiled ? 'tile' : size === 'contain' ? 'contain' : 'cover';
      let zoom = 0;
      if (fit === 'tile') zoom = Math.max(0, TILES.findIndex((t) => size.startsWith(`${t}px`)));
      else if (fit === 'cover') zoom = /(^|\s)200%/.test(size) ? 2 : /(^|\s)150%/.test(size) ? 1 : 0;
      if (fit === 'tile' && !TILES.some((t) => size.startsWith(`${t}px`))) zoom = 1;
      return { kind: 'image', url: url[2], fit, zoom, px, py };
    }
    const gradients = layers.map(parseGradient);
    if (gradients.some((g) => !g)) return { kind: 'solid', other: true };
    const meshy = gradients.every((g) => g.type === 'radial' && g.stops.length === 2 && isClear(g.stops[1].color));
    if (meshy && (gradients.length > 1 || hint === 'mesh')) {
      return { kind: 'mesh', points: gradients.map((g) => ({ x: g.cx, y: g.cy, color: g.stops[0].color, spread: g.stops[1].pos })) };
    }
    const g = gradients[0];
    return { kind: g.type, angle: g.angle, cx: g.cx, cy: g.cy, stops: ordered(g.stops) };
  }

  /** Is the picture, at its natural shape, wider than the part's box? (Decides which side a zoom is written on.) */
  function widerThanBox(f) {
    const nat = sizes.get(f.url);
    const el = subject ? subject.el : null;
    if (!nat || !el || !el.clientWidth || !el.clientHeight) return true;
    return nat.w / nat.h > el.clientWidth / el.clientHeight;
  }

  /** The styles that are this fill. Everything a different kind of fill would have left is cleared. */
  function fillProps(f) {
    if (f.kind === 'solid') return { ...CLEAR_FILL };
    if (f.kind === 'image') {
      let size = 'cover', repeat = 'no-repeat';
      if (f.fit === 'contain') size = 'contain';
      else if (f.fit === 'tile') { size = `${TILES[f.zoom] || TILES[1]}px auto`; repeat = 'repeat'; }
      else if (f.zoom > 0) size = widerThanBox(f) ? `auto ${ZOOMS[f.zoom] * 100}%` : `${ZOOMS[f.zoom] * 100}% auto`;
      return { ...CLEAR_FILL, 'background-image': `url("${f.url}")`, 'background-size': size, 'background-position': `${whole(f.px)}% ${whole(f.py)}%`, 'background-repeat': repeat };
    }
    if (f.kind === 'shader') {
      return {
        ...CLEAR_FILL, 'background-image': `url("${f.drawn.url}")`, 'background-size': f.drawn.size, 'background-repeat': f.drawn.repeat,
        '--cx-fill': `shader ${f.name} ${f.variant}`, '--cx-fill-a': f.a, '--cx-fill-b': f.b,
      };
    }
    return { ...CLEAR_FILL, 'background-image': gradientCss(f), '--cx-fill': f.kind === 'mesh' ? 'mesh' : '' };
  }

  // ─── showing a drag on the page, then writing it ──────────────────────────

  function restore() {
    if (!live) return;
    for (const [el, saved] of live) {
      for (const [prop, value] of Object.entries(saved)) {
        if (value) el.style.setProperty(prop, value); else el.style.removeProperty(prop);
      }
    }
    live = null;
    board.endGesture();
  }

  /** Put styles on the selected parts for the length of a drag, remembering what they had. */
  function preview(props) {
    if (!live) { live = new Map(); board.beginGesture(); }
    for (const el of editor.selection()) {
      let saved = live.get(el);
      if (!saved) { saved = {}; live.set(el, saved); }
      for (const [prop, value] of Object.entries(props)) {
        if (!(prop in saved)) saved[prop] = el.style.getPropertyValue(prop);
        if (value) el.style.setProperty(prop, value); else el.style.removeProperty(prop);
      }
    }
  }

  /** The page goes back to what is stored, and the change is written as one step. */
  function settle(props, sentence) {
    restore();
    return editor.applyProps(props, sentence);
  }

  /** Write a fill. The box is drawn again even when nothing had to change (a kind picked twice). */
  function applyFill(f, label) {
    const done = settle(fillProps(f), { thing: 'fill', label: label || KIND_WORDS[f.kind] });
    editor.refresh();
    return done;
  }

  /**
   * Follow one pointer from a press on `node` until it is let go. `end(cancelled)` runs once,
   * also when the node loses the pointer because the style box was drawn again under it.
   */
  function follow(node, e, move, end) {
    e.preventDefault();
    e.stopPropagation();
    let done = false;
    const onMove = (ev) => { if (!done) move(ev); };
    const finish = (ev) => {
      if (done) return;
      done = true;
      node.removeEventListener('pointermove', onMove);
      for (const type of ['pointerup', 'pointercancel', 'lostpointercapture']) node.removeEventListener(type, finish);
      end(ev.type === 'pointercancel');
    };
    node.addEventListener('pointermove', onMove);
    for (const type of ['pointerup', 'pointercancel', 'lostpointercapture']) node.addEventListener(type, finish);
    try { node.setPointerCapture(e.pointerId); } catch { /* the pointer is already gone */ }
  }

  // ─── a new fill of each kind ──────────────────────────────────────────────

  function startingStops(frame) {
    if (fill.stops && fill.stops.length >= 2) return fill.stops.map((s) => ({ ...s }));
    if (fill.points && fill.points.length >= 2) return fill.points.map((p, i, all) => ({ color: p.color, pos: whole((i * 100) / (all.length - 1)) }));
    const colors = palette(frame);
    const a = colors[0], b = colors.find((sw) => sw.css !== a.css) || a;
    return [{ color: a.css, pos: 0 }, { color: b.css, pos: 100 }];
  }

  function pickKind(kind, frame, el) {
    ui.pending = '';
    ui.crop = false;
    if (kind === fill.kind && !fill.other) return;
    if (kind === 'solid') { applyFill({ kind: 'solid' }); return; }
    if (kind === 'image') { ui.pending = 'image'; editor.refresh(); return; }
    const stops = startingStops(frame);
    if (kind === 'mesh') {
      const points = stops.slice(0, MESH_SPOTS.length).map((s, i) => ({ x: MESH_SPOTS[i][0], y: MESH_SPOTS[i][1], color: s.color, spread: 60 }));
      if (points.length < 3) points.push({ x: MESH_SPOTS[2][0], y: MESH_SPOTS[2][1], color: points[0].color, spread: 60 });
      ui.point = 0;
      applyFill({ kind, points });
      return;
    }
    if (kind === 'shader') {
      applyShader(frame, el, { kind, name: 'grain', variant: 1, a: stops[0].color, b: stops[stops.length - 1].color });
      return;
    }
    ui.stop = 0;
    applyFill({ kind, angle: kind === 'linear' ? 135 : 0, cx: 50, cy: 50, stops });
  }

  function applyShader(frame, el, f) {
    const r = frame.rect(el);
    let drawn;
    try { drawn = drawShader(f.name, f.variant, channels(frame, f.a), channels(frame, f.b), { w: r.w, h: r.h }); }
    catch { board.notify('This pattern could not be drawn here.', 'Fill'); return; }
    applyFill({ ...f, drawn }, `${SHADERS[f.name].title.toLowerCase()} pattern, ${SHADERS[f.name].variants[f.variant][0].toLowerCase()}`);
  }

  // ─── pictures ─────────────────────────────────────────────────────────────

  function knowSize(url) {
    if (sizes.has(url)) return;
    sizes.set(url, null);
    loadPicture(url).then((img) => { sizes.set(url, { w: img.naturalWidth || 1, h: img.naturalHeight || 1 }); board.requestDraw(); }, () => sizes.delete(url));
  }

  async function takePicture(file) {
    if (!file || !file.type.startsWith('image/')) { board.notify('Only a picture can fill a part.', 'Fill'); return; }
    try {
      let url = await readAsDataUrl(file);
      const img = await loadPicture(url);
      let w = img.naturalWidth || 1, hgt = img.naturalHeight || 1;
      const longest = Math.max(w, hgt);
      if (longest > LONGEST_SIDE && /^image\/(png|jpeg|webp)$/.test(file.type)) {
        const k = LONGEST_SIDE / longest;
        const { canvas, ctx } = canvasOf(w * k, hgt * k);
        ctx.imageSmoothingQuality = 'high';
        ctx.drawImage(img, 0, 0, canvas.width, canvas.height);
        const smaller = canvas.toDataURL(file.type === 'image/jpeg' ? 'image/jpeg' : 'image/webp', 0.86);
        if (smaller.length < url.length) { url = smaller; w = canvas.width; hgt = canvas.height; }
      }
      sizes.set(url, { w, h: hgt });
      ui.pending = '';
      applyFill({ kind: 'image', url, fit: 'cover', zoom: 0, px: 50, py: 50 });
    } catch (err) {
      board.notify(String((err && err.message) || err), 'Fill');
    }
  }

  /** How large the picture is drawn in a box of bw by bh. */
  function drawnSize(f, bw, bh, nat) {
    if (f.fit === 'tile') { const w = TILES[f.zoom] || TILES[1]; return { w, h: (w * nat.h) / nat.w }; }
    const k = f.fit === 'contain' ? Math.min(bw / nat.w, bh / nat.h) : Math.max(bw / nat.w, bh / nat.h) * ZOOMS[f.zoom];
    return { w: nat.w * k, h: nat.h * k };
  }

  function startCrop(e, node) {
    if (!subject || fill.kind !== 'image') return;
    const { frame, el } = subject;
    const nat = sizes.get(fill.url);
    if (!nat) return;
    const start = board.pointIn(frame, board.locate(e));
    const from = { px: fill.px, py: fill.py };
    const drawn = drawnSize(fill, el.clientWidth, el.clientHeight, nat);
    const spareX = el.clientWidth - drawn.w, spareY = el.clientHeight - drawn.h;
    let moved = false;
    node.style.cursor = 'grabbing';
    follow(node, e, (ev) => {
      const p = board.pointIn(frame, board.locate(ev));
      const dx = p.fx - start.fx, dy = p.fy - start.fy;
      if (!moved && Math.hypot(dx, dy) * state.zoom < 2) return;
      moved = true;
      // a position in percent places the picture by that share of the room it has to spare
      if (Math.abs(spareX) > 0.5) fill.px = clamp(from.px + (dx / spareX) * 100, 0, 100);
      if (Math.abs(spareY) > 0.5) fill.py = clamp(from.py + (dy / spareY) * 100, 0, 100);
      preview({ 'background-position': `${whole(fill.px)}% ${whole(fill.py)}%` });
    }, (cancelled) => {
      node.style.cursor = '';
      if (!moved || cancelled) { fill.px = from.px; fill.py = from.py; restore(); board.requestDraw(); return; }
      settle({ 'background-position': `${whole(fill.px)}% ${whole(fill.py)}%` }, { whole: `Moved the picture inside ${editor.nameOf(el)}` });
    });
  }

  // ─── the gradient's bar, dial and points ──────────────────────────────────

  function stopsBar(frame) {
    const paint = (c) => shown(frame, c);
    const bar = h('div', { class: 'cx-fx-bar', title: 'Press to add a colour' });
    const holder = h('div', { class: 'cx-fx-stops', role: 'group', 'aria-label': 'Colour stops. Press the bar to add one, drag one off the bar to remove it.' }, bar);
    const paintBar = (stops) => { bar.style.backgroundImage = `linear-gradient(90deg, ${stopList(stops, paint)})`; };
    const placeOf = (ev) => {
      const r = bar.getBoundingClientRect();
      return { pos: clamp(whole(((ev.clientX - r.left) / Math.max(1, r.width)) * 100), 0, 100), away: Math.abs(ev.clientY - (r.top + r.height / 2)) > 40 };
    };
    paintBar(fill.stops);
    fill.stops.forEach((stop, index) => {
      const knob = h('button', {
        type: 'button', class: `cx-fx-stop${index === ui.stop ? ' on' : ''}`, style: { left: `${stop.pos}%`, background: paint(stop.color) },
        'aria-label': `Colour stop ${index + 1} of ${fill.stops.length}. Arrow keys move it, Delete removes it.`, 'aria-pressed': index === ui.stop ? 'true' : 'false',
      });
      knob.addEventListener('pointerdown', (e) => {
        if (e.button !== 0) return;
        let moved = false, away = false;
        const from = stop.pos;
        follow(knob, e, (ev) => {
          const at = placeOf(ev);
          if (!moved && at.pos === from && !at.away) return;
          moved = true;
          away = at.away && fill.stops.length > 2;
          stop.pos = at.pos;
          knob.style.left = `${at.pos}%`;
          knob.classList.toggle('off', away);
          const rest = away ? fill.stops.filter((s) => s !== stop) : fill.stops;
          paintBar(rest);
          preview(fillProps({ ...fill, stops: rest }));
        }, (cancelled) => {
          if (cancelled) { stop.pos = from; restore(); editor.refresh(); return; }
          if (!moved) { ui.stop = index; restore(); editor.refresh(); return; }
          if (away) fill.stops = fill.stops.filter((s) => s !== stop);
          fill.stops = ordered(fill.stops);
          ui.stop = away ? 0 : fill.stops.indexOf(stop);
          applyFill(fill);
        });
      });
      knob.addEventListener('keydown', (e) => {
        const step = e.key === 'ArrowLeft' ? -5 : e.key === 'ArrowRight' ? 5 : 0;
        const remove = (e.key === 'Delete' || e.key === 'Backspace') && fill.stops.length > 2;
        if (!step && !remove) return;
        e.preventDefault();
        e.stopPropagation();
        if (remove) fill.stops = fill.stops.filter((s) => s !== stop); else stop.pos = clamp(stop.pos + step, 0, 100);
        fill.stops = ordered(fill.stops);
        ui.stop = remove ? 0 : fill.stops.indexOf(stop);
        applyFill(fill);
      });
      holder.append(knob);
    });
    bar.addEventListener('pointerdown', (e) => {
      if (e.button !== 0) return;
      e.preventDefault();
      e.stopPropagation();
      const pos = placeOf(e).pos;
      // a new stop starts as the colour of the stop nearest to it: the gradient does not jump
      const nearest = fill.stops.reduce((best, s) => (Math.abs(s.pos - pos) < Math.abs(best.pos - pos) ? s : best));
      const added = { color: nearest.color, pos };
      fill.stops = ordered([...fill.stops, added]);
      ui.stop = fill.stops.indexOf(added);
      applyFill(fill);
    });
    return holder;
  }

  function dial() {
    const hand = h('i', { style: { transform: `rotate(${fill.angle}deg)` } });
    const said = h('span', { class: 'ap', text: `${fill.angle}°` });
    const node = h('div', {
      class: 'cx-fx-dial', role: 'slider', tabindex: '0', 'aria-label': 'Direction of the gradient. Drag round, or use the arrow keys.',
      'aria-valuemin': '0', 'aria-valuemax': '359', 'aria-valuenow': String(fill.angle), 'aria-valuetext': `${fill.angle} degrees`,
    }, hand);
    const show = () => {
      hand.style.transform = `rotate(${fill.angle}deg)`;
      said.textContent = `${fill.angle}°`;
      node.setAttribute('aria-valuenow', String(fill.angle));
    };
    node.addEventListener('pointerdown', (e) => {
      if (e.button !== 0) return;
      const from = fill.angle;
      const turnTo = (ev) => {
        const r = node.getBoundingClientRect();
        const raw = (Math.atan2(ev.clientX - (r.left + r.width / 2), -(ev.clientY - (r.top + r.height / 2))) * 180) / Math.PI;
        // fifteen-degree steps; Alt gives every degree
        fill.angle = turn(ev.altKey ? raw : Math.round(raw / 15) * 15);
        show();
        preview({ 'background-image': gradientCss(fill) });
      };
      follow(node, e, turnTo, (cancelled) => {
        if (cancelled) { fill.angle = from; restore(); show(); return; }
        applyFill(fill);
      });
      turnTo(e);
    });
    node.addEventListener('keydown', (e) => {
      const step = e.key === 'ArrowLeft' || e.key === 'ArrowDown' ? -15 : e.key === 'ArrowRight' || e.key === 'ArrowUp' ? 15 : 0;
      if (!step) return;
      e.preventDefault();
      e.stopPropagation();
      fill.angle = turn(fill.angle + step);
      applyFill(fill);
      // the box was drawn again: the keyboard stays on the dial
      const again = document.querySelector('.cx-panel .cx-fx-dial');
      if (again) again.focus({ preventScroll: true });
    });
    return [node, said];
  }

  /** A press on a point drawn over the part: drag it, or (a mesh) press to choose it. */
  function startPoint(e, node) {
    if (!subject || e.button !== 0) return;
    const { frame, el } = subject;
    const mesh = fill.kind === 'mesh';
    const index = Number(node.dataset.index) || 0;
    const target = mesh ? fill.points[index] : fill;
    if (!target) return;
    const xKey = mesh ? 'x' : 'cx', yKey = mesh ? 'y' : 'cy';
    const from = { x: target[xKey], y: target[yKey] };
    let moved = false, away = false;
    follow(node, e, (ev) => {
      const p = board.pointIn(frame, board.locate(ev));
      const r = frame.rect(el);
      if (!(r.w > 0) || !(r.h > 0)) return;
      const x = ((p.fx - r.x) / r.w) * 100, y = ((p.fy - r.y) / r.h) * 100;
      if (!moved && Math.hypot(x - from.x, y - from.y) < 1) return;
      moved = true;
      // a mesh point may sit a little outside the part; dragged well away it is taken out
      away = mesh && fill.points.length > 1 && (x < -30 || x > 130 || y < -30 || y > 130);
      target[xKey] = whole(clamp(x, mesh ? -10 : 0, mesh ? 110 : 100));
      target[yKey] = whole(clamp(y, mesh ? -10 : 0, mesh ? 110 : 100));
      node.classList.toggle('off', away);
      preview(fillProps(away ? { ...fill, points: fill.points.filter((q) => q !== target) } : fill));
    }, (cancelled) => {
      node.classList.remove('off');
      if (cancelled) { target[xKey] = from.x; target[yKey] = from.y; restore(); board.requestDraw(); return; }
      if (!moved) {
        restore();
        if (mesh && ui.point !== index) { ui.point = index; editor.refresh(); }
        return;
      }
      if (away) { fill.points = fill.points.filter((q) => q !== target); ui.point = 0; }
      else if (mesh) ui.point = index;
      applyFill(fill);
    });
  }

  // ─── the bodies of the Fill section ───────────────────────────────────────

  function solidBody(frame, el) {
    const now = frame.win.getComputedStyle(el).backgroundColor;
    return [
      swatches(frame, 'Fill colour', fill.other ? '' : now,
        (sw) => settle({ ...CLEAR_FILL, 'background-color': sw.css }, { thing: 'fill', label: sw.label }),
        () => settle({ ...CLEAR_FILL, 'background-color': 'transparent' }, { thing: 'fill', label: 'none' })),
      fill.other ? h('span', { class: 'ap faint cx-fx-hint', text: 'This part has a fill made elsewhere. Pick a kind to replace it.' }) : null,
    ];
  }

  function gradientBody(frame, row) {
    ui.stop = clamp(ui.stop, 0, fill.stops.length - 1);
    const chosen = fill.stops[ui.stop];
    const out = [stopsBar(frame)];
    out.push(swatches(frame, 'Colour of the chosen stop', chosen.color, (sw) => { chosen.color = sw.css; applyFill(fill); }));
    if (fill.kind !== 'radial') out.push(row('Turn', ...dial()));
    if (fill.kind !== 'linear') out.push(h('span', { class: 'ap faint cx-fx-hint', text: 'Drag the square on the part to move the centre' }));
    return out;
  }

  function meshBody(frame, row, seg) {
    ui.point = clamp(ui.point, 0, fill.points.length - 1);
    const chosen = fill.points[ui.point];
    const spots = h('div', { class: 'cx-fx-dots', role: 'group', 'aria-label': 'Points of the mesh' }, fill.points.map((p, i) => h('button', {
      type: 'button', class: 'cx-sw', 'aria-label': `Point ${i + 1}`, 'aria-pressed': i === ui.point ? 'true' : 'false',
      style: { background: shown(frame, p.color) }, onclick: () => { ui.point = i; editor.refresh(); },
    })));
    const add = () => {
      const spot = MESH_SPOTS[fill.points.length % MESH_SPOTS.length];
      const colors = palette(frame);
      const next = colors.find((sw) => !fill.points.some((p) => p.color === sw.css)) || colors[0];
      fill.points = [...fill.points, { x: spot[0], y: spot[1], color: next.css, spread: 60 }];
      ui.point = fill.points.length - 1;
      applyFill(fill);
    };
    const remove = () => {
      fill.points = fill.points.filter((p) => p !== chosen);
      ui.point = 0;
      applyFill(fill);
    };
    return [
      row('Points', spots),
      h('div', { class: 'row' },
        h('button', { type: 'button', class: 'detent tiny', disabled: fill.points.length >= 8 ? true : null, onclick: add }, 'Add point'),
        h('button', { type: 'button', class: 'detent tiny', disabled: fill.points.length <= 1 ? true : null, onclick: remove }, 'Remove point')),
      swatches(frame, 'Colour of the chosen point', chosen.color, (sw) => { chosen.color = sw.css; applyFill(fill); }),
      row('Spread', seg('How far the colour reaches', SPREADS.map(([label, value]) => ({
        label, on: Math.abs(chosen.spread - value) < 8, pick: () => { chosen.spread = value; applyFill(fill); },
      })))),
      h('span', { class: 'ap faint cx-fx-hint', text: 'Drag the squares on the part. Drag one far off to remove it.' }),
    ];
  }

  function imageBody(frame, el, row, seg) {
    const input = h('input', { type: 'file', accept: 'image/*', hidden: true, 'aria-label': 'Picture file' });
    input.addEventListener('change', () => { if (input.files && input.files[0]) takePicture(input.files[0]); });
    const drop = h('div', { class: 'cx-fx-drop' },
      h('button', { type: 'button', class: 'detent tiny', onclick: () => input.click() }, fill.url ? 'Another picture' : 'Pick a picture'),
      h('span', { class: 'ap faint', text: 'or drop one here' }), input);
    for (const type of ['dragenter', 'dragover']) {
      drop.addEventListener(type, (e) => { e.preventDefault(); e.stopPropagation(); drop.classList.add('over'); if (e.dataTransfer) e.dataTransfer.dropEffect = 'copy'; });
    }
    drop.addEventListener('dragleave', (e) => { e.stopPropagation(); drop.classList.remove('over'); });
    drop.addEventListener('drop', (e) => {
      e.preventDefault();
      e.stopPropagation();
      drop.classList.remove('over');
      const file = e.dataTransfer ? [...e.dataTransfer.files].find((f) => f.type.startsWith('image/')) : null;
      takePicture(file || null);
    });
    if (!fill.url) return [drop];
    knowSize(fill.url);
    const set = (change, label) => () => { Object.assign(fill, change); applyFill(fill, label); };
    const out = [drop, row('Fit', seg('How the picture fits', [
      { label: 'Cover', on: fill.fit === 'cover', pick: set({ fit: 'cover', zoom: 0 }, 'a picture that covers it') },
      { label: 'Contain', on: fill.fit === 'contain', pick: set({ fit: 'contain', zoom: 0 }, 'a picture shown whole') },
      { label: 'Tile', on: fill.fit === 'tile', pick: set({ fit: 'tile', zoom: 1 }, 'a tiled picture') },
    ]))];
    if (fill.fit === 'cover') {
      out.push(row('Zoom', seg('How close the picture is', ['Whole', 'Closer', 'Close'].map((label, i) => ({ label, on: fill.zoom === i, pick: set({ zoom: i }, `a picture, ${label.toLowerCase()}`) })))));
    } else if (fill.fit === 'tile') {
      out.push(row('Tiles', seg('How large a tile is', ['Small', 'Regular', 'Large'].map((label, i) => ({ label, on: fill.zoom === i, pick: set({ zoom: i }, `${label.toLowerCase()} tiles`) })))));
    }
    out.push(h('div', { class: 'row' },
      h('button', { type: 'button', class: 'detent tiny', 'aria-pressed': ui.crop ? 'true' : 'false', onclick: () => { ui.crop = !ui.crop; editor.refresh(); } }, 'Move picture'),
      h('button', { type: 'button', class: 'detent tiny', onclick: set({ px: 50, py: 50 }, 'a centred picture') }, 'Centre')));
    if (ui.crop) out.push(h('span', { class: 'ap faint cx-fx-hint', text: 'Drag the picture inside the part. Press Move picture again when it sits right.' }));
    return out;
  }

  function shaderBody(frame, el, row, seg) {
    const spec = SHADERS[fill.name];
    const redraw = (change) => applyShader(frame, el, { ...fill, ...change });
    return [
      choices('Pattern', Object.entries(SHADERS).map(([name, s]) => ({
        label: s.title, on: name === fill.name, pick: () => redraw({ name, variant: Math.min(fill.variant, s.variants.length - 1) }),
      }))),
      row('Kind', seg('Variation', spec.variants.map(([label], i) => ({ label, on: i === fill.variant, pick: () => redraw({ variant: i }) })))),
      row('Colour', seg('Which colour', [
        { label: 'Figure', on: ui.slot === 'a', pick: () => { ui.slot = 'a'; editor.refresh(); } },
        { label: 'Ground', on: ui.slot === 'b', pick: () => { ui.slot = 'b'; editor.refresh(); } },
      ])),
      swatches(frame, ui.slot === 'a' ? 'Colour of the figure' : 'Colour of the ground', fill[ui.slot], (sw) => redraw({ [ui.slot]: sw.css })),
      spec.full ? h('span', { class: 'ap faint cx-fx-hint', text: 'Drawn once for this part’s shape. Pick it again after a large change of size.' }) : null,
    ];
  }

  // ─── Line and Effects ─────────────────────────────────────────────────────

  function lineBody(frame, el, row, seg) {
    const cs = frame.win.getComputedStyle(el);
    const width = parseFloat(cs.borderTopWidth) || 0;
    const style = width > 0 ? cs.borderTopStyle : 'none';
    const nearest = LINE_WEIGHTS.reduce((best, w) => (Math.abs(w[1] - width) < Math.abs(best[1] - width) ? w : best));
    return [
      row('Line', seg('Line around the part', LINE_STYLES.map(([label, value]) => ({
        label, on: style === value,
        pick: () => editor.applyProps(value === 'none' ? { 'border-style': 'none' } : { 'border-style': value, ...(width > 0 ? {} : { 'border-width': '1px' }) }, { thing: 'line', label }),
      })))),
      row('Weight', seg('Line weight', LINE_WEIGHTS.map(([label, value]) => ({
        label, on: style !== 'none' && nearest[1] === value,
        pick: () => editor.applyProps({ 'border-width': `${value}px`, ...(style === 'none' ? { 'border-style': 'solid' } : {}) }, { thing: 'line weight', label }),
      })))),
    ];
  }

  /** Soft, Lifted and Floating from the project's own shadow tokens, where it has them. */
  function shadowSteps(frame) {
    const root = frame.win.getComputedStyle(frame.doc.documentElement);
    const reach = (value) => Math.max(0, ...(String(value).match(/-?[\d.]+px/g) || []).map((n) => Math.abs(parseFloat(n))));
    const tokens = (state.tokens || [])
      .filter((t) => t.kind === 'shadow' && String(t.value || '').trim() && !/^none$/i.test(String(t.value).trim()))
      .map((t) => ({ css: String(t.name || '').startsWith('--') && root.getPropertyValue(t.name).trim() ? `var(${t.name})` : String(t.value), reach: reach(t.value) }))
      .sort((a, b) => a.reach - b.reach);
    const own = tokens.length >= 3 ? [tokens[0], tokens[Math.floor((tokens.length - 1) / 2)], tokens[tokens.length - 1]] : tokens;
    return ['Soft', 'Lifted', 'Floating'].map((label, i) => ({ label, css: own[i] ? own[i].css : OUTER_SHADOWS[label] }));
  }

  function effectsBody(frame, el, row, seg) {
    const layers = splitTop(el.style.getPropertyValue('box-shadow').trim(), ',').map((s) => s.trim()).filter((s) => s && s !== 'none');
    const inner = layers.filter((s) => /(^|\s)inset(\s|$)/.test(s)).join(', ');
    const outer = layers.filter((s) => !/(^|\s)inset(\s|$)/.test(s)).join(', ');
    const shadow = (o, i) => [o, i].filter(Boolean).join(', ');
    const steps = shadowSteps(frame);
    const cs = frame.win.getComputedStyle(el);
    const opacity = parseFloat(cs.opacity);
    const nearest = OPACITIES.reduce((best, o) => (Math.abs(o[1] - opacity) < Math.abs(best[1] - opacity) ? o : best));
    const blur = el.style.getPropertyValue('filter').trim();
    const back = (el.style.getPropertyValue('backdrop-filter') || el.style.getPropertyValue('-webkit-backdrop-filter')).trim();
    return [
      row('Shadow', seg('Shadow', [
        { label: 'None', on: !outer, pick: () => editor.applyProps({ 'box-shadow': shadow('', inner) }, { thing: 'shadow', label: 'None' }) },
        ...steps.map((s) => ({
          label: s.label, on: !!outer && normal('box-shadow', s.css) === normal('box-shadow', outer),
          pick: () => editor.applyProps({ 'box-shadow': shadow(s.css, inner) }, { thing: 'shadow', label: s.label }),
        })),
      ])),
      row('Inner', seg('Inner shadow', INNER_SHADOWS.map(([label, css]) => ({
        label, on: css ? normal('box-shadow', css) === normal('box-shadow', inner) : !inner,
        pick: () => editor.applyProps({ 'box-shadow': shadow(outer, css) }, { thing: 'inner shadow', label }),
      })))),
      row('Blur', seg('Blur of the part', LAYER_BLURS.map(([label, css]) => ({
        label, on: normal('filter', css) === normal('filter', blur === 'none' ? '' : blur),
        pick: () => editor.applyProps({ filter: css }, { thing: 'blur', label }),
      })))),
      row('Behind', seg('Blur of what is behind the part', BACK_BLURS.map(([label, css]) => ({
        label, on: normal('filter', css) === normal('filter', back === 'none' ? '' : back),
        pick: () => editor.applyProps({ 'backdrop-filter': css, '-webkit-backdrop-filter': css }, { thing: 'blur behind', label }),
      })))),
      row('Opacity', seg('Opacity', OPACITIES.map(([label, value]) => ({
        label, on: nearest[1] === value,
        pick: () => editor.applyProps({ opacity: value === 1 ? '' : String(value) }, { thing: 'opacity', label }),
      })))),
    ];
  }

  // ─── the sections ─────────────────────────────────────────────────────────

  function section({ frame, elements, row, seg }) {
    const el = elements[0];
    if (!el || el.namespaceURI === SVG_NS) return null;      // a drawing has its own paint (Vector)
    const key = `${frame.id}\n${partId(el)}`;
    if (key !== ui.key) { ui.key = key; ui.stop = 0; ui.point = 0; ui.crop = false; ui.pending = ''; }
    if (!live) {
      subject = { frame, el };
      fill = readFill(el);
      if (ui.pending === 'image' && fill.kind === 'solid') fill = { kind: 'image', url: '' };
      else ui.pending = '';
      if (fill.kind !== 'image') ui.crop = false;
    }
    const kindWord = (KINDS.find(([kind]) => kind === fill.kind) || KINDS[0])[1];
    const cs = frame.win.getComputedStyle(el);
    const box = h('div', {});
    box.append(
      fold('fill', 'Fill', fill.kind === 'shader' ? SHADERS[fill.name].title : kindWord, () => {
        const body = fill.kind === 'solid' ? solidBody(frame, el)
          : fill.kind === 'mesh' ? meshBody(frame, row, seg)
            : fill.kind === 'image' ? imageBody(frame, el, row, seg)
              : fill.kind === 'shader' ? shaderBody(frame, el, row, seg)
                : gradientBody(frame, row);
        return [choices('Kind of fill', KINDS.map(([kind, label]) => ({ label, on: kind === fill.kind, pick: () => pickKind(kind, frame, el) }))), ...body];
      }),
      fold('line', 'Line', parseFloat(cs.borderTopWidth) > 0 && cs.borderTopStyle !== 'none' ? cs.borderTopStyle : 'None', () => lineBody(frame, el, row, seg)),
      fold('effects', 'Effects', [
        el.style.getPropertyValue('box-shadow') ? 'Shadow' : '', el.style.getPropertyValue('filter') ? 'Blur' : '',
        parseFloat(cs.opacity) < 0.999 ? 'Faded' : '',
      ].filter(Boolean).join(' · ') || 'None', () => effectsBody(frame, el, row, seg)),
    );
    return box;
  }

  // ─── what is drawn over the part ──────────────────────────────────────────

  function point(key, frame, box, x, y, on, index) {
    const node = board.mark(key, frame.clipIn, `cx-fx-pt${on ? ' on' : ''}`, 'button', (n) => {
      n.type = 'button';
      n.dataset.ui = '';
      n.setAttribute('aria-label', 'A point of the fill. Drag to move it.');
      n.addEventListener('pointerdown', (e) => startPoint(e, n));
    });
    node.dataset.index = String(index);
    place(node, { x: box.x + (box.w * x) / 100 - 4.5, y: box.y + (box.h * y) / 100 - 4.5 });
  }

  function draw() {
    if (state.mode !== 'edit' || !ui.open.fill || !subject) return;
    const { frame, el } = subject;
    if (!el.isConnected || !frame.ready || editor.selection()[0] !== el) return;
    const box = board.layerBox(frame, el);
    if (fill.kind === 'radial' || fill.kind === 'conic') point('fx-pt:centre', frame, box, fill.cx, fill.cy, true, 0);
    else if (fill.kind === 'mesh') fill.points.forEach((p, i) => point(`fx-pt:${i}`, frame, box, p.x, p.y, i === ui.point, i));
    else if (fill.kind === 'image' && ui.crop && fill.url && sizes.get(fill.url)) {
      const node = board.mark('fx-crop', frame.clipIn, 'cx-fx-crop', 'button', (n) => {
        n.type = 'button';
        n.dataset.ui = '';
        n.setAttribute('aria-label', 'The picture inside the part. Drag to move it.');
        n.addEventListener('pointerdown', (e) => { if (e.button === 0) startCrop(e, n); });
      });
      place(node, box);
    }
  }

  board.addDrawer(draw);
  board.on('mode', () => { restore(); ui.crop = false; });
  board.on('before-history', restore);
  editor.addSection(section);

  board.effects = { parseGradient, drawShader };
}
