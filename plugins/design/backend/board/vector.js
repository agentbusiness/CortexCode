/*
 * Vector tools: drawing and editing inline <svg> on a screen.
 *
 * A drawing is plain inline SVG in the screen's HTML. Everything here ends as Ops:
 *
 *   a new drawing        {op: "insert", into, before?, html: "<svg …><path d=…></path></svg>"}
 *   a moved point        {op: "set_attr", part: <the path>, name: "d", value}
 *   a scaled drawing     {op: "set_style", part: <the svg>, prop: "width" | "height", value}
 *   paint and line       {op: "set_style", part, prop: "stroke" | "fill" | "stroke-width" | …}
 *   a shape as a mask    insert a hidden <svg><defs><clipPath> + set_style clip-path + remove the shape
 *
 * Children are never inserted into an existing <svg> (an HTML fragment parser does not know it
 * is inside SVG): a change to a drawing's structure replaces the whole <svg>.
 *
 * Draw mode has a Points tool (anchor points and Bézier handles of a path, the corner handles
 * that scale the drawing), a Pen and five shapes. Coordinates: a pointer is located with
 * board.locate / board.pointIn (frame px), a path's own units are reached through the path's
 * getScreenCTM (which, inside a frame, maps to that frame's px), and marks are drawn in the
 * frame's clipped layer (frame px times the zoom).
 *
 * A path's `d` is rewritten only when one of its points changes; a path nobody touches keeps
 * its text byte for byte. Editing works on absolute cubic segments, so H V S Q T A and relative
 * commands are converted when (and only when) the path is edited.
 */

const NS = 'http://www.w3.org/2000/svg';
const KAPPA = 0.5522847498307936;      // handle length of a quarter circle, in radii
const REACH = 7;                       // board px around a point that still grabs it
const SLOP = 3;                        // board px a press may wander and still be a click
const MAX_SVG_TEXT = 600000;           // characters of pasted SVG code that are still a drawing
const SHAPES = new Set(['path', 'rect', 'circle', 'ellipse', 'line', 'polyline', 'polygon']);
const SHAPE_SELECTOR = 'path, rect, circle, ellipse, line, polyline, polygon';
const UNDRAWN = new Set(['defs', 'clipPath', 'mask', 'symbol', 'pattern', 'marker']);

// ─── the path grammar ───────────────────────────────────────────────────────

const NUM = /[+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?/y;
const ARG_COUNT = { M: 2, L: 2, H: 1, V: 1, C: 6, S: 4, Q: 4, T: 2, A: 7, Z: 0 };

/**
 * The commands of a path, one entry per segment: [{c: "M", a: [x, y]}, …]. Reading stops at the
 * first thing that is not path data, as a browser draws a broken path up to its last good segment.
 */
function readCommands(d) {
  const text = String(d || '');
  const out = [];
  let i = 0;
  let cmd = '';
  const skip = () => { while (i < text.length && /[\s,]/.test(text[i])) i++; };
  const number = () => {
    skip();
    NUM.lastIndex = i;
    const m = NUM.exec(text);
    if (!m) return NaN;
    i = NUM.lastIndex;
    return parseFloat(m[0]);
  };
  // the two flags of an arc are single digits and may be written without a separator
  const flag = () => {
    skip();
    const ch = text[i];
    if (ch !== '0' && ch !== '1') return NaN;
    i++;
    return ch === '1' ? 1 : 0;
  };
  for (;;) {
    skip();
    if (i >= text.length) break;
    const ch = text[i];
    if (/[a-zA-Z]/.test(ch)) {
      const upper = ch.toUpperCase();
      if (!(upper in ARG_COUNT)) break;
      i++;
      if (upper === 'Z') { out.push({ c: ch, a: [] }); cmd = ''; continue; }
      cmd = ch;
    } else if (!cmd) break;
    const upper = cmd.toUpperCase();
    const a = [];
    for (let k = 0; k < ARG_COUNT[upper]; k++) {
      const v = upper === 'A' && (k === 3 || k === 4) ? flag() : number();
      if (Number.isNaN(v)) { a.length = 0; break; }
      a.push(v);
    }
    if (a.length !== ARG_COUNT[upper]) break;
    out.push({ c: cmd, a });
    // pairs that follow a moveto without a letter are linetos
    if (upper === 'M') cmd = cmd === 'M' ? 'L' : 'l';
  }
  return out.length && out[0].c.toUpperCase() === 'M' ? out : [];
}

/** An elliptical arc as cubic segments [[c1, c2, end], …] (SVG implementation notes, F.6). */
function arcToCubics(x1, y1, rx, ry, degrees, large, sweep, x2, y2) {
  rx = Math.abs(rx);
  ry = Math.abs(ry);
  if (x1 === x2 && y1 === y2) return [];
  if (!rx || !ry) return [[{ x: x1, y: y1 }, { x: x2, y: y2 }, { x: x2, y: y2 }]];
  const phi = (degrees * Math.PI) / 180;
  const cos = Math.cos(phi), sin = Math.sin(phi);
  const dx = (x1 - x2) / 2, dy = (y1 - y2) / 2;
  const xp = cos * dx + sin * dy, yp = -sin * dx + cos * dy;
  const lambda = (xp * xp) / (rx * rx) + (yp * yp) / (ry * ry);
  if (lambda > 1) { const s = Math.sqrt(lambda); rx *= s; ry *= s; }
  const num = rx * rx * ry * ry - rx * rx * yp * yp - ry * ry * xp * xp;
  const den = rx * rx * yp * yp + ry * ry * xp * xp;
  let k = den ? Math.sqrt(Math.max(0, num / den)) : 0;
  if (!!large === !!sweep) k = -k;
  const cxp = (k * rx * yp) / ry, cyp = (-k * ry * xp) / rx;
  const cx = cos * cxp - sin * cyp + (x1 + x2) / 2;
  const cy = sin * cxp + cos * cyp + (y1 + y2) / 2;
  const angle = (ux, uy, vx, vy) => Math.atan2(ux * vy - uy * vx, ux * vx + uy * vy);
  const ax = (xp - cxp) / rx, ay = (yp - cyp) / ry;
  const start = angle(1, 0, ax, ay);
  let delta = angle(ax, ay, (-xp - cxp) / rx, (-yp - cyp) / ry);
  if (!sweep && delta > 0) delta -= 2 * Math.PI;
  else if (sweep && delta < 0) delta += 2 * Math.PI;
  const count = Math.max(1, Math.ceil(Math.abs(delta) / (Math.PI / 2) - 1e-9));
  const step = delta / count;
  const t = (4 / 3) * Math.tan(step / 4);
  const point = (a) => ({
    x: cx + rx * Math.cos(a) * cos - ry * Math.sin(a) * sin,
    y: cy + rx * Math.cos(a) * sin + ry * Math.sin(a) * cos,
  });
  const tangent = (a) => ({
    x: -rx * Math.sin(a) * cos - ry * Math.cos(a) * sin,
    y: -rx * Math.sin(a) * sin + ry * Math.cos(a) * cos,
  });
  const out = [];
  for (let n = 0; n < count; n++) {
    const a0 = start + n * step, a1 = a0 + step;
    const p0 = point(a0), p1 = n === count - 1 ? { x: x2, y: y2 } : point(a1);
    const d0 = tangent(a0), d1 = tangent(a1);
    out.push([{ x: p0.x + t * d0.x, y: p0.y + t * d0.y }, { x: p1.x - t * d1.x, y: p1.y - t * d1.y }, p1]);
  }
  return out;
}

const same = (a, b, eps = 1e-9) => Math.abs(a.x - b.x) <= eps && Math.abs(a.y - b.y) <= eps;

/** Do a point's two handles lie on one line through it, on opposite sides? */
function isSmooth(n) {
  if (!n.hin || !n.hout) return false;
  const ax = n.hin.x - n.x, ay = n.hin.y - n.y, bx = n.hout.x - n.x, by = n.hout.y - n.y;
  const la = Math.hypot(ax, ay), lb = Math.hypot(bx, by);
  if (!la || !lb) return false;
  return Math.abs(ax * by - ay * bx) / (la * lb) < 0.02 && ax * bx + ay * by < 0;
}

/**
 * A path as the points a person edits: [{nodes: [{x, y, hin, hout, smooth}], closed}], one entry
 * per subpath, everything absolute. `hin` and `hout` are a point's Bézier handles (null on the
 * side where the line leaves it straight).
 */
export function parsePath(d) {
  const subs = [];
  let cur = null;
  let x = 0, y = 0, sx = 0, sy = 0;
  let lastC = null, lastQ = null;
  const open = () => {
    if (!cur) { cur = { nodes: [{ x, y, hin: null, hout: null }], closed: false }; subs.push(cur); }
    return cur;
  };
  const curve = (c1, c2, p) => {
    const sub = open();
    const from = sub.nodes[sub.nodes.length - 1];
    from.hout = same(c1, from) ? null : { x: c1.x, y: c1.y };
    sub.nodes.push({ x: p.x, y: p.y, hin: same(c2, p) ? null : { x: c2.x, y: c2.y }, hout: null });
    x = p.x; y = p.y;
  };
  const line = (nx, ny) => {
    open().nodes.push({ x: nx, y: ny, hin: null, hout: null });
    x = nx; y = ny;
  };
  for (const { c, a } of readCommands(d)) {
    const rel = c !== c.toUpperCase();
    const C = c.toUpperCase();
    const ox = rel ? x : 0, oy = rel ? y : 0;
    let keepC = null, keepQ = null;
    switch (C) {
      case 'M':
        x = ox + a[0]; y = oy + a[1]; sx = x; sy = y;
        cur = { nodes: [{ x, y, hin: null, hout: null }], closed: false };
        subs.push(cur);
        break;
      case 'L': line(ox + a[0], oy + a[1]); break;
      case 'H': line(ox + a[0], y); break;
      case 'V': line(x, oy + a[0]); break;
      case 'C': {
        const c2 = { x: ox + a[2], y: oy + a[3] };
        curve({ x: ox + a[0], y: oy + a[1] }, c2, { x: ox + a[4], y: oy + a[5] });
        keepC = c2;
        break;
      }
      case 'S': {
        const c1 = lastC ? { x: 2 * x - lastC.x, y: 2 * y - lastC.y } : { x, y };
        const c2 = { x: ox + a[0], y: oy + a[1] };
        curve(c1, c2, { x: ox + a[2], y: oy + a[3] });
        keepC = c2;
        break;
      }
      case 'Q':
      case 'T': {
        const q = C === 'Q' ? { x: ox + a[0], y: oy + a[1] } : lastQ ? { x: 2 * x - lastQ.x, y: 2 * y - lastQ.y } : { x, y };
        const p = C === 'Q' ? { x: ox + a[2], y: oy + a[3] } : { x: ox + a[0], y: oy + a[1] };
        curve({ x: x + (2 / 3) * (q.x - x), y: y + (2 / 3) * (q.y - y) }, { x: p.x + (2 / 3) * (q.x - p.x), y: p.y + (2 / 3) * (q.y - p.y) }, p);
        keepQ = q;
        break;
      }
      case 'A': {
        const ex = ox + a[5], ey = oy + a[6];
        for (const [c1, c2, p] of arcToCubics(x, y, a[0], a[1], a[2], a[3], a[4], ex, ey)) curve(c1, c2, p);
        break;
      }
      case 'Z':
        if (cur) cur.closed = true;
        x = sx; y = sy;
        cur = null;          // a drawing command after Z starts a new subpath at the same start
        break;
      default:
        break;
    }
    lastC = keepC;
    lastQ = keepQ;
  }
  for (const sub of subs) {
    const n = sub.nodes;
    // a closed outline that returns to its start by a curve: the two ends are one point
    if (sub.closed && n.length > 2 && same(n[0], n[n.length - 1], 1e-6)) {
      n[0].hin = n[n.length - 1].hin;
      n.pop();
    }
    for (const node of n) node.smooth = isSmooth(node);
  }
  return subs;
}

const trimmer = (digits) => (v) => String(parseFloat((Number.isFinite(v) ? v : 0).toFixed(digits)));

/** The points written back as path data: M, then L for a straight piece and C for a curved one. */
export function serializePath(subs, digits = 2) {
  const f = trimmer(digits);
  const piece = (a, b) => (a.hout || b.hin
    ? `C${f((a.hout || a).x)} ${f((a.hout || a).y)} ${f((b.hin || b).x)} ${f((b.hin || b).y)} ${f(b.x)} ${f(b.y)}`
    : `L${f(b.x)} ${f(b.y)}`);
  let d = '';
  for (const sub of subs) {
    const n = sub.nodes;
    if (!n.length) continue;
    d += `M${f(n[0].x)} ${f(n[0].y)}`;
    for (let i = 1; i < n.length; i++) d += piece(n[i - 1], n[i]);
    if (sub.closed) {
      const last = n[n.length - 1];
      if (n.length > 1 && (last.hout || n[0].hin)) d += piece(last, n[0]);
      d += 'Z';
    }
  }
  return d;
}

// ─── Bézier geometry ────────────────────────────────────────────────────────

const lerp = (a, b, t) => ({ x: a.x + (b.x - a.x) * t, y: a.y + (b.y - a.y) * t });
const copyPoint = (p) => (p ? { x: p.x, y: p.y } : null);
const copySubs = (subs) => subs.map((s) => ({
  closed: s.closed,
  nodes: s.nodes.map((n) => ({ x: n.x, y: n.y, hin: copyPoint(n.hin), hout: copyPoint(n.hout), smooth: !!n.smooth })),
}));

/** How many pieces a subpath has: a closed one of several points also runs from its last to its first. */
const pieceCount = (sub) => (sub.closed && sub.nodes.length > 1 ? sub.nodes.length : Math.max(0, sub.nodes.length - 1));

/** Piece `i` of a subpath as its four control points. */
function pieceOf(sub, i) {
  const a = sub.nodes[i], b = sub.nodes[(i + 1) % sub.nodes.length];
  return { a, b, curved: !!(a.hout || b.hin), p: [a, a.hout || a, b.hin || b, b] };
}

function cubicAt(p, t) {
  const u = 1 - t;
  const w0 = u * u * u, w1 = 3 * u * u * t, w2 = 3 * u * t * t, w3 = t * t * t;
  return { x: w0 * p[0].x + w1 * p[1].x + w2 * p[2].x + w3 * p[3].x, y: w0 * p[0].y + w1 * p[1].y + w2 * p[2].y + w3 * p[3].y };
}

/** De Casteljau: the two halves of a cubic cut at t, as the five new control points and the cut. */
function splitCubic(p, t) {
  const q0 = lerp(p[0], p[1], t), q1 = lerp(p[1], p[2], t), q2 = lerp(p[2], p[3], t);
  const r0 = lerp(q0, q1, t), r1 = lerp(q1, q2, t);
  return { q0, r0, at: lerp(r0, r1, t), r1, q2 };
}

/** The parameters in (0, 1) where one coordinate of a cubic turns round. */
function turns(p0, p1, p2, p3) {
  const a = -p0 + 3 * p1 - 3 * p2 + p3, b = 2 * (p0 - 2 * p1 + p2), c = p1 - p0;
  const out = [];
  if (Math.abs(a) < 1e-12) {
    if (Math.abs(b) > 1e-12) out.push(-c / b);
  } else {
    const disc = b * b - 4 * a * c;
    if (disc >= 0) { const r = Math.sqrt(disc); out.push((-b + r) / (2 * a), (-b - r) / (2 * a)); }
  }
  return out.filter((t) => t > 0 && t < 1);
}

/** The exact box of a path's outline (the curve itself, not its handles). */
export function boundsOf(subs) {
  let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
  const take = (p) => { x0 = Math.min(x0, p.x); y0 = Math.min(y0, p.y); x1 = Math.max(x1, p.x); y1 = Math.max(y1, p.y); };
  for (const sub of subs) {
    for (const n of sub.nodes) take(n);
    for (let i = 0; i < pieceCount(sub); i++) {
      const piece = pieceOf(sub, i);
      if (!piece.curved) continue;
      const p = piece.p;
      for (const t of [...turns(p[0].x, p[1].x, p[2].x, p[3].x), ...turns(p[0].y, p[1].y, p[2].y, p[3].y)]) take(cubicAt(p, t));
    }
  }
  if (x0 === Infinity) return { x: 0, y: 0, w: 0, h: 0 };
  return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
}

/** Where on a cubic a point is nearest: {t, dist}. Coarse samples first, then the best one refined. */
function nearestOn(p, q) {
  const dist = (t) => { const s = cubicAt(p, t); return Math.hypot(s.x - q.x, s.y - q.y); };
  const STEPS = 24;
  let best = 0, bestDist = Infinity;
  for (let i = 0; i <= STEPS; i++) {
    const d = dist(i / STEPS);
    if (d < bestDist) { bestDist = d; best = i / STEPS; }
  }
  let lo = Math.max(0, best - 1 / STEPS), hi = Math.min(1, best + 1 / STEPS);
  for (let n = 0; n < 22; n++) {
    const m1 = lo + (hi - lo) / 3, m2 = hi - (hi - lo) / 3;
    if (dist(m1) < dist(m2)) hi = m2; else lo = m1;
  }
  const t = (lo + hi) / 2;
  return { t, dist: dist(t) };
}

const through = (m, p) => ({ x: m.a * p.x + m.c * p.y + m.e, y: m.b * p.x + m.d * p.y + m.f });

function inverse(m) {
  const det = m.a * m.d - m.b * m.c;
  return { a: m.d / det, b: -m.b / det, c: -m.c / det, d: m.a / det, e: (m.c * m.f - m.d * m.e) / det, f: (m.b * m.e - m.a * m.f) / det };
}

/** A copy of the points carried through an affine matrix (which keeps a Bézier a Bézier). */
function mapSubs(subs, m) {
  return subs.map((s) => ({
    closed: s.closed,
    nodes: s.nodes.map((n) => ({ ...through(m, n), hin: n.hin ? through(m, n.hin) : null, hout: n.hout ? through(m, n.hout) : null, smooth: !!n.smooth })),
  }));
}

/** An element's own units → the px of the frame it is drawn in; null while it is not drawn. */
function matrixOf(el) {
  const m = el && el.getScreenCTM ? el.getScreenCTM() : null;
  if (!m || !(m.a * m.d - m.b * m.c)) return null;
  return { a: m.a, b: m.b, c: m.c, d: m.d, e: m.e, f: m.f };
}

const lengthOf = (animated) => {
  try { return animated.baseVal.value; } catch { return 0; }
};

/** The outline of a basic shape as path data, so that it can be edited point by point. */
function shapeToD(el) {
  switch (el.localName) {
    case 'path':
      return el.getAttribute('d') || '';
    case 'rect': {
      const x = lengthOf(el.x), y = lengthOf(el.y), w = lengthOf(el.width), hgt = lengthOf(el.height);
      if (!(w > 0) || !(hgt > 0)) return '';
      const hasRx = el.hasAttribute('rx') && el.getAttribute('rx') !== 'auto';
      const hasRy = el.hasAttribute('ry') && el.getAttribute('ry') !== 'auto';
      let rx = hasRx ? lengthOf(el.rx) : hasRy ? lengthOf(el.ry) : 0;
      let ry = hasRy ? lengthOf(el.ry) : rx;
      rx = Math.min(Math.max(rx, 0), w / 2);
      ry = Math.min(Math.max(ry, 0), hgt / 2);
      if (!rx || !ry) return `M${x} ${y}H${x + w}V${y + hgt}H${x}Z`;
      return `M${x + rx} ${y}H${x + w - rx}A${rx} ${ry} 0 0 1 ${x + w} ${y + ry}V${y + hgt - ry}A${rx} ${ry} 0 0 1 ${x + w - rx} ${y + hgt}`
        + `H${x + rx}A${rx} ${ry} 0 0 1 ${x} ${y + hgt - ry}V${y + ry}A${rx} ${ry} 0 0 1 ${x + rx} ${y}Z`;
    }
    case 'circle':
    case 'ellipse': {
      const cx = lengthOf(el.cx), cy = lengthOf(el.cy);
      const rx = el.localName === 'circle' ? lengthOf(el.r) : lengthOf(el.rx);
      const ry = el.localName === 'circle' ? rx : lengthOf(el.ry);
      if (!(rx > 0) || !(ry > 0)) return '';
      return `M${cx - rx} ${cy}A${rx} ${ry} 0 1 1 ${cx + rx} ${cy}A${rx} ${ry} 0 1 1 ${cx - rx} ${cy}Z`;
    }
    case 'line':
      return `M${lengthOf(el.x1)} ${lengthOf(el.y1)}L${lengthOf(el.x2)} ${lengthOf(el.y2)}`;
    case 'polyline':
    case 'polygon': {
      const nums = (String(el.getAttribute('points') || '').match(/[+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?/g) || []).map(Number);
      if (nums.length < 4) return '';
      let d = '';
      for (let i = 0; i + 1 < nums.length; i += 2) d += `${i ? 'L' : 'M'}${nums[i]} ${nums[i + 1]}`;
      return el.localName === 'polygon' ? `${d}Z` : d;
    }
    default:
      return '';
  }
}

// ─── pasted SVG code, made safe ─────────────────────────────────────────────

const escapeAttr = (s) => String(s).replace(/&/g, '&amp;').replace(/"/g, '&quot;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
const escapeText = (s) => String(s).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');

const DROPPED = new Set(['script', 'foreignobject', 'iframe', 'object', 'embed', 'audio', 'video', 'canvas', 'handler', 'listener',
  'metadata', 'link', 'meta', 'style']);
const MOVING = new Set(['set', 'animate', 'animatetransform', 'animatemotion']);
const WORDY = new Set(['text', 'tspan', 'textPath', 'title', 'desc']);
const SAFE_PICTURE = /^data:image\/(png|jpe?g|gif|webp|avif);/i;
const squash = (v) => String(v).replace(/[\u0000- \u007f-\u009f]+/g, '').toLowerCase();

/** Does a value point at anything outside this drawing? `url(#a)` and `#a` point inside it. */
function pointsOutside(value) {
  const text = String(value);
  const urls = text.match(/url\(\s*(['"]?)([^'")]*)\1\s*\)/gi) || [];
  return urls.some((u) => !/^url\(\s*['"]?#/i.test(u));
}

function splitOutside(text, sep) {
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

/** The declarations of a style that paint only from inside the drawing. */
function safeDeclarations(style) {
  return splitOutside(String(style || ''), ';')
    .map((decl) => decl.trim())
    .filter((decl) => /^[a-zA-Z-]+\s*:/.test(decl) && !pointsOutside(decl) && !/javascript:|expression\(|@import|behavior\s*:|-moz-binding/i.test(squash(decl)))
    .join(';');
}

/** A drawing's own stylesheet would style the whole screen: its rules move onto the elements. */
function inlineStyles(root) {
  for (const sheet of [...root.querySelectorAll('style')]) {
    const css = String(sheet.textContent || '').replace(/\/\*[\s\S]*?\*\//g, '');
    const rule = /([^{}@;]+)\{([^{}]*)\}/g;
    let m;
    while ((m = rule.exec(css))) {
      const decl = safeDeclarations(m[2]);
      if (!decl) continue;
      let found = [];
      try {
        found = [...root.querySelectorAll(m[1].trim())];
        if (root.matches(m[1].trim())) found.unshift(root);
      } catch { continue; }
      // what an element says itself comes later in its style, so it still wins
      for (const el of found) el.setAttribute('style', `${decl};${el.getAttribute('style') || ''}`);
    }
    sheet.remove();
  }
}

function cleanElement(el, ids) {
  for (const child of [...el.childNodes]) {
    if (child.nodeType === 1) {
      const name = String(child.localName || '').toLowerCase();
      const foreign = child.namespaceURI !== NS || !!child.prefix;
      const drives = MOVING.has(name) && /href/i.test(child.getAttribute('attributeName') || '');
      if (foreign || DROPPED.has(name) || drives) { child.remove(); continue; }
      cleanElement(child, ids);
    } else if (child.nodeType !== 3) child.remove();
  }
  for (const attr of [...el.attributes]) {
    const name = attr.name;
    const lower = name.toLowerCase();
    const value = attr.value;
    if (lower === 'xmlns' || lower.startsWith('xmlns:')) { el.removeAttributeNode(attr); continue; }
    if (lower === 'href' || lower === 'xlink:href') {
      const inside = value.trim().startsWith('#');
      const picture = el.localName === 'image' && SAFE_PICTURE.test(value.trim());
      el.removeAttributeNode(attr);
      if (inside || picture) el.setAttribute('href', value.trim());
      continue;
    }
    const prefixed = name.includes(':') && !lower.startsWith('xml:');
    if (prefixed || lower.startsWith('on') || lower === 'src' || lower === 'data-cx' || squash(value).includes('javascript:') || (lower !== 'style' && pointsOutside(value))) {
      el.removeAttributeNode(attr);
      continue;
    }
    if (lower === 'style') {
      const kept = safeDeclarations(value);
      if (kept) el.setAttribute('style', kept); else el.removeAttributeNode(attr);
    }
  }
  if (el.localName === 'image' && !el.getAttribute('href')) { el.remove(); return; }
  const id = el.getAttribute('id');
  if (id) ids.add(id);
}

function writeElement(el, isRoot) {
  let out = `<${el.localName}`;
  if (isRoot) out += ` xmlns="${NS}"`;
  for (const attr of el.attributes) out += ` ${attr.name}="${escapeAttr(attr.value)}"`;
  out += '>';
  for (const child of el.childNodes) {
    if (child.nodeType === 1) out += writeElement(child, false);
    else if (child.nodeType === 3 && WORDY.has(el.localName)) out += escapeText(child.nodeValue);
  }
  return `${out}</${el.localName}>`;
}

const plainNumber = (v) => {
  const m = /^\s*([+-]?(?:\d+\.?\d*|\.\d+))(px)?\s*$/.exec(String(v == null ? '' : v));
  return m ? parseFloat(m[1]) : NaN;
};

/**
 * SVG code from outside, as markup that is safe to put into a screen: scripts, event attributes,
 * foreignObject, stylesheets and every reference that leaves the drawing are removed, ids are
 * made its own, and the root gets a viewBox and a size. `prepare(root, size)` may adjust the
 * root before it is written. Answers {html, width, height} or null when the text holds no drawing.
 */
export function sanitizeSvg(text, { prepare } = {}) {
  const source = String(text || '');
  if (source.length > MAX_SVG_TEXT) return null;
  const from = source.search(/<svg[\s>]/i);
  if (from < 0) return null;
  const code = source.slice(from);
  let root = null;
  try {
    const xml = new DOMParser().parseFromString(code, 'image/svg+xml');
    if (!xml.querySelector('parsererror') && xml.documentElement && xml.documentElement.localName === 'svg') root = xml.documentElement;
  } catch { root = null; }
  if (!root) {
    // code that is not well-formed XML is read the forgiving way a page would read it
    const page = new DOMParser().parseFromString(code, 'text/html');
    root = page.querySelector('svg');
  }
  if (!root || root.namespaceURI !== NS) return null;

  inlineStyles(root);
  const ids = new Set();
  cleanElement(root, ids);

  // ids are shared by the whole screen: this drawing's become its own
  if (ids.size) {
    const prefix = `v${Math.random().toString(36).slice(2, 7)}-`;
    const all = [root, ...root.querySelectorAll('*')];
    for (const el of all) {
      for (const attr of [...el.attributes]) {
        let value = attr.value;
        if (attr.name === 'id' && ids.has(value)) value = prefix + value;
        else if (attr.name === 'href' && value.startsWith('#') && ids.has(value.slice(1))) value = `#${prefix}${value.slice(1)}`;
        else if (value.includes('url(')) {
          value = value.replace(/url\(\s*(['"]?)#([^'")\s]+)\1\s*\)/g, (whole, q, id) => (ids.has(id) ? `url(#${prefix}${id})` : whole));
        }
        if (value !== attr.value) el.setAttribute(attr.name, value);
      }
    }
  }

  let box = (root.getAttribute('viewBox') || '').trim().split(/[\s,]+/).map(Number);
  let width = plainNumber(root.getAttribute('width'));
  let height = plainNumber(root.getAttribute('height'));
  if (box.length !== 4 || box.some((n) => !Number.isFinite(n)) || !(box[2] > 0) || !(box[3] > 0)) {
    box = [0, 0, width > 0 ? width : 300, height > 0 ? height : 150];
    root.setAttribute('viewBox', box.join(' '));
  }
  if (!(width > 0) && !(height > 0)) { width = box[2]; height = box[3]; }
  else if (!(width > 0)) width = (height * box[2]) / box[3];
  else if (!(height > 0)) height = (width * box[3]) / box[2];
  // a drawing made at poster size arrives at a size a screen can hold
  const most = 640;
  if (width > most) { height = (height * most) / width; width = most; }
  const size = { width: Math.round(width * 100) / 100, height: Math.round(height * 100) / 100 };
  root.setAttribute('width', String(size.width));
  root.setAttribute('height', String(size.height));
  root.removeAttribute('x');
  root.removeAttribute('y');
  root.removeAttribute('version');
  const own = root.getAttribute('style');
  root.setAttribute('style', `max-width:100%;height:auto;flex:0 0 auto${own ? `;${own}` : ''}`);
  if (prepare) prepare(root, size);
  return { html: writeElement(root, true), width: size.width, height: size.height };
}

// ─── the board's own chrome for these tools ─────────────────────────────────

const STYLE_ID = 'cx-vector-style';
const CSS = `
.cx-actions{position:absolute;right:12px;top:12px;display:flex;gap:6px;}
.cx-actions .detent{background:var(--ground);}
.cx-tools{position:absolute;left:50%;top:12px;transform:translateX(-50%);display:flex;align-items:center;gap:8px;flex-wrap:wrap;
  max-width:calc(100% - 24px);padding:6px 8px;border:1px solid var(--rubric);background:var(--ground);user-select:none;-webkit-user-select:none;}
.cx-vec-ink{position:absolute;left:0;top:0;width:0;height:0;pointer-events:none;}
.cx-vec-ink svg{position:absolute;left:0;top:0;overflow:visible;}
.cx-vec-ink path{fill:none;stroke:var(--rubric);stroke-width:1;vector-effect:non-scaling-stroke;}
.cx-vec-ink path.band{stroke-dasharray:3 3;}
.cx-vec-ink path.arms{stroke:var(--rubric-deep);}
.cx-vec-node{position:absolute;width:5px;height:5px;background:var(--ground);box-shadow:inset 0 0 0 1px var(--rubric);pointer-events:none;}
.cx-vec-node.on,.cx-vec-node.first{background:var(--rubric);}
.cx-vec-node.first{outline:1px solid var(--rubric);outline-offset:2px;}
.cx-vec-arm{position:absolute;width:5px;height:5px;background:var(--ground);box-shadow:inset 0 0 0 1px var(--rubric-deep);transform:rotate(45deg);pointer-events:none;}
.cx-sec{margin-top:10px;padding-top:2px;border-top:1px solid var(--rule);}
.cx-fold{display:flex;align-items:center;gap:7px;width:100%;height:22px;padding:0;border:0;background:transparent;cursor:pointer;text-align:left;}
.cx-fold:hover .ap{color:var(--ink);}
.cx-fold .ap:last-child{margin-left:auto;}
`;

function addStyles() {
  if (document.getElementById(STYLE_ID)) return;
  const node = document.createElement('style');
  node.id = STYLE_ID;
  node.textContent = CSS;
  document.head.appendChild(node);
}

/** The row of actions every board module adds its button to (made by whichever comes first). */
function actionBar(board) {
  let bar = document.getElementById('cx-actions');
  if (!bar) {
    bar = board.util.h('div', { id: 'cx-actions', class: 'cx-actions', 'data-ui': '', role: 'group', 'aria-label': 'Add to the board' });
    board.layers.top.appendChild(bar);
  }
  return bar;
}

// ─── install ────────────────────────────────────────────────────────────────

const TOOLS = [
  ['points', 'Points'], ['pen', 'Pen'], ['rect', 'Rectangle'], ['ellipse', 'Ellipse'], ['line', 'Line'], ['polygon', 'Polygon'], ['star', 'Star'],
];
const SIDES = [['Three', 3], ['Five', 5], ['Six', 6], ['Eight', 8]];
const TIPS = [['Four', 4], ['Five', 5], ['Six', 6], ['Eight', 8]];
const WEIGHTS = [['Hairline', 1], ['Regular', 2], ['Bold', 4]];
const CAPS = [['Flat', 'butt'], ['Round', 'round'], ['Square', 'square']];
const JOINS = [['Sharp', 'miter'], ['Round', 'round'], ['Cut', 'bevel']];

export function install(board) {
  const { h, place, clamp, partId, nextPartSibling } = board.util;
  const state = board.state;
  addStyles();

  let tool = 'pen';
  let sides = 6;
  let tips = 5;
  let floating = false;         // false: a new drawing joins the layout; true: it stays where it was drawn
  let strip = null;             // the tool strip shown in Draw mode
  let pen = null;               // {frame, nodes, hover, press}: the path being drawn (page px of its screen)
  let shape = null;             // {frame, kind, a, b}: the shape being dragged out (page px)
  let target = null;            // {frameId, part, key, subs, sel}: the path whose points are shown
  let loose = null;             // {frameId, part}: a basic shape that is not a path yet
  let made = null;              // {frameId, part}: the path drawn last
  let drag = null;              // a point, handle or corner being dragged
  let lastLoc = null;
  let hover = null;             // what of the target is under an idle pointer
  let paint = 'stroke';         // which paint the swatches of the style box set
  let open = true;              // is the Vector section of the style box unfolded

  // ─── reading a screen ─────────────────────────────────────────────────────

  const isVector = (el) => !!el && el.namespaceURI === NS;
  const rootOf = (el) => (el.localName === 'svg' && !el.ownerSVGElement ? el : el.ownerSVGElement ? outermost(el) : null);

  function outermost(el) {
    let svg = el.ownerSVGElement;
    while (svg && svg.ownerSVGElement) svg = svg.ownerSVGElement;
    return svg;
  }

  function isDrawn(el) {
    for (let n = el.parentNode; n && n.nodeType === 1; n = n.parentNode) if (UNDRAWN.has(n.localName)) return false;
    return true;
  }

  /** The shapes of a drawing that are drawn (not definitions) and are parts of the screen. */
  function shapesIn(el) {
    const list = SHAPES.has(el.localName) ? [el] : [...el.querySelectorAll(SHAPE_SELECTOR)];
    return list.filter((s) => partId(s) && isDrawn(s));
  }

  function scrollOf(frame) {
    const doc = frame.doc;
    const se = doc ? doc.scrollingElement || doc.documentElement : null;
    return se ? { x: se.scrollLeft, y: se.scrollTop } : { x: 0, y: 0 };
  }

  /** A located pointer as a point of the screen's whole page (so that scrolling does not move it). */
  function pagePoint(frame, loc) {
    const p = board.pointIn(frame, loc);
    const s = scrollOf(frame);
    return { x: p.fx + s.x, y: p.fy + s.y };
  }

  /** A page point in the frame's overlay layer. */
  function toLayer(frame, p) {
    const s = scrollOf(frame);
    return { x: (p.x - s.x) * state.zoom, y: (p.y - s.y) * state.zoom };
  }

  const boardPoint = (frame, layerPoint) => {
    const o = board.originOf(frame);
    return { x: layerPoint.x + o.x, y: layerPoint.y + o.y };
  };

  const pxNumber = (v) => parseFloat(v) || 0;

  function viewBoxOf(svg) {
    const box = (svg.getAttribute('viewBox') || '').trim().split(/[\s,]+/).map(Number);
    if (box.length !== 4 || box.some((n) => !Number.isFinite(n)) || !(box[2] > 0) || !(box[3] > 0)) return null;
    return { x: box[0], y: box[1], w: box[2], h: box[3] };
  }

  /** How many digits a path keeps, from how large one of its units is drawn. */
  function digitsFor(el) {
    const m = matrixOf(el);
    const scale = m ? Math.sqrt(Math.abs(m.a * m.d - m.b * m.c)) : 1;
    return clamp(Math.ceil(Math.log10(Math.max(scale, 1e-6))) + 2, 1, 6);
  }

  const round2 = (v) => Math.round(v * 100) / 100;

  // ─── a new drawing ────────────────────────────────────────────────────────

  /**
   * Put a finished outline (page px of `frame`) into the screen as an <svg> the size of its
   * bounds: at the place in the layout nearest to where it was drawn, or, with "Where drawn",
   * lifted out of the flow at exactly that spot.
   */
  function insertDrawing(frame, subs, label) {
    if (!frame || !frame.ready) return Promise.resolve(null);
    const b = boundsOf(subs);
    const pad = 1;                               // half of the regular line weight
    const w = Math.max(2, Math.ceil(b.w + pad * 2)), hgt = Math.max(2, Math.ceil(b.h + pad * 2));
    const local = mapSubs(subs, { a: 1, b: 0, c: 0, d: 1, e: pad - b.x, f: pad - b.y });
    const d = serializePath(local, 2);
    const s = scrollOf(frame);
    const cx = clamp(b.x + b.w / 2 - s.x, 0, frame.width - 1), cy = clamp(b.y + b.h / 2 - s.y, 0, frame.height - 1);
    const drop = board.editor ? board.editor.dropAt(frame, cx, cy, [], ['svg']) : null;
    const root = frame.doc.querySelector('[data-cx]');
    const container = drop && drop.container.isConnected ? drop.container : root;
    if (!container) { board.notify('This screen has no part to hold a drawing.', 'Draw'); return Promise.resolve(null); }
    const svg = (style) => `<svg xmlns="${NS}" data-vector="board" width="${w}" height="${hgt}" viewBox="0 0 ${w} ${hgt}" fill="none" stroke="currentColor" `
      + `stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="${style}"><path d="${d}"></path></svg>`;
    let done;
    if (floating) {
      const cr = frame.rect(container);
      const left = round2(b.x - s.x - pad - (cr.x + container.clientLeft) + container.scrollLeft);
      const top = round2(b.y - s.y - pad - (cr.y + container.clientTop) + container.scrollTop);
      const ops = [];
      if (frame.win.getComputedStyle(container).position === 'static') ops.push({ op: 'set_style', part: partId(container), prop: 'position', value: 'relative' });
      ops.push({ op: 'insert', into: partId(container), html: svg(`position:absolute;left:${left}px;top:${top}px;overflow:visible`) });
      done = board.commit(frame, ops, { summary: `Drew ${label} where it was drawn` });
    } else if (drop && drop.container.isConnected) {
      done = board.editor.insertAt(frame, drop, svg('display:block;flex:0 0 auto;overflow:visible'), label);
    } else {
      done = board.commit(frame, [{ op: 'insert', into: partId(container), html: svg('display:block;flex:0 0 auto;overflow:visible') }], { summary: `Drew ${label}` });
    }
    return done.then((res) => {
      const svgEl = res && res.created && res.created.length ? frame.part(res.created[res.created.length - 1]) : null;
      const path = svgEl ? shapesIn(svgEl)[0] : null;
      if (path) {
        made = { frameId: frame.id, part: partId(path) };
        if (board.editor) board.editor.select(frame, [svgEl]);
      }
      board.requestDraw();
      return res;
    });
  }

  // ─── the pen ──────────────────────────────────────────────────────────────

  /** With Shift, a point keeps to the eight compass directions from the point before it. */
  function compass(from, p, on) {
    if (!on || !from) return p;
    const dx = p.x - from.x, dy = p.y - from.y;
    const len = Math.hypot(dx, dy);
    const angle = Math.round(Math.atan2(dy, dx) / (Math.PI / 4)) * (Math.PI / 4);
    return { x: from.x + Math.cos(angle) * len, y: from.y + Math.sin(angle) * len };
  }

  function nearFirst(loc) {
    if (!pen || pen.nodes.length < 2) return false;
    const first = boardPoint(pen.frame, toLayer(pen.frame, pen.nodes[0]));
    return Math.hypot(first.x - loc.ox, first.y - loc.oy) <= REACH + 1;
  }

  function penDown(e, loc) {
    if (!pen) {
      if (!loc.frame || !loc.frame.ready) return;
      pen = { frame: loc.frame, nodes: [], hover: null, press: null };
    }
    if (nearFirst(loc)) { finishPen(true); return; }
    const last = pen.nodes[pen.nodes.length - 1] || null;
    const p = compass(last, pagePoint(pen.frame, loc), e.shiftKey);
    pen.nodes.push({ x: p.x, y: p.y, hin: null, hout: null, smooth: false });
    pen.press = { ox: loc.ox, oy: loc.oy, moved: false };
    pen.hover = null;
    board.requestDraw();
  }

  function penMove(e, loc) {
    if (!pen) return;
    const p = pagePoint(pen.frame, loc);
    if (pen.press) {
      if (!pen.press.moved && Math.hypot(loc.ox - pen.press.ox, loc.oy - pen.press.oy) < SLOP) return;
      pen.press.moved = true;
      // dragging away from a new point pulls its handles out: a smooth point
      const n = pen.nodes[pen.nodes.length - 1];
      const out = compass(n, p, e.shiftKey);
      n.hout = out;
      n.hin = { x: 2 * n.x - out.x, y: 2 * n.y - out.y };
      n.smooth = true;
    } else {
      pen.hover = compass(pen.nodes[pen.nodes.length - 1] || null, p, e.shiftKey);
    }
    board.requestDraw();
  }

  function finishPen(close) {
    const p = pen;
    pen = null;
    board.requestDraw();
    if (!p || p.nodes.length < 2) return;
    const first = p.nodes[0];
    // closing onto a smooth first point keeps it smooth
    if (close && first.hout && !first.hin) first.hin = { x: 2 * first.x - first.hout.x, y: 2 * first.y - first.hout.y };
    insertDrawing(p.frame, [{ nodes: p.nodes, closed: !!close }], close ? 'an outline' : 'a line');
  }

  // ─── shapes ───────────────────────────────────────────────────────────────

  /** The box a drag spans; with Shift a square (or, for a line, one of the compass directions). */
  function spanOf(sh, shift) {
    let { x: bx, y: by } = sh.b;
    if (sh.kind === 'line') {
      const p = compass(sh.a, sh.b, shift);
      return { a: sh.a, b: p };
    }
    if (shift) {
      const side = Math.max(Math.abs(bx - sh.a.x), Math.abs(by - sh.a.y));
      bx = sh.a.x + Math.sign(bx - sh.a.x || 1) * side;
      by = sh.a.y + Math.sign(by - sh.a.y || 1) * side;
    }
    return { a: sh.a, b: { x: bx, y: by } };
  }

  function shapeSubs(kind, a, b) {
    const corner = (x, y) => ({ x, y, hin: null, hout: null, smooth: false });
    if (kind === 'line') return [{ nodes: [corner(a.x, a.y), corner(b.x, b.y)], closed: false }];
    const x0 = Math.min(a.x, b.x), y0 = Math.min(a.y, b.y), x1 = Math.max(a.x, b.x), y1 = Math.max(a.y, b.y);
    const cx = (x0 + x1) / 2, cy = (y0 + y1) / 2, rx = (x1 - x0) / 2, ry = (y1 - y0) / 2;
    if (kind === 'rect') return [{ nodes: [corner(x0, y0), corner(x1, y0), corner(x1, y1), corner(x0, y1)], closed: true }];
    if (kind === 'ellipse') {
      const kx = rx * KAPPA, ky = ry * KAPPA;
      const round = (x, y, ix, iy, ox, oy) => ({ x, y, hin: { x: ix, y: iy }, hout: { x: ox, y: oy }, smooth: true });
      return [{
        closed: true,
        nodes: [
          round(cx, y0, cx - kx, y0, cx + kx, y0),
          round(x1, cy, x1, cy - ky, x1, cy + ky),
          round(cx, y1, cx + kx, y1, cx - kx, y1),
          round(x0, cy, x0, cy + ky, x0, cy - ky),
        ],
      }];
    }
    const nodes = [];
    const count = kind === 'star' ? tips * 2 : sides;
    for (let i = 0; i < count; i++) {
      const angle = -Math.PI / 2 + (i * 2 * Math.PI) / count;
      const r = kind === 'star' && i % 2 ? 0.45 : 1;
      nodes.push(corner(cx + Math.cos(angle) * rx * r, cy + Math.sin(angle) * ry * r));
    }
    return [{ nodes, closed: true }];
  }

  const SHAPE_WORDS = { rect: 'a rectangle', ellipse: 'an ellipse', line: 'a line', polygon: 'a polygon', star: 'a star' };

  // ─── the path whose points are shown ──────────────────────────────────────

  function setTarget(frame, el) {
    loose = null;
    if (!el || !frame) { target = null; board.requestDraw(); return; }
    const part = partId(el);
    if (target && target.frameId === frame.id && target.part === part) return;
    const key = el.getAttribute('d') || '';
    target = { frameId: frame.id, part, key, subs: parsePath(key), sel: new Set() };
    board.setCurrent(frame.id);
    board.requestDraw();
  }

  /** The target with its element and frame, read again when the path changed under it (an undo). */
  function live() {
    if (!target) return null;
    const frame = board.frames.get(target.frameId);
    const el = frame && frame.ready ? frame.part(target.part) : null;
    if (!el || el.localName !== 'path') {
      if (frame && frame.ready && !frame.pending && !frame.refreshing) target = null;
      return null;
    }
    const now = el.getAttribute('d') || '';
    if (now !== target.key && !drag) {
      target.key = now;
      target.subs = parsePath(now);
      target.sel.clear();
    }
    return { ...target, t: target, frame, el, svg: rootOf(el) };
  }

  const keyOf = (si, ni) => `${si}:${ni}`;
  const chosen = (t) => [...t.sel].map((k) => k.split(':').map(Number)).filter(([si, ni]) => t.subs[si] && t.subs[si].nodes[ni]);

  /** What of the target is under a located pointer: a handle, a point, a corner of its box, a piece. */
  function hitTarget(t, loc) {
    const m = matrixOf(t.el);
    if (!m) return null;
    const o = board.originOf(t.frame), z = state.zoom;
    const B = (p) => { const c = through(m, p); return { x: o.x + c.x * z, y: o.y + c.y * z }; };
    const reach = (p) => { const q = B(p); return Math.hypot(q.x - loc.ox, q.y - loc.oy); };
    for (const [si, ni] of chosen(t.t)) {
      const n = t.subs[si].nodes[ni];
      if (n.hout && reach(n.hout) <= REACH) return { kind: 'handle', si, ni, which: 'hout' };
      if (n.hin && reach(n.hin) <= REACH) return { kind: 'handle', si, ni, which: 'hin' };
    }
    let best = null;
    t.subs.forEach((sub, si) => sub.nodes.forEach((n, ni) => {
      const d = reach(n);
      if (d <= REACH && (!best || d < best.d)) best = { kind: 'node', si, ni, d };
    }));
    if (best) return best;
    if (t.svg && partId(t.svg)) {
      const b = board.topBox(t.frame, board.layerBox(t.frame, t.svg));
      const corners = { nw: [b.x, b.y], ne: [b.x + b.w, b.y], sw: [b.x, b.y + b.h], se: [b.x + b.w, b.y + b.h] };
      for (const [corner, [x, y]] of Object.entries(corners)) {
        if (Math.abs(loc.ox - x) <= REACH && Math.abs(loc.oy - y) <= REACH) return { kind: 'corner', corner };
      }
    }
    const q = { x: loc.ox, y: loc.oy };
    t.subs.forEach((sub, si) => {
      for (let i = 0; i < pieceCount(sub); i++) {
        const near = nearestOn(pieceOf(sub, i).p.map(B), q);
        if (near.dist <= REACH && (!best || near.dist < best.d)) best = { kind: 'piece', si, i, at: near.t, d: near.dist };
      }
    });
    return best;
  }

  /** The Ops that fit a board-made drawing's box to its outline again after a point moved. */
  function refitOps(frame, el, subs) {
    const svg = el.parentNode;
    if (!svg || svg.localName !== 'svg' || svg.getAttribute('data-vector') !== 'board' || !partId(svg)) return [];
    if (el.hasAttribute('transform') || svg.querySelectorAll(SHAPE_SELECTOR).length !== 1) return [];
    const vb = viewBoxOf(svg);
    const r = frame.rect(svg);
    if (!vb || !(r.w > 0) || !(r.h > 0)) return [];
    const sx = r.w / vb.w, sy = r.h / vb.h;
    const cs = frame.win.getComputedStyle(el);
    const pad = cs.stroke && cs.stroke !== 'none' ? Math.max(0.5, pxNumber(cs.strokeWidth) / 2) : 0;
    const b = boundsOf(subs);
    const next = { x: round2(b.x - pad), y: round2(b.y - pad), w: Math.max(1, round2(b.w + pad * 2)), h: Math.max(1, round2(b.h + pad * 2)) };
    if (Math.abs(next.x - vb.x) < 0.01 && Math.abs(next.y - vb.y) < 0.01 && Math.abs(next.w - vb.w) < 0.01 && Math.abs(next.h - vb.h) < 0.01) return [];
    const id = partId(svg);
    const w = round2(next.w * sx), hgt = round2(next.h * sy);
    const ops = [
      { op: 'set_attr', part: id, name: 'viewBox', value: `${next.x} ${next.y} ${next.w} ${next.h}` },
      { op: 'set_attr', part: id, name: 'width', value: String(w) },
      { op: 'set_attr', part: id, name: 'height', value: String(hgt) },
    ];
    if (svg.style.width) ops.push({ op: 'set_style', part: id, prop: 'width', value: `${w}px` });
    if (svg.style.height) ops.push({ op: 'set_style', part: id, prop: 'height', value: `${hgt}px` });
    // a drawing that sits where it was drawn keeps its outline where it is
    if (svg.style.position === 'absolute') {
      if (/px$/.test(svg.style.left)) ops.push({ op: 'set_style', part: id, prop: 'left', value: `${round2(pxNumber(svg.style.left) + (next.x - vb.x) * sx)}px` });
      if (/px$/.test(svg.style.top)) ops.push({ op: 'set_style', part: id, prop: 'top', value: `${round2(pxNumber(svg.style.top) + (next.y - vb.y) * sy)}px` });
    }
    return ops;
  }

  /** Save the target's points as its path data (the element still holds the old data here). */
  function commitPoints(t, summary) {
    const real = t.t;
    const d = serializePath(real.subs, digitsFor(t.el));
    if (d === (t.el.getAttribute('d') || '')) return Promise.resolve(null);
    const ops = [{ op: 'set_attr', part: real.part, name: 'd', value: d }, ...refitOps(t.frame, t.el, real.subs)];
    real.key = d;
    return board.commit(t.frame, ops, { summary });
  }

  /** Give a point handles along the line through its neighbours, or take them away. */
  function toggleSmooth(sub, ni) {
    const nodes = sub.nodes;
    const n = nodes[ni];
    if (n.hin || n.hout) { n.hin = null; n.hout = null; n.smooth = false; return 'sharp'; }
    const count = nodes.length;
    const prev = ni > 0 ? nodes[ni - 1] : sub.closed ? nodes[count - 1] : null;
    const next = ni < count - 1 ? nodes[ni + 1] : sub.closed ? nodes[0] : null;
    if (prev && next && prev !== next && prev !== n && next !== n) {
      const dx = next.x - prev.x, dy = next.y - prev.y;
      const len = Math.hypot(dx, dy) || 1;
      const ux = dx / len, uy = dy / len;
      const before = Math.hypot(n.x - prev.x, n.y - prev.y) / 3, after = Math.hypot(next.x - n.x, next.y - n.y) / 3;
      n.hin = { x: n.x - ux * before, y: n.y - uy * before };
      n.hout = { x: n.x + ux * after, y: n.y + uy * after };
      n.smooth = true;
    } else if (next && next !== n) n.hout = lerp(n, next, 1 / 3);
    else if (prev && prev !== n) n.hin = lerp(n, prev, 1 / 3);
    return 'smooth';
  }

  /** Cut piece `i` of a subpath at `at` and put a point there; the outline keeps its shape. */
  function addPoint(sub, i, at) {
    const piece = pieceOf(sub, i);
    let node;
    if (piece.curved) {
      const cut = splitCubic(piece.p, at);
      piece.a.hout = cut.q0;
      piece.b.hin = cut.q2;
      piece.a.smooth = isSmooth(piece.a);
      piece.b.smooth = isSmooth(piece.b);
      node = { x: cut.at.x, y: cut.at.y, hin: cut.r0, hout: cut.r1, smooth: true };
    } else {
      const p = lerp(piece.a, piece.b, at);
      node = { x: p.x, y: p.y, hin: null, hout: null, smooth: false };
    }
    sub.nodes.splice(i + 1, 0, node);
    return i + 1;
  }

  function removeChosen() {
    const t = live();
    if (!t || !t.t.sel.size) return false;
    const real = t.t;
    const gone = chosen(real).length;
    real.subs = real.subs
      .map((sub, si) => ({ ...sub, nodes: sub.nodes.filter((n, ni) => !real.sel.has(keyOf(si, ni))) }))
      .filter((sub) => sub.nodes.length >= 2);
    real.sel.clear();
    if (!real.subs.length) {
      // nothing is left of the outline: the path goes, and its drawing with it when it held nothing else
      const svg = t.svg;
      const alone = svg && partId(svg) && shapesIn(svg).length === 1;
      const part = alone ? partId(svg) : real.part;
      target = null;
      board.commit(t.frame, [{ op: 'remove', part }], { summary: 'Removed the drawing' });
      return true;
    }
    commitPoints(t, gone === 1 ? 'Removed a point of the drawing' : `Removed ${gone} points of the drawing`);
    return true;
  }

  function nudgeChosen(dx, dy) {
    const t = live();
    if (!t || !t.t.sel.size) return false;
    const m = matrixOf(t.el);
    if (!m) return false;
    const inv = inverse(m);
    // one screen px, in the path's own units
    const ux = inv.a * dx + inv.c * dy, uy = inv.b * dx + inv.d * dy;
    for (const [si, ni] of chosen(t.t)) shift(t.subs[si].nodes[ni], ux, uy);
    commitPoints(t, 'Moved a point of the drawing');
    return true;
  }

  function shift(n, dx, dy) {
    n.x += dx; n.y += dy;
    if (n.hin) { n.hin.x += dx; n.hin.y += dy; }
    if (n.hout) { n.hout.x += dx; n.hout.y += dy; }
  }

  // ─── replacing a whole drawing (a change to its structure) ────────────────

  /**
   * Swap an <svg> for a changed copy of itself: one remove and one insert, so the change is one
   * step of history. `change(copy)` edits the copy. Answers the new <svg> element, or null.
   */
  function replaceDrawing(frame, svg, change, summary) {
    const parent = svg.parentElement;
    if (!partId(svg) || !parent || !partId(parent)) {
      board.notify('This drawing is the whole screen and cannot be changed here.', 'Draw');
      return Promise.resolve(null);
    }
    const copy = svg.cloneNode(true);
    change(copy);
    const ops = [
      { op: 'remove', part: partId(svg) },
      { op: 'insert', into: partId(parent), before: partId(nextPartSibling(svg)) || undefined, html: copy.outerHTML },
    ];
    return board.commit(frame, ops, { summary }).then((res) => (res && res.created.length ? frame.part(res.created[res.created.length - 1]) : null));
  }

  /** A rect, circle, ellipse, line, polyline or polygon becomes a path with the same outline. */
  function makeEditable(frame, el) {
    const svg = rootOf(el);
    const d = shapeToD(el);
    if (!svg || !d) return;
    const index = [...svg.querySelectorAll(SHAPE_SELECTOR)].indexOf(el);
    const drop = new Set(['x', 'y', 'width', 'height', 'rx', 'ry', 'cx', 'cy', 'r', 'x1', 'y1', 'x2', 'y2', 'points', 'data-cx']);
    replaceDrawing(frame, svg, (copy) => {
      const old = copy.querySelectorAll(SHAPE_SELECTOR)[index];
      const path = copy.ownerDocument.createElementNS(NS, 'path');
      for (const attr of old.attributes) if (!drop.has(attr.name)) path.setAttribute(attr.name, attr.value);
      path.setAttribute('d', d);
      old.replaceWith(path);
    }, 'Made a shape editable point by point').then((fresh) => {
      const path = fresh ? fresh.querySelectorAll(SHAPE_SELECTOR)[index] : null;
      if (path && path.localName === 'path' && partId(path)) setTarget(frame, path);
    });
    loose = null;
  }

  /** The shape of a drawing under a located pointer: {frame, el}, or null over anything else. */
  function shapeAt(loc) {
    const hit = board.pick(loc);
    if (!hit) return null;
    const el = isVector(hit.raw) ? hit.raw : hit.el;
    if (!isVector(el)) return null;
    if (SHAPES.has(el.localName) && partId(el) && isDrawn(el)) return { frame: hit.frame, el };
    const svg = rootOf(el);
    const shapes = svg ? shapesIn(svg) : [];
    if (!shapes.length) return null;
    // a press inside the drawing but off its thin lines takes the smallest shape around the pointer
    let best = null;
    for (const s of shapes) {
      const r = hit.frame.rect(s);
      const inside = loc.fx >= r.x - 2 && loc.fx <= r.x + r.w + 2 && loc.fy >= r.y - 2 && loc.fy <= r.y + r.h + 2;
      const size = r.w * r.h;
      if (inside && (!best || size < best.size)) best = { el: s, size };
    }
    return { frame: hit.frame, el: best ? best.el : shapes[0] };
  }

  function take(found) {
    if (!found) return false;
    if (found.el.localName === 'path') setTarget(found.frame, found.el);
    else { target = null; loose = { frameId: found.frame.id, part: partId(found.el) }; board.setCurrent(found.frame.id); }
    board.requestDraw();
    return true;
  }

  // ─── dragging points, handles and corners ─────────────────────────────────

  function localPoint(t, loc, inv) {
    const p = board.pointIn(t.frame, loc);
    return through(inv, { x: p.fx, y: p.fy });
  }

  function pointsDown(e, loc) {
    const t = live();
    const hit = t ? hitTarget(t, loc) : null;
    if (t && hit && hit.kind !== 'piece') {
      const m = matrixOf(t.el);
      if (!m) return;
      const real = t.t;
      if (hit.kind === 'node') {
        const key = keyOf(hit.si, hit.ni);
        if (e.shiftKey) { if (real.sel.has(key)) real.sel.delete(key); else real.sel.add(key); }
        else if (!real.sel.has(key)) { real.sel.clear(); real.sel.add(key); }
        if (!real.sel.has(key)) { board.requestDraw(); return; }
      }
      if (hit.kind === 'corner') {
        const r = t.frame.rect(t.svg);
        const p = board.pointIn(t.frame, loc);
        drag = {
          kind: 'scale', corner: hit.corner, frame: t.frame, svg: t.svg, r, x: p.fx, y: p.fy, moved: false, w: r.w, h: r.h,
          saved: { width: t.svg.style.getPropertyValue('width'), height: t.svg.style.getPropertyValue('height'), left: t.svg.style.getPropertyValue('left'), top: t.svg.style.getPropertyValue('top') },
        };
      } else {
        const inv = inverse(m);
        drag = {
          kind: hit.kind, si: hit.si, ni: hit.ni, which: hit.which, frame: t.frame, el: t.el, inv,
          start: localPoint(t, loc, inv), ox: loc.ox, oy: loc.oy, moved: false,
          before: copySubs(real.subs), saved: t.el.getAttribute('d') || '', digits: digitsFor(t.el),
        };
      }
      board.beginGesture();
      board.requestDraw();
      return;
    }
    if (hit && hit.kind === 'piece') return;                 // a press on the outline keeps the path
    const found = shapeAt(loc);
    if (t && found && found.el === t.el) { t.t.sel.clear(); board.requestDraw(); return; }
    if (take(found)) return;
    if (t && t.t.sel.size) t.t.sel.clear(); else { target = null; loose = null; }
    board.requestDraw();
  }

  function dragMove(e, loc) {
    const g = drag;
    if (!g.moved && g.kind !== 'scale' && Math.hypot(loc.ox - g.ox, loc.oy - g.oy) < SLOP) return;
    if (g.kind === 'scale') { scaleMove(loc); return; }
    const t = live();
    if (!t || t.el !== g.el) { cancelDrag(); return; }
    g.moved = true;
    const real = t.t;
    const now = localPoint(t, loc, g.inv);
    const dx = now.x - g.start.x, dy = now.y - g.start.y;
    real.subs = copySubs(g.before);
    if (g.kind === 'node') {
      for (const [si, ni] of chosen(real)) shift(real.subs[si].nodes[ni], dx, dy);
    } else {
      const n = real.subs[g.si].nodes[g.ni];
      const other = g.which === 'hout' ? 'hin' : 'hout';
      n[g.which] = { x: n[g.which].x + dx, y: n[g.which].y + dy };
      if (e.altKey) n.smooth = false;                        // Alt breaks the point: each handle goes its own way
      else if (n.smooth && n[other]) {
        const hx = n[g.which].x - n.x, hy = n[g.which].y - n.y;
        const len = Math.hypot(hx, hy);
        const keep = Math.hypot(n[other].x - n.x, n[other].y - n.y);
        if (len > 1e-9) n[other] = { x: n.x - (hx / len) * keep, y: n.y - (hy / len) * keep };
      }
    }
    // shown on the page itself while the pointer is down; the Op is written when it is let go
    const d = serializePath(real.subs, g.digits);
    real.key = d;
    g.el.setAttribute('d', d);
  }

  function scaleMove(loc) {
    const g = drag;
    const p = board.pointIn(g.frame, loc);
    const dx = (p.fx - g.x) * (g.corner.includes('e') ? 1 : -1), dy = (p.fy - g.y) * (g.corner.includes('s') ? 1 : -1);
    if (!g.moved && Math.hypot(dx, dy) * state.zoom < SLOP) return;
    g.moved = true;
    // one factor for both sides: the drawing keeps its shape
    const least = 4 / Math.max(1, Math.min(g.r.w, g.r.h));
    const factor = Math.max(least, (g.r.w + dx) / g.r.w, (g.r.h + dy) / g.r.h);
    g.w = Math.max(1, Math.round(g.r.w * factor));
    g.h = Math.max(1, round2((g.w * g.r.h) / g.r.w));
    const s = g.svg.style;
    s.setProperty('width', `${g.w}px`);
    s.setProperty('height', `${g.h}px`);
    const moves = scaleShift(g);
    if (moves.left != null) s.setProperty('left', `${moves.left}px`);
    if (moves.top != null) s.setProperty('top', `${moves.top}px`);
  }

  /** A drawing that sits where it was drawn keeps the corner opposite the pulled one in place. */
  function scaleShift(g) {
    const out = { left: null, top: null };
    if (g.svg.style.position !== 'absolute') return out;
    if (g.corner.includes('w') && /px$/.test(g.saved.left)) out.left = round2(pxNumber(g.saved.left) - (g.w - g.r.w));
    if (g.corner.includes('n') && /px$/.test(g.saved.top)) out.top = round2(pxNumber(g.saved.top) - (g.h - g.r.h));
    return out;
  }

  function restoreScale(g) {
    for (const [prop, value] of Object.entries(g.saved)) {
      if (value) g.svg.style.setProperty(prop, value); else g.svg.style.removeProperty(prop);
    }
  }

  function dragEnd() {
    const g = drag;
    drag = null;
    board.endGesture();
    if (!g || !g.moved) { board.requestDraw(); return; }
    if (g.kind === 'scale') {
      restoreScale(g);
      if (!g.svg.isConnected) return;
      const id = partId(g.svg);
      const ops = [];
      // without a viewBox the content would not follow the new size
      if (!viewBoxOf(g.svg)) {
        const w = plainNumber(g.svg.getAttribute('width')), hgt = plainNumber(g.svg.getAttribute('height'));
        ops.push({ op: 'set_attr', part: id, name: 'viewBox', value: `0 0 ${round2(w > 0 ? w : g.r.w)} ${round2(hgt > 0 ? hgt : g.r.h)}` });
      }
      ops.push({ op: 'set_style', part: id, prop: 'width', value: `${g.w}px` }, { op: 'set_style', part: id, prop: 'height', value: `${g.h}px` });
      const moves = scaleShift(g);
      if (moves.left != null) ops.push({ op: 'set_style', part: id, prop: 'left', value: `${moves.left}px` });
      if (moves.top != null) ops.push({ op: 'set_style', part: id, prop: 'top', value: `${moves.top}px` });
      board.commit(g.frame, ops, { summary: `Scaled the drawing to ${g.w} by ${Math.round(g.h)}` });
      return;
    }
    if (!g.el.isConnected) return;
    // the page goes back to the stored outline: the Op below writes the new one and remembers the old
    g.el.setAttribute('d', g.saved);
    if (!target || target.part !== partId(g.el)) return;
    target.key = g.saved;
    const t = live();
    if (!t || t.el !== g.el) return;
    commitPoints(t, g.kind === 'node' ? (t.t.sel.size > 1 ? `Moved ${t.t.sel.size} points of the drawing` : 'Moved a point of the drawing') : 'Bent the drawing by a handle');
  }

  function cancelDrag() {
    const g = drag;
    if (!g) return false;
    drag = null;
    board.endGesture();
    if (g.kind === 'scale') restoreScale(g);
    else if (g.el.isConnected) {
      g.el.setAttribute('d', g.saved);
      if (target) { target.key = g.saved; target.subs = g.before; }
    }
    board.requestDraw();
    return true;
  }

  // ─── pasting SVG code ─────────────────────────────────────────────────────

  function pasteSvg(text) {
    const clean = sanitizeSvg(text);
    if (!clean) {
      board.notify(String(text || '').length > MAX_SVG_TEXT ? 'That SVG is too large to paste as one drawing.' : 'The clipboard holds no SVG drawing. Copy the SVG code and paste again.', 'Paste');
      return;
    }
    if (!board.editor) return;
    const selected = state.mode === 'edit' ? board.editor.selection() : [];
    const after = selected[selected.length - 1];
    const frame = after ? board.frames.get(state.currentScreen) : null;
    const parent = after ? after.parentElement : null;
    if (frame && parent && partId(parent) && frame.part(partId(after)) === after) {
      // beside what is selected
      board.commit(frame, [{ op: 'insert', into: partId(parent), before: partId(nextPartSibling(after)) || undefined, html: clean.html }], { summary: 'Pasted a drawing' })
        .then((res) => {
          const el = res && res.created.length ? frame.part(res.created[res.created.length - 1]) : null;
          if (el) board.editor.select(frame, [el]);
        });
      return;
    }
    // nothing selected: the drawing follows the pointer until it is dropped at a place
    if (state.mode !== 'edit') board.setMode('edit');
    board.editor.placePart({ name: 'the drawing', html: clean.html });
  }

  window.addEventListener('paste', (e) => {
    if (state.mode !== 'draw' && state.mode !== 'edit') return;
    if (e.target && e.target.closest && e.target.closest('input, textarea, select, [contenteditable]')) return;
    const data = e.clipboardData;
    if (!data) return;
    const text = data.getData('image/svg+xml') || data.getData('text/plain') || '';
    if (!/<svg[\s>]/i.test(text)) return;
    e.preventDefault();
    pasteSvg(text);
  });

  function pasteFromButton() {
    const clip = navigator.clipboard;
    const ask = () => board.notify('Press Cmd+V (Ctrl+V) on the board to paste the SVG code.', 'Paste');
    if (!clip || !clip.readText) { ask(); return; }
    clip.readText().then(pasteSvg, ask);
  }

  // ─── a shape as a mask ────────────────────────────────────────────────────

  function clipIdOf(el) {
    const m = /^url\(\s*["']?#(cx-clip-[\w-]+)["']?\s*\)$/.exec(String(el.style.getPropertyValue('clip-path') || '').trim());
    return m ? m[1] : null;
  }

  /** Which selected part is the shape: the only drawing among them, or the last one when all are. */
  function maskOf(elements) {
    if (elements.length < 2) return null;
    const drawings = elements.filter((el) => isVector(el) && shapesIn(el).length);
    if (!drawings.length) return null;
    const mask = drawings[drawings.length - 1];
    const targets = elements.filter((el) => el !== mask && !mask.contains(el) && !el.contains(mask));
    return targets.length ? { mask, targets } : null;
  }

  function useAsMask(frame, elements) {
    const found = maskOf(elements);
    if (!found) return;
    const { mask, targets } = found;
    // the mask's outline in the frame's px
    let outline = [];
    for (const s of shapesIn(mask)) {
      const m = matrixOf(s);
      if (m) outline = outline.concat(mapSubs(parsePath(shapeToD(s)), m));
    }
    if (!outline.length) { board.notify('That shape has no outline to clip with.', 'Mask'); return; }
    const b = boundsOf(outline);
    if (!(b.w > 0) || !(b.h > 0)) { board.notify('A shape needs some area to clip with.', 'Mask'); return; }
    const ops = [];
    for (const el of targets) {
      const r = frame.rect(el);
      if (!(r.w > 0) || !(r.h > 0)) continue;
      const overlaps = b.x < r.x + r.w && b.x + b.w > r.x && b.y < r.y + r.h && b.y + b.h > r.y;
      let m;
      if (overlaps) {
        // the shape lies over the part: it clips exactly what it covers
        m = { a: 1 / r.w, b: 0, c: 0, d: 1 / r.h, e: -r.x / r.w, f: -r.y / r.h };
      } else {
        // the shape is elsewhere: it is fitted into the part, keeping its proportions
        const k = Math.min(r.w / b.w, r.h / b.h);
        m = { a: k / r.w, b: 0, c: 0, d: k / r.h, e: ((r.w - b.w * k) / 2 - b.x * k) / r.w, f: ((r.h - b.h * k) / 2 - b.y * k) / r.h };
      }
      const d = serializePath(mapSubs(outline, m), 5);
      const id = `cx-clip-${Math.random().toString(36).slice(2, 9)}`;
      const html = `<svg xmlns="${NS}" width="0" height="0" aria-hidden="true" data-vector="clip" style="position:absolute;width:0;height:0;overflow:hidden">`
        + `<defs><clipPath id="${id}" clipPathUnits="objectBoundingBox"><path d="${d}"></path></clipPath></defs></svg>`;
      // the definition travels inside the part it clips, unless that part cannot hold anything
      const holds = !isVector(el) && !/^(img|input|br|hr|video|audio|canvas|iframe|embed|object|select|textarea|picture|progress|meter)$/.test(el.localName);
      const old = clipIdOf(el);
      const oldDefs = old ? definitionOf(frame, old) : null;
      if (oldDefs) ops.push({ op: 'remove', part: partId(oldDefs) });
      if (holds) ops.push({ op: 'insert', into: partId(el), html });
      else if (el.parentElement && partId(el.parentElement)) ops.push({ op: 'insert', into: partId(el.parentElement), before: partId(el), html });
      else continue;
      ops.push({ op: 'set_style', part: partId(el), prop: 'clip-path', value: `url(#${id})` });
    }
    if (!ops.length) return;
    if (mask.parentElement && partId(mask.parentElement)) ops.push({ op: 'remove', part: partId(mask) });
    const name = board.editor.nameOf(targets[0]);
    board.commit(frame, ops, { summary: targets.length === 1 ? `Clipped ${name} to a shape` : `Clipped ${targets.length} parts to a shape` });
  }

  function definitionOf(frame, id) {
    const def = frame.doc.getElementById(id);
    const svg = def ? outermostOf(def) : null;
    return svg && partId(svg) && svg.getAttribute('data-vector') === 'clip' ? svg : null;
  }

  function outermostOf(node) {
    let svg = node.ownerSVGElement;
    while (svg && svg.ownerSVGElement) svg = svg.ownerSVGElement;
    return svg || null;
  }

  function releaseMask(frame, elements) {
    const ops = [];
    for (const el of elements) {
      const id = clipIdOf(el);
      if (!id) continue;
      const defs = definitionOf(frame, id);
      if (defs) ops.push({ op: 'remove', part: partId(defs) });
      ops.push({ op: 'set_style', part: partId(el), prop: 'clip-path', value: '' });
    }
    if (ops.length) board.commit(frame, ops, { summary: `Released the mask of ${board.editor.nameOf(elements.find(clipIdOf))}` });
  }

  // ─── the Vector section of the style box ──────────────────────────────────

  // colours are compared as the browser computes them, whatever way they were written
  const probe = document.createElement('span');
  probe.hidden = true;
  document.body.appendChild(probe);
  function cssColor(value) {
    probe.style.color = '';
    probe.style.color = String(value);
    return probe.style.color ? getComputedStyle(probe).color : '';
  }

  /** Set styles on every shape of the selected drawings, as one step. */
  function styleShapes(frame, shapes, props, words) {
    const ops = [];
    for (const el of shapes) {
      for (const [prop, value] of Object.entries(props)) {
        if (el.style.getPropertyValue(prop) === value) continue;
        ops.push({ op: 'set_style', part: partId(el), prop, value });
      }
    }
    if (!ops.length) return;
    board.commit(frame, ops, { summary: board.editor.summarize(frame, ops, words) });
  }

  function section({ frame, elements, row, seg }) {
    const drawings = elements.filter(isVector);
    const clipped = elements.filter(clipIdOf);
    const masking = maskOf(elements);
    if (!drawings.length && !clipped.length) return null;
    const box = h('div', { class: 'cx-sec' });
    box.append(h('button', { type: 'button', class: 'cx-fold', 'aria-expanded': open ? 'true' : 'false', onclick: () => { open = !open; board.editor.refresh(); } },
      h('span', { class: `pip${open ? '' : ' hollow'}` }), h('span', { class: 'ap', text: 'Vector' }),
      h('span', { class: 'ap faint', text: drawings.length ? (drawings.length === 1 ? 'A drawing' : `${drawings.length} drawings`) : 'Masked' })));
    if (!open) return box;

    let shapes = [];
    for (const el of drawings) shapes = shapes.concat(shapesIn(el));
    shapes = [...new Set(shapes)];
    const subjects = shapes.length ? shapes : drawings.filter(partId);
    if (subjects.length) {
      const cs = frame.win.getComputedStyle(subjects[0]);
      const now = paint === 'stroke' ? cs.stroke : cs.fill;
      const thing = paint === 'stroke' ? 'line colour' : 'fill';
      const colors = board.editor.stepsFor(frame).colors.slice(0, 28);
      const set = (value, label) => () => {
        const props = { [paint]: value };
        // a line colour shows only on a shape that has a line
        if (paint === 'stroke' && value !== 'none' && !(pxNumber(cs.strokeWidth) > 0)) props['stroke-width'] = '2';
        styleShapes(frame, subjects, props, { thing, label });
      };
      box.append(
        row('Paint', seg('What the colour is for', [
          { label: 'Line', on: paint === 'stroke', pick: () => { paint = 'stroke'; board.editor.refresh(); } },
          { label: 'Fill', on: paint === 'fill', pick: () => { paint = 'fill'; board.editor.refresh(); } },
        ])),
        h('div', { class: 'swatches', role: 'group', 'aria-label': thing },
          colors.map((sw) => h('button', {
            type: 'button', class: 'cx-sw', title: sw.label, 'aria-label': sw.label,
            'aria-pressed': cssColor(sw.value) === now ? 'true' : 'false', style: { background: sw.value }, onclick: set(sw.css, sw.label),
          })),
          h('button', { type: 'button', class: 'cx-sw', title: 'As the text', 'aria-label': 'The colour of the text around it', 'aria-pressed': 'false', style: { background: cs.color }, onclick: set('currentColor', 'the text colour') }),
          h('button', { type: 'button', class: 'cx-sw none', title: 'None', 'aria-label': `No ${thing}`, 'aria-pressed': now === 'none' ? 'true' : 'false', onclick: set('none', 'none') })),
      );
      const weight = pxNumber(cs.strokeWidth);
      const nearest = WEIGHTS.reduce((best, w) => (Math.abs(w[1] - weight) < Math.abs(best[1] - weight) ? w : best));
      box.append(row('Weight', seg('Line weight', WEIGHTS.map(([label, value]) => ({
        label, on: cs.stroke !== 'none' && nearest[1] === value,
        pick: () => styleShapes(frame, subjects, { 'stroke-width': String(value) }, { thing: 'line weight', label }),
      })))));
      const dashes = String(cs.strokeDasharray || 'none');
      const dashKind = dashes === 'none' ? 'Solid' : pxNumber(dashes) === 0 ? 'Dotted' : 'Dashed';
      const unit = Math.max(1, weight || 2);
      box.append(row('Dashes', seg('Dashes', [
        { label: 'Solid', on: dashKind === 'Solid', pick: () => styleShapes(frame, subjects, { 'stroke-dasharray': '' }, { thing: 'dashes', label: 'Solid' }) },
        { label: 'Dashed', on: dashKind === 'Dashed', pick: () => styleShapes(frame, subjects, { 'stroke-dasharray': `${round2(unit * 3)} ${round2(unit * 2.5)}` }, { thing: 'dashes', label: 'Dashed' }) },
        { label: 'Dotted', on: dashKind === 'Dotted', pick: () => styleShapes(frame, subjects, { 'stroke-dasharray': `0 ${round2(unit * 2.2)}`, 'stroke-linecap': 'round' }, { thing: 'dashes', label: 'Dotted' }) },
      ])));
      box.append(row('Ends', seg('Line ends', CAPS.map(([label, value]) => ({
        label, on: cs.strokeLinecap === value,
        pick: () => styleShapes(frame, subjects, { 'stroke-linecap': value }, { thing: 'line ends', label }),
      })))));
      box.append(row('Joins', seg('Line corners', JOINS.map(([label, value]) => ({
        label, on: cs.strokeLinejoin === value,
        pick: () => styleShapes(frame, subjects, { 'stroke-linejoin': value }, { thing: 'line corners', label }),
      })))));
    }

    const acts = h('div', { class: 'row' });
    if (drawings.length === 1 && elements.length === 1 && shapes.length) {
      acts.append(h('button', { type: 'button', class: 'detent tiny', onclick: () => editPoints(frame, shapes[0]) }, 'Edit points'));
    }
    if (masking) {
      acts.append(h('button', {
        type: 'button', class: 'detent tiny', title: 'The drawing clips the other selected parts',
        onclick: () => useAsMask(frame, elements),
      }, 'Use as mask'));
    }
    if (clipped.length) acts.append(h('button', { type: 'button', class: 'detent tiny', onclick: () => releaseMask(frame, elements) }, 'Release mask'));
    if (acts.childNodes.length) box.append(acts);
    return box;
  }

  /** Leave Edit for Draw with this shape's points shown. */
  function editPoints(frame, shapeEl) {
    const part = partId(shapeEl);
    board.setMode('draw');
    setTool('points');
    const el = frame.part(part);
    if (el) take({ frame, el });
  }

  // ─── the tool strip ───────────────────────────────────────────────────────

  function segSet(name, options) {
    return h('div', { class: 'seg-set', role: 'group', 'aria-label': name },
      options.map((o) => h('button', { type: 'button', 'aria-pressed': o.on ? 'true' : 'false', title: o.title || null, onclick: o.pick }, o.label)));
  }

  function setTool(name) {
    if (pen) finishPen(false);
    shape = null;
    tool = name;
    if (name === 'points' && !target && made) {
      const frame = board.frames.get(made.frameId);
      const el = frame && frame.ready ? frame.part(made.part) : null;
      if (el && el.localName === 'path') setTarget(frame, el);
    }
    if (state.mode === 'draw') board.setCursor(name === 'points' ? '' : 'crosshair');
    renderStrip();
    board.requestDraw();
  }

  function renderStrip() {
    if (strip) { strip.remove(); strip = null; }
    if (state.mode !== 'draw') return;
    const parts = [segSet('Drawing tool', TOOLS.map(([name, label]) => ({ label, on: tool === name, pick: () => setTool(name) })))];
    if (tool === 'polygon') parts.push(segSet('Sides', SIDES.map(([label, n]) => ({ label, on: sides === n, pick: () => { sides = n; renderStrip(); } }))));
    if (tool === 'star') parts.push(segSet('Tips', TIPS.map(([label, n]) => ({ label, on: tips === n, pick: () => { tips = n; renderStrip(); } }))));
    if (tool !== 'points') {
      parts.push(segSet('Where a new drawing goes', [
        { label: 'In layout', on: !floating, title: 'The drawing joins the layout at the nearest place', pick: () => { floating = false; renderStrip(); } },
        { label: 'Where drawn', on: floating, title: 'The drawing stays exactly where it was drawn', pick: () => { floating = true; renderStrip(); } },
      ]));
    }
    parts.push(
      h('button', { type: 'button', class: 'detent', onclick: pasteFromButton }, 'Paste SVG'),
      h('button', { type: 'button', class: 'detent go', onclick: leaveDraw }, 'Done'),
    );
    strip = h('div', { class: 'cx-tools', 'data-ui': '', role: 'toolbar', 'aria-label': 'Drawing tools' }, parts);
    board.layers.top.appendChild(strip);
  }

  /** Back to Edit, with the drawing that was worked on selected. */
  function leaveDraw() {
    const t = live();
    const keep = t && t.svg && partId(t.svg) ? { frame: t.frame, part: partId(t.svg) } : made ? { frame: board.frames.get(made.frameId), part: made.part } : null;
    board.setMode('edit');
    if (!keep || !keep.frame || !keep.frame.ready || !board.editor) return;
    const el = keep.frame.part(keep.part);
    const svg = el ? rootOf(el) || el : null;
    if (svg && partId(svg)) board.editor.select(keep.frame, [svg]);
  }

  // ─── drawing the marks ────────────────────────────────────────────────────

  function ink(frame, key) {
    const holder = board.mark(key, frame.clipIn, 'cx-vec-ink', 'div', (node) => {
      const svg = document.createElementNS(NS, 'svg');
      svg.setAttribute('width', '1');
      svg.setAttribute('height', '1');
      for (const name of ['line', 'arms', 'band']) {
        const path = document.createElementNS(NS, 'path');
        path.setAttribute('class', name);
        svg.appendChild(path);
      }
      node.appendChild(svg);
    });
    const [line, arms, band] = holder.firstChild.childNodes;
    return {
      set(lineD, armsD, bandD) {
        line.setAttribute('d', lineD || '');
        arms.setAttribute('d', armsD || '');
        band.setAttribute('d', bandD || '');
      },
    };
  }

  const dot = (key, frame, p, className) => place(board.mark(key, frame.clipIn, className), { x: p.x - 2.5, y: p.y - 2.5 });
  const f1 = trimmer(1);
  const say = (pieces) => { if (lastLoc) board.readout('vec-read', { x: lastLoc.ox + 16, y: lastLoc.oy + 20 }, pieces); };

  function drawPen() {
    const frame = pen.frame;
    const layer = mapNodes(pen.nodes, (p) => toLayer(frame, p));
    const lineD = layer.length > 1 ? serializePath([{ nodes: layer, closed: false }], 1) : '';
    let bandD = '', armsD = '';
    const last = layer[layer.length - 1];
    if (last && pen.hover && !pen.press) {
      const to = toLayer(frame, pen.hover);
      bandD = last.hout
        ? `M${f1(last.x)} ${f1(last.y)}C${f1(last.hout.x)} ${f1(last.hout.y)} ${f1(to.x)} ${f1(to.y)} ${f1(to.x)} ${f1(to.y)}`
        : `M${f1(last.x)} ${f1(last.y)}L${f1(to.x)} ${f1(to.y)}`;
    }
    if (last && last.hout && last.hin) {
      armsD = `M${f1(last.hin.x)} ${f1(last.hin.y)}L${f1(last.hout.x)} ${f1(last.hout.y)}`;
      dot('vec-pen-out', frame, last.hout, 'cx-vec-arm');
      dot('vec-pen-in', frame, last.hin, 'cx-vec-arm');
    }
    ink(frame, 'vec-ink').set(lineD, armsD, bandD);
    const closable = lastLoc && nearFirst(lastLoc);
    layer.forEach((n, i) => dot(`vec-pen:${i}`, frame, n, `cx-vec-node${i === layer.length - 1 ? ' on' : ''}${i === 0 && closable ? ' first' : ''}`));
    if (closable) say([{ text: 'Closes the outline', tone: 'live' }]);
    else if (pen.nodes.length >= 2) say([{ text: 'Enter to finish', tone: 'faint' }, { text: 'Press the first point to close', tone: 'faint' }]);
    else say([{ text: 'Click for a corner', tone: 'faint' }, { text: 'Drag for a curve', tone: 'faint' }]);
  }

  function mapNodes(nodes, fn) {
    return nodes.map((n) => ({ ...fn(n), hin: n.hin ? fn(n.hin) : null, hout: n.hout ? fn(n.hout) : null }));
  }

  function drawShape() {
    const frame = shape.frame;
    const span = shape.span || { a: shape.a, b: shape.b };
    const subs = shapeSubs(shape.kind, span.a, span.b).map((s) => ({ closed: s.closed, nodes: mapNodes(s.nodes, (p) => toLayer(frame, p)) }));
    ink(frame, 'vec-ink').set(serializePath(subs, 1), '', '');
    const w = Math.round(Math.abs(span.b.x - span.a.x)), hgt = Math.round(Math.abs(span.b.y - span.a.y));
    say([{ text: `${w} by ${hgt}`, tone: 'live' }, { text: 'Shift keeps it even', tone: 'faint' }]);
  }

  function drawPoints() {
    if (loose) {
      const frame = board.frames.get(loose.frameId);
      const el = frame && frame.ready ? frame.part(loose.part) : null;
      if (!el) { if (frame && frame.ready && !frame.pending && !frame.refreshing) loose = null; return; }
      board.outline('vec-loose', frame.clipIn, board.layerBox(frame, el), '', { corners: true });
      say([{ text: 'Double-click to edit its points', tone: 'live' }]);
      return;
    }
    const t = live();
    if (!t) {
      if (lastLoc && lastLoc.frame) say([{ text: 'Press a drawing to see its points', tone: 'faint' }]);
      return;
    }
    const m = matrixOf(t.el);
    if (!m) return;
    const frame = t.frame;
    const z = state.zoom;
    const L = (p) => { const c = through(m, p); return { x: c.x * z, y: c.y * z }; };
    const layer = t.subs.map((s) => ({ closed: s.closed, nodes: mapNodes(s.nodes, L) }));
    let armsD = '';
    for (const [si, ni] of chosen(t.t)) {
      const n = layer[si].nodes[ni];
      for (const which of ['hin', 'hout']) {
        if (!n[which]) continue;
        armsD += `M${f1(n.x)} ${f1(n.y)}L${f1(n[which].x)} ${f1(n[which].y)}`;
        dot(`vec-arm:${si}:${ni}:${which}`, frame, n[which], 'cx-vec-arm');
      }
    }
    ink(frame, 'vec-ink').set(serializePath(layer, 1), armsD, '');
    layer.forEach((s, si) => s.nodes.forEach((n, ni) => dot(`vec-node:${si}:${ni}`, frame, n, `cx-vec-node${t.t.sel.has(keyOf(si, ni)) ? ' on' : ''}`)));
    if (t.svg && partId(t.svg)) board.outline('vec-box', frame.clipIn, board.layerBox(frame, t.svg), 'hover', { corners: true });
    if (drag && drag.kind === 'scale') say([{ text: `${drag.w} by ${Math.round(drag.h)}`, tone: 'live' }, { text: 'keeps its shape', tone: 'faint' }]);
    else if (drag) say([{ text: drag.kind === 'node' ? 'Moves the point' : 'Bends the line', tone: 'live' }, ...(drag.kind === 'handle' ? [{ text: 'Alt breaks the point', tone: 'faint' }] : [])]);
    else if (hover && hover.kind === 'piece') say([{ text: 'Double-click to add a point', tone: 'faint' }]);
    else if (hover && hover.kind === 'node') say([{ text: 'Drag to move', tone: 'faint' }, { text: 'Double-click for sharp or smooth', tone: 'faint' }]);
    else if (hover && hover.kind === 'corner') say([{ text: 'Pull to scale the drawing', tone: 'faint' }]);
  }

  function draw() {
    if (state.mode !== 'draw') return;
    if (pen) drawPen();
    else if (shape) drawShape();
    else if (tool === 'points') drawPoints();
    else if (lastLoc && lastLoc.frame) say([{ text: tool === 'pen' ? 'Click to start a line' : 'Drag to draw', tone: 'faint' }]);
  }

  // ─── the mode ─────────────────────────────────────────────────────────────

  board.registerMode('draw', {
    enter() {
      board.setCursor(tool === 'points' ? '' : 'crosshair');
      renderStrip();
    },
    leave() {
      cancelDrag();
      if (pen) finishPen(false);
      shape = null;
      hover = null;
      target = null;
      loose = null;
      if (strip) { strip.remove(); strip = null; }
    },
    pointerdown(e, loc) {
      lastLoc = loc;
      if (tool === 'pen') { penDown(e, loc); return; }
      if (tool === 'points') { pointsDown(e, loc); return; }
      if (!loc.frame || !loc.frame.ready) return;
      const p = pagePoint(loc.frame, loc);
      shape = { frame: loc.frame, kind: tool, a: p, b: p, span: null };
      board.requestDraw();
    },
    pointermove(e, loc) {
      lastLoc = loc;
      if (drag) { dragMove(e, loc); return; }
      if (pen) { penMove(e, loc); return; }
      if (shape) {
        shape.b = pagePoint(shape.frame, loc);
        shape.span = spanOf(shape, e.shiftKey);
        board.requestDraw();
        return;
      }
      if (tool === 'points') {
        const t = live();
        hover = t ? hitTarget(t, loc) : null;
        const cursors = { nw: 'nwse-resize', se: 'nwse-resize', ne: 'nesw-resize', sw: 'nesw-resize' };
        board.setCursor(hover && hover.kind === 'corner' ? cursors[hover.corner] : hover && hover.kind !== 'piece' ? 'move' : '');
      }
      board.requestDraw();
    },
    pointerup(e, loc) {
      lastLoc = loc;
      if (drag) { dragEnd(); return; }
      if (pen) { pen.press = null; pen.hover = pagePoint(pen.frame, loc); board.requestDraw(); return; }
      if (shape) {
        const sh = shape;
        shape = null;
        sh.b = pagePoint(sh.frame, loc);
        const span = spanOf(sh, e.shiftKey);
        board.requestDraw();
        if (Math.hypot(span.b.x - span.a.x, span.b.y - span.a.y) * state.zoom < SLOP + 1) return;
        insertDrawing(sh.frame, shapeSubs(sh.kind, span.a, span.b), SHAPE_WORDS[sh.kind]);
      }
    },
    pointercancel() {
      cancelDrag();
      if (pen) pen.press = null;
      shape = null;
      board.requestDraw();
    },
    pointerleave() { hover = null; if (pen) pen.hover = null; board.requestDraw(); },
    dblclick(e, loc) {
      lastLoc = loc;
      if (tool === 'pen') {
        // the second press of a double-click added a point on top of the last one
        if (pen && pen.nodes.length > 2) { pen.nodes.pop(); finishPen(false); }
        return;
      }
      if (tool !== 'points') return;
      if (loose) {
        const frame = board.frames.get(loose.frameId);
        const el = frame && frame.ready ? frame.part(loose.part) : null;
        if (el) makeEditable(frame, el);
        return;
      }
      const t = live();
      const hit = t ? hitTarget(t, loc) : null;
      if (!hit) return;
      const real = t.t;
      if (hit.kind === 'node') {
        const now = toggleSmooth(real.subs[hit.si], hit.ni);
        real.sel.clear();
        real.sel.add(keyOf(hit.si, hit.ni));
        commitPoints(t, now === 'smooth' ? 'Made a point of the drawing smooth' : 'Made a point of the drawing sharp');
      } else if (hit.kind === 'piece') {
        const at = addPoint(real.subs[hit.si], hit.i, clamp(hit.at, 0.02, 0.98));
        real.sel.clear();
        real.sel.add(keyOf(hit.si, at));
        commitPoints(t, 'Added a point to the drawing');
      }
      board.requestDraw();
    },
    key(e) {
      const mod = e.metaKey || e.ctrlKey;
      const key = e.key;
      if (key === 'Escape') {
        if (cancelDrag()) return true;
        if (shape) { shape = null; board.requestDraw(); return true; }
        if (pen) { finishPen(false); return true; }
        if (target && target.sel.size) { target.sel.clear(); board.requestDraw(); return true; }
        if (target || loose) { target = null; loose = null; board.requestDraw(); return true; }
        leaveDraw();
        return true;
      }
      if (drag) return false;
      if (key === 'Enter') {
        if (pen) { finishPen(false); return true; }
        return false;
      }
      if (key === 'Backspace' || key === 'Delete') {
        if (pen) {
          pen.nodes.pop();
          if (!pen.nodes.length) pen = null;
          board.requestDraw();
          return true;
        }
        return tool === 'points' ? removeChosen() : false;
      }
      if (tool === 'points' && key.startsWith('Arrow') && !mod) {
        const step = e.shiftKey ? 10 : 1;
        const by = { ArrowLeft: [-step, 0], ArrowRight: [step, 0], ArrowUp: [0, -step], ArrowDown: [0, step] }[key];
        return by ? nudgeChosen(by[0] / state.zoom, by[1] / state.zoom) : false;
      }
      if (mod && key.toLowerCase() === 'a' && tool === 'points' && target) {
        target.subs.forEach((sub, si) => sub.nodes.forEach((n, ni) => target.sel.add(keyOf(si, ni))));
        board.requestDraw();
        return true;
      }
      return false;
    },
  });

  board.addDrawer(draw);
  board.on('renamed', (renames) => {
    for (const held of [target, loose, made]) if (held && renames.has(held.part)) held.part = renames.get(held.part);
  });
  board.on('before-history', () => { cancelDrag(); });
  board.on('mockup', () => {
    for (const held of [target, loose, made]) {
      if (!held || board.frames.has(held.frameId)) continue;
      if (held === target) target = null;
      if (held === loose) loose = null;
      if (held === made) made = null;
    }
    if (pen && !board.frames.has(pen.frame.id)) pen = null;
  });
  board.on('mode', () => {
    const drawBtn = document.querySelector('#cx-actions [data-act="draw"]');
    if (drawBtn) drawBtn.hidden = state.mode === 'draw';
  });
  // the pane may ask for a tool or hand over SVG code
  board.on('message:draw', (m) => {
    if (state.mode !== 'draw') board.setMode('draw');
    if (TOOLS.some(([name]) => name === m.tool)) setTool(m.tool);
  });
  board.on('message:paste_svg', (m) => { if (typeof m.svg === 'string') pasteSvg(m.svg); });

  // a board opened on its own shows Draw beside its other modes
  const modeSet = document.querySelector('#toolbar .seg-set');
  if (modeSet && !modeSet.querySelector('[data-mode="draw"]')) {
    modeSet.appendChild(h('button', { type: 'button', 'data-mode': 'draw', 'aria-pressed': 'false' }, 'Draw'));
  }
  const drawBtn = h('button', { type: 'button', class: 'detent', 'data-act': 'draw', title: 'Draw lines and shapes on a screen', onclick: () => board.setMode('draw') }, 'Draw');
  drawBtn.hidden = state.mode === 'draw';
  actionBar(board).appendChild(drawBtn);

  if (board.editor) board.editor.addSection(section);

  board.vector = { parsePath, serializePath, boundsOf, sanitizeSvg, pasteSvg, setTool, editPoints };
}
