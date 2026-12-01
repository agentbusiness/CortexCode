/*
 * The design board: every screen of one mockup on a surface that pans and zooms.
 *
 * Served at <base_url>/board/<mockup_id>; this file at <base_url>/board/assets/board.js. The first
 * path segment is the server's secret key, so base_url is read from `location`. A member's board
 * (`?member=<node>`) and a guest's page (through the share gateway) are the same page, read only.
 *
 * How the page is put together, and why:
 *
 * - Each screen is a sandboxed <iframe> of the same origin (no scripts run in it). The board reads
 *   and edits its document directly: an edit is a change to the real page, sent as Ops.
 * - A shield above the frames takes every pointer and wheel event. Events inside a frame never
 *   reach the parent, and a screen is a page being designed, not used; so the board hit-tests into
 *   the frame itself (`elementFromPoint`) and no gesture depends on a listener inside a frame.
 * - Everything drawn over a screen (outlines, handles, guides, pins, readouts, the style box) is
 *   in an overlay above the shield. The overlay is not scaled with the surface, so a hairline is
 *   a hairline at any zoom; boxes are mapped from the part's box through the frame's place and
 *   the zoom on every draw.
 * - Modes (Look, Comment, Edit) are handlers registered on the board. comment.js and editor.js
 *   register theirs; vector.js, icons.js, effects.js and notes.js may add more through
 *   `install(board)`.
 */

const CORE_MODULES = ['comment.js', 'editor.js'];
const OPTIONAL_MODULES = ['vector.js', 'icons.js', 'effects.js', 'notes.js'];

const ZOOM_MIN = 0.05;
const ZOOM_MAX = 8;
const ZOOM_STEP = 1.25;
const FIT_MARGIN = 56;          // board px kept free around the screens when fitting
const OPTION_GAP = 40;          // world px between the options of one screen
const GROUP_GAP = 120;          // world px between unrelated screens
const ROW_GAP = 160;            // world px between rows of screens
const ROW_LIMIT = 4200;         // a row of screens wraps past this width
const LABEL_RISE = 24;          // board px from a screen's top edge up to its name
const CLIP_BLEED = 4;           // must equal .cx-clip-in's offset in board.css
const WHEEL_LATCH_MS = 180;     // one stream of wheel events keeps one target

// ─── where this page lives ──────────────────────────────────────────────────

const query = new URLSearchParams(location.search);
const segments = location.pathname.split('/').filter(Boolean);     // [key, "board", mockup_id]
/*
 * Three ways this page is opened:
 * - this computer's board (`<base_url>/board/<mockup_id>`): everything;
 * - a member's board shown here (`…/board/<mockup_id>?member=<node>`): its data comes through this
 *   computer's page server from the member (`design.boards.*`), to look at and comment on;
 * - a guest's browser through the share gateway (`https://g-<token>.<domain>/`): the page names
 *   its mockup in `window.__CX_GUEST__`, and guest.js carries its calls (`/__cx/call`).
 */
const GUEST = (typeof window.__CX_GUEST__ === 'object' && window.__CX_GUEST__) || null;
const MEMBER = GUEST ? '' : (query.get('member') || '');
const READ_ONLY = Boolean(GUEST || MEMBER);
const BASE = GUEST ? location.origin : `${location.origin}/${segments[0] || ''}`;
const MOCKUP_ID = GUEST ? String(GUEST.mockup_id || '') : decodeURIComponent(segments[2] || '');
const embedded = window.parent !== window;

const theme = query.get('theme');
if (theme === 'dark' || theme === 'light') document.documentElement.dataset.theme = theme;

// ─── small helpers (also handed to the other modules as board.util) ─────────

const clamp = (v, lo, hi) => Math.min(hi, Math.max(lo, v));
const enc = encodeURIComponent;
const cssEscape = (s) => (window.CSS && CSS.escape ? CSS.escape(String(s)) : String(s).replace(/["\\]/g, '\\$&'));
const partId = (el) => (el && el.getAttribute ? el.getAttribute('data-cx') : null) || null;

/** A version arrives as a number or as a Version record; the board only needs its number. */
function versionNumber(v) {
  if (v && typeof v === 'object') return Number(v.n) || 0;
  return Number(v) || 0;
}

/** Build an element: h('button', {class, 'aria-label', onclick}, ...children). */
function h(tag, attrs, ...kids) {
  const node = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v === false || v == null) continue;
    if (k === 'class') node.className = v;
    else if (k === 'text') node.textContent = v;
    else if (k === 'style' && typeof v === 'object') Object.assign(node.style, v);
    else if (k.startsWith('on') && typeof v === 'function') node.addEventListener(k.slice(2), v);
    else node.setAttribute(k, v === true ? '' : String(v));
  }
  for (const kid of kids.flat()) if (kid != null && kid !== false) node.append(kid);
  return node;
}

/** Set a box on an overlay node, on whole pixels so a 1px rule stays one pixel. */
function place(node, box) {
  const x = Math.round(box.x), y = Math.round(box.y);
  const s = node.style;
  s.left = `${x}px`;
  s.top = `${y}px`;
  if (box.w != null) s.width = `${Math.max(0, Math.round(box.x + box.w) - x)}px`;
  if (box.h != null) s.height = `${Math.max(0, Math.round(box.y + box.h) - y)}px`;
}

function nextPartSibling(el) {
  let n = el ? el.nextElementSibling : null;
  while (n && !partId(n)) n = n.nextElementSibling;
  return n;
}

function prevPartSibling(el) {
  let n = el ? el.previousElementSibling : null;
  while (n && !partId(n)) n = n.previousElementSibling;
  return n;
}

function documentOrder(a, b) {
  if (a === b) return 0;
  return a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1;
}

function isTyping(target) {
  if (!target || !target.closest) return false;
  return !!target.closest('input, textarea, select, [contenteditable]');
}

function errorText(error) {
  if (!error) return '';
  if (typeof error === 'string') return error;
  return error.message || error.text || JSON.stringify(error);
}

// ─── the design service ─────────────────────────────────────────────────────

/** POST /call {method, params}: the result, or an Error carrying the service's own sentence. */
async function call(method, params = {}) {
  if (GUEST && typeof GUEST.call === 'function') return GUEST.call(method, params);
  let res;
  try {
    res = await fetch(`${BASE}/call`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(MEMBER ? { method, params, member: MEMBER } : { method, params }),
    });
  } catch {
    throw new Error('The design service did not answer.');
  }
  let body = null;
  try { body = await res.json(); } catch { body = null; }
  if (!body || body.ok !== true) {
    throw new Error(errorText(body && body.error) || `The design service answered ${res.status}.`);
  }
  return body.result || {};
}

// ─── page elements ──────────────────────────────────────────────────────────

const $ = (id) => document.getElementById(id);
const viewport = $('viewport');
const surface = $('surface');
const shield = $('shield');
const clips = $('clips');
const topLayer = $('top');
const toolbar = $('toolbar');
const emptyNote = $('empty');
const noticeBox = $('notice');
const liveRegion = $('live');

// ─── state ──────────────────────────────────────────────────────────────────

const state = {
  mockup: null,
  screens: [],
  versions: [],
  comments: [],
  tokens: [],
  parts: [],
  mode: 'look',
  zoom: 1,
  panX: 0,
  panY: 0,
  currentScreen: null,
};
const frames = new Map();          // screen id → Frame
const modes = {};                  // mode name → handler
const drawers = [];                // functions that draw into the overlay
const listeners = new Map();       // event name → Set of functions
const history = { undo: [], redo: [] };

let wantedMode = ['look', 'comment', 'edit'].includes(query.get('mode')) ? query.get('mode') : 'look';
let userMoved = false;             // until the person pans or zooms, the board keeps fitting itself
let spaceHeld = false;
let panning = null;
let modeCursor = '';
let pressed = false;               // a pointer went down on the shield and its mode handler has it
let wheelLatch = null;
let drawQueued = false;
let gestures = 0;
const idleWaiters = [];

function on(name, fn) {
  if (!listeners.has(name)) listeners.set(name, new Set());
  listeners.get(name).add(fn);
  return () => listeners.get(name).delete(fn);
}

function emit(name, data) {
  for (const fn of listeners.get(name) || []) {
    try { fn(data); } catch (err) { console.error(`[board] ${name}`, err); }
  }
}

// ─── the overlay's node pool ────────────────────────────────────────────────

/*
 * Every draw names the marks it wants by key; a mark is made once, moved on later draws, and
 * removed on the first draw that does not ask for it. Drawers never clean up after themselves.
 */
const pool = { items: new Map(), used: new Set() };

function mark(key, parent, className, tag = 'div', init) {
  let node = pool.items.get(key);
  if (!node) {
    node = document.createElement(tag);
    if (init) init(node);
    pool.items.set(key, node);
  }
  if (node.parentNode !== parent) parent.appendChild(node);
  if (node.className !== className) node.className = className;
  pool.used.add(key);
  return node;
}

function sweepMarks() {
  for (const [key, node] of pool.items) {
    if (!pool.used.has(key)) { node.remove(); pool.items.delete(key); }
  }
  pool.used.clear();
}

/** An outline around a box, with the 5px corner marks and, when asked, the edge handles. */
function outline(key, parent, box, className, { corners = false, handles = false } = {}) {
  const node = mark(key, parent, `cx-hl ${className || ''}`.trim());
  const want = (corners ? 'abcd' : '') + (handles ? 'nsew' : '');
  if (node.dataset.marks !== want) {
    node.dataset.marks = want;
    node.replaceChildren(...[...want].map((c) => h('i', { class: c })));
  }
  place(node, box);
  return node;
}

/**
 * A readout in the top layer: [{text, tone}] where tone is "live", "faint", "hot" or "".
 * It is kept inside the board; `anchor` is its preferred top-left corner in board px.
 */
function readout(key, anchor, pieces) {
  const node = mark(key, topLayer, 'cx-read');
  const sig = pieces.map((p) => `${p.tone || ''}:${p.text}`).join('|');
  if (node.dataset.sig !== sig) {
    node.dataset.sig = sig;
    node.replaceChildren(...pieces.map((p) => h('span', { class: `ap ${p.tone || ''}`.trim(), text: p.text })));
  }
  const w = node.offsetWidth, hgt = node.offsetHeight;
  place(node, {
    x: clamp(anchor.x, 4, Math.max(4, viewport.clientWidth - w - 4)),
    y: clamp(anchor.y, 4, Math.max(4, viewport.clientHeight - hgt - 4)),
  });
  return node;
}

// ─── one screen on the surface ──────────────────────────────────────────────

class Frame {
  constructor(screen) {
    this.screen = screen;
    this.x = 0;
    this.y = 0;
    this.ready = false;
    this.hidden = false;         // not of the width the device bar chose (`setWidth`)
    this.pending = 0;            // edits sent or waiting to be sent
    this.lastOwn = 0;            // the newest version this board wrote
    this.seen = 0;               // the newest version the event stream named
    this.needsRefresh = false;
    this.refreshing = null;
    this.again = false;
    this.queue = Promise.resolve();
    this.cache = new Map();
    this.observers = [];
    this.iframe = h('iframe', {
      sandbox: 'allow-same-origin',
      title: screen.name || 'Screen',
      tabindex: '-1',
      referrerpolicy: 'no-referrer',
    });
    this.wrap = h('div', { class: 'cx-screen' }, this.iframe);
    this.clipIn = h('div', { class: 'cx-clip-in' });
    this.clip = h('div', { class: 'cx-clip' }, this.clipIn);
    this.iframe.addEventListener('load', () => this.attach());
    this.resize();
    surface.appendChild(this.wrap);
    clips.appendChild(this.clip);
    this.iframe.src = this.url();
  }

  get id() { return this.screen.id; }
  get width() { return Math.max(1, Number(this.screen.width) || 1280); }
  get height() { return Math.max(1, Number(this.screen.height) || 800); }

  get doc() {
    try { return this.iframe.contentDocument; } catch { return null; }
  }

  get win() {
    try { return this.iframe.contentWindow; } catch { return null; }
  }

  url() {
    if (GUEST) return `${BASE}/screen/latest/${enc(this.id)}`;
    if (MEMBER) return `${BASE}/member/${enc(MEMBER)}/screen/${enc(MOCKUP_ID)}/latest/${enc(this.id)}`;
    return `${BASE}/screen/${enc(MOCKUP_ID)}/latest/${enc(this.id)}`;
  }

  resize() {
    this.wrap.style.width = `${this.width}px`;
    this.wrap.style.height = `${this.height}px`;
  }

  /** The frame's document arrived (first load, or a full reload): watch it for layout changes. */
  attach() {
    for (const o of this.observers) o.disconnect();
    this.observers = [];
    this.cache.clear();
    const doc = this.doc;
    if (!doc || !doc.documentElement) { this.ready = false; return; }
    // Observers made here run in the board's own realm, so they work though the frame runs no script.
    const mo = new MutationObserver((list) => {
      if (list.some((m) => m.type === 'childList')) this.cache.clear();
      requestDraw();
    });
    mo.observe(doc.documentElement, { subtree: true, childList: true, attributes: true, characterData: true });
    const ro = new ResizeObserver(() => requestDraw());
    ro.observe(doc.documentElement);
    if (doc.body) ro.observe(doc.body);
    this.observers.push(mo, ro);
    this.ready = true;
    emit('frame-ready', this);
    requestDraw();
  }

  /** The element that carries data-cx="<id>", looked up once per change of the tree. */
  part(id) {
    if (!id || !this.ready) return null;
    let el = this.cache.get(id);
    if (el && el.isConnected && partId(el) === id) return el;
    const doc = this.doc;
    el = doc ? doc.querySelector(`[data-cx="${cssEscape(id)}"]`) : null;
    if (el) this.cache.set(id, el); else this.cache.delete(id);
    return el;
  }

  ids() {
    const out = new Set();
    const doc = this.doc;
    if (doc) for (const el of doc.querySelectorAll('[data-cx]')) out.add(partId(el));
    return out;
  }

  /** Forget cached lookups after the board itself changed the tree (the observer is one tick late). */
  touch() {
    this.cache.clear();
    requestDraw();
  }

  /** A part's box in the frame's own CSS px, relative to the frame's visible area. */
  rect(el) {
    const r = el.getBoundingClientRect();
    return { x: r.left, y: r.top, w: r.width, h: r.height };
  }

  /** A part's box relative to the screen's root: what a comment and the selection message carry. */
  pageBox(el) {
    const r = el.getBoundingClientRect();
    const se = this.doc.scrollingElement || this.doc.documentElement;
    return { x: r.left + se.scrollLeft, y: r.top + se.scrollTop, w: r.width, h: r.height };
  }

  captureScroll() {
    const doc = this.doc;
    const se = doc.scrollingElement || doc.documentElement;
    const inner = [];
    for (const el of doc.querySelectorAll('[data-cx]')) {
      if (el.scrollTop || el.scrollLeft) inner.push([partId(el), el.scrollLeft, el.scrollTop]);
    }
    return { x: se.scrollLeft, y: se.scrollTop, inner };
  }

  restoreScroll(scroll) {
    const doc = this.doc;
    if (!doc) return;
    const se = doc.scrollingElement || doc.documentElement;
    se.scrollLeft = scroll.x;
    se.scrollTop = scroll.y;
    for (const [id, left, topPx] of scroll.inner) {
      const el = this.part(id);
      if (el) { el.scrollLeft = left; el.scrollTop = topPx; }
    }
  }

  /**
   * Replace the page's content with the stored one without reloading the frame, so the place the
   * person scrolled to and what they selected (by part id) both hold, and nothing flashes.
   */
  morph(text) {
    const doc = this.doc;
    if (!doc || !doc.body) throw new Error('The screen has no document.');
    const next = new DOMParser().parseFromString(text, 'text/html');
    const scroll = this.captureScroll();
    copyAttributes(next.documentElement, doc.documentElement);
    copyAttributes(next.body, doc.body);
    if (doc.head && next.head && doc.head.innerHTML !== next.head.innerHTML) {
      doc.head.replaceChildren(...[...next.head.childNodes].map((n) => doc.importNode(n, true)));
    }
    if (doc.body.innerHTML !== next.body.innerHTML) {
      doc.body.replaceChildren(...[...next.body.childNodes].map((n) => doc.importNode(n, true)));
    }
    this.cache.clear();
    this.restoreScroll(scroll);
  }

  hardReload() {
    const scroll = this.ready ? this.captureScroll() : null;
    return new Promise((resolve) => {
      this.iframe.addEventListener('load', () => {
        if (scroll && this.ready) this.restoreScroll(scroll);
        resolve();
      }, { once: true });
      this.ready = false;
      this.iframe.src = this.url();
    });
  }

  /**
   * Show what is stored now. It waits for a gesture in progress to end first: a drag must never
   * have the page swapped under it. A second request during a refresh runs once more after it.
   */
  refresh() {
    if (this.refreshing) { this.again = true; return this.refreshing; }
    this.refreshing = (async () => {
      do {
        this.again = false;
        try {
          const res = await fetch(this.url(), { cache: 'no-store' });
          if (!res.ok) throw new Error(String(res.status));
          const text = await res.text();
          await whenIdle();
          if (!this.ready) throw new Error('not loaded');
          this.morph(text);
        } catch {
          await whenIdle();
          await this.hardReload();
        }
      } while (this.again);
      this.needsRefresh = false;
      this.refreshing = null;
      emit('frame-synced', this);
      requestDraw();
    })();
    return this.refreshing;
  }

  /** The event stream says this screen changed. Our own edits echo here too and are not news. */
  remoteChange(version) {
    if (version) this.seen = Math.max(this.seen, version);
    if (this.pending) { if (!version) this.needsRefresh = true; return; }
    if (version && version <= this.lastOwn) return;
    this.refresh();
  }

  /** The last queued edit was answered: catch up with anything that arrived meanwhile. */
  settle() {
    if (this.needsRefresh || this.seen > this.lastOwn) this.refresh();
  }

  remove() {
    for (const o of this.observers) o.disconnect();
    this.wrap.remove();
    this.clip.remove();
  }
}

function copyAttributes(from, to) {
  if (!from || !to) return;
  for (const a of [...to.attributes]) if (!from.hasAttribute(a.name)) to.removeAttribute(a.name);
  for (const a of [...from.attributes]) if (to.getAttribute(a.name) !== a.value) to.setAttribute(a.name, a.value);
}

// ─── layout of the screens ──────────────────────────────────────────────────

// ─── the device bar's width: each screen's version at that width ───────────

/*
 * The pane's device bar sends `{type: "width", width}` (null: Fit). A screen is one screen at
 * several widths when the names before a width agree (`Reports`, `Reports · 390`); its width is its
 * `width` property, and a width after its name only for an old mockup whose screen kept the default
 * width. With a width chosen, each such screen shows only its version of that kind (a phone under
 * 600 px, a tablet under 1100, else a desktop); one without shows itself with a note.
 */
const DEFAULT_SCREEN_WIDTH = 1280;
const WIDTH_SEPARATORS = [' · ', ' • ', ' - ', ' – ', ' — ', ' | ', ' / ', ' @ ', ' @', ': ', ', '];
const WIDTH_WORDS = { mobile: 'phone', phone: 'phone', narrow: 'phone', small: 'phone', sm: 'phone', tablet: 'tablet', medium: 'tablet', md: 'tablet',
  desktop: 'desktop', laptop: 'desktop', wide: 'desktop', large: 'desktop', lg: 'desktop', xl: 'desktop' };
const KIND_WORD = { phone: 'phone', tablet: 'tablet', desktop: 'desktop' };
let wantWidth = null;
/** Screen id → why it shows though it is not of the width chosen ("No phone version yet"). */
const widthNotes = new Map();

function classOfWidth(width) {
  return width < 600 ? 'phone' : width < 1100 ? 'tablet' : 'desktop';
}

/** A screen's name taken apart: the name before a width suffix, and what the suffix says. */
function splitScreenName(name) {
  const trimmed = String(name || '').trim();
  let before = trimmed;
  let suffix = '';
  if (trimmed.endsWith(')') && trimmed.lastIndexOf('(') > 0) {
    const open = trimmed.lastIndexOf('(');
    before = trimmed.slice(0, open).trimEnd();
    suffix = trimmed.slice(open + 1, -1).trim();
  } else {
    let at = -1, length = 0;
    for (const separator of WIDTH_SEPARATORS) {
      const found = trimmed.lastIndexOf(separator);
      if (found > at) { at = found; length = separator.length; }
    }
    if (at > 0) { before = trimmed.slice(0, at).trimEnd(); suffix = trimmed.slice(at + length).trim(); }
  }
  const lower = suffix.toLowerCase();
  const pixels = Number(lower.replace(/^@/, '').replace(/px$/, '').trim());
  if (suffix && Number.isInteger(pixels) && pixels >= 200 && pixels <= 7680) return { base: before, width: pixels, word: null };
  if (suffix && WIDTH_WORDS[lower]) return { base: before, width: null, word: WIDTH_WORDS[lower] };
  return { base: trimmed, width: null, word: null };
}

/** The kind of device a screen is drawn for: its width; its name's only when the width is the default. */
function screenKind(screen) {
  const named = splitScreenName(screen.name);
  const own = Number(screen.width) || 0;
  if (own > 0 && (own !== DEFAULT_SCREEN_WIDTH || (!named.width && !named.word))) return classOfWidth(own);
  if (named.width) return classOfWidth(named.width);
  if (named.word) return named.word;
  return classOfWidth(own || DEFAULT_SCREEN_WIDTH);
}

/** The screens hidden at the width chosen (with their options), and the notes of those shown in their place. */
function widthView(screens) {
  const hidden = new Set();
  widthNotes.clear();
  if (wantWidth == null) return hidden;
  const kind = classOfWidth(wantWidth);
  const groups = new Map();
  for (const s of screens) {
    if (s.option_of) continue;
    const base = splitScreenName(s.name).base.toLowerCase();
    if (!groups.has(base)) groups.set(base, []);
    groups.get(base).push(s);
  }
  for (const members of groups.values()) {
    const fitting = members.filter((s) => screenKind(s) === kind);
    const shown = fitting.length ? fitting : [members[0]];
    for (const s of members) if (!shown.includes(s)) hidden.add(s.id);
    if (!fitting.length && members[0]) widthNotes.set(members[0].id, `No ${KIND_WORD[kind]} version yet`);
  }
  // An option goes with the screen it is an option of.
  for (const s of screens) if (s.option_of && hidden.has(s.option_of)) hidden.add(s.id);
  return hidden;
}

/** The frames in view (all but those the width chosen hides). */
function shownFrames() {
  return [...frames.values()].filter((f) => !f.hidden);
}

function setWidth(width) {
  const next = typeof width === 'number' && Number.isFinite(width) && width > 0 ? width : null;
  if (next === wantWidth) return;
  wantWidth = next;
  layoutFrames();
  userMoved = false;
  fit();
  emit('width', wantWidth);
}

/** Options of one screen sit side by side with it; unrelated screens follow, wrapping into rows. */
function layoutFrames() {
  const all = [...state.screens].sort((a, b) => (a.order || 0) - (b.order || 0));
  const hidden = widthView(all);
  for (const s of all) {
    const f = frames.get(s.id);
    if (!f) continue;
    f.hidden = hidden.has(s.id);
    f.wrap.style.display = f.hidden ? 'none' : '';
    f.clip.style.display = f.hidden ? 'none' : '';
  }
  const screens = all.filter((s) => !hidden.has(s.id));
  const byId = new Map(screens.map((s) => [s.id, s]));
  const rootOf = (s) => {
    let cur = s;
    for (let hops = 0; hops < 8 && cur.option_of && byId.has(cur.option_of) && cur.option_of !== cur.id; hops++) {
      cur = byId.get(cur.option_of);
    }
    return cur;
  };
  const groups = new Map();
  for (const s of screens) {
    const root = rootOf(s);
    if (!groups.has(root.id)) groups.set(root.id, []);
    if (s.id === root.id) groups.get(root.id).unshift(s); else groups.get(root.id).push(s);
  }
  let x = 0, y = 0, rowHeight = 0;
  layoutGroups.length = 0;
  for (const members of groups.values()) {
    const fs = members.map((s) => frames.get(s.id)).filter(Boolean);
    if (!fs.length) continue;
    const width = fs.reduce((sum, f) => sum + f.width, 0) + OPTION_GAP * (fs.length - 1);
    if (x > 0 && x + width > ROW_LIMIT) { x = 0; y += rowHeight + ROW_GAP; rowHeight = 0; }
    const startX = x;
    for (const f of fs) {
      f.x = x;
      f.y = y;
      f.wrap.style.left = `${x}px`;
      f.wrap.style.top = `${y}px`;
      x += f.width + OPTION_GAP;
      rowHeight = Math.max(rowHeight, f.height);
    }
    x -= OPTION_GAP;
    if (fs.length > 1) layoutGroups.push({ key: fs[0].id, x: startX, y, w: x - startX, count: fs.length });
    x += GROUP_GAP;
  }
}
const layoutGroups = [];

function boundsOf(list) {
  let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
  for (const f of list) {
    x0 = Math.min(x0, f.x); y0 = Math.min(y0, f.y);
    x1 = Math.max(x1, f.x + f.width); y1 = Math.max(y1, f.y + f.height);
  }
  return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
}

function fitTo(list) {
  if (!list.length) return;
  const b = boundsOf(list);
  const vw = viewport.clientWidth, vh = viewport.clientHeight;
  if (!vw || !vh) return;
  const z = clamp(Math.min((vw - FIT_MARGIN * 2) / b.w, (vh - FIT_MARGIN * 2 - LABEL_RISE) / b.h, 1), ZOOM_MIN, ZOOM_MAX);
  state.zoom = z;
  state.panX = (vw - b.w * z) / 2 - b.x * z;
  state.panY = (vh - b.h * z + LABEL_RISE) / 2 - b.y * z;
  requestDraw();
}

function fit() { fitTo(shownFrames()); }

function zoomAt(ox, oy, z) {
  z = clamp(z, ZOOM_MIN, ZOOM_MAX);
  const k = z / state.zoom;
  // the world point under (ox, oy) stays under it
  state.panX = ox - (ox - state.panX) * k;
  state.panY = oy - (oy - state.panY) * k;
  state.zoom = z;
  userMoved = true;
  requestDraw();
}

function zoomBy(factor) {
  zoomAt(viewport.clientWidth / 2, viewport.clientHeight / 2, state.zoom * factor);
}

function setCurrent(id) {
  if (state.currentScreen === id) return;
  state.currentScreen = id;
  for (const f of frames.values()) f.wrap.classList.toggle('sel', f.id === id);
  emit('current', id);
  requestDraw();
}

function focusScreen(id) {
  const f = frames.get(id);
  if (!f || f.hidden) return;
  setCurrent(id);
  userMoved = true;
  fitTo([f]);
}

// ─── coordinates ────────────────────────────────────────────────────────────

/** A frame's top-left corner in board px (the overlay's own coordinates). */
function originOf(frame) {
  return { x: state.panX + frame.x * state.zoom, y: state.panY + frame.y * state.zoom };
}

/** Where a pointer event is: board px, and the screen under it with the point in that screen's px. */
function locate(e) {
  const r = viewport.getBoundingClientRect();
  const ox = e.clientX - r.left, oy = e.clientY - r.top;
  const loc = { ox, oy, frame: null, fx: 0, fy: 0 };
  for (const f of frames.values()) {
    if (f.hidden) continue;
    const fx = (ox - state.panX) / state.zoom - f.x;
    const fy = (oy - state.panY) / state.zoom - f.y;
    if (fx >= 0 && fy >= 0 && fx < f.width && fy < f.height) { loc.frame = f; loc.fx = fx; loc.fy = fy; break; }
  }
  return loc;
}

/** The same point seen from a given frame, also when the pointer has left it (a drag goes on). */
function pointIn(frame, loc) {
  return {
    fx: (loc.ox - state.panX) / state.zoom - frame.x,
    fy: (loc.oy - state.panY) / state.zoom - frame.y,
  };
}

/** The part under a located pointer: the nearest element that carries data-cx, walking up. */
function pick(loc) {
  const frame = loc.frame;
  if (!frame || !frame.ready) return null;
  const doc = frame.doc;
  const raw = doc ? doc.elementFromPoint(loc.fx, loc.fy) : null;
  const el = raw && raw.closest ? raw.closest('[data-cx]') : null;
  return el ? { frame, el, raw } : null;
}

/** A part's box in its frame's overlay layer (frame px times the zoom). */
function layerBox(frame, el) {
  const r = frame.rect(el);
  const z = state.zoom;
  return { x: r.x * z, y: r.y * z, w: r.w * z, h: r.h * z };
}

/** A frame-px box in the frame's overlay layer. */
function scaleBox(box) {
  const z = state.zoom;
  return { x: box.x * z, y: box.y * z, w: box.w * z, h: box.h * z };
}

/** A layer box in board px (the top layer's coordinates). */
function topBox(frame, box) {
  const o = originOf(frame);
  return { x: box.x + o.x, y: box.y + o.y, w: box.w, h: box.h };
}

// ─── drawing ────────────────────────────────────────────────────────────────

function requestDraw() {
  if (drawQueued) return;
  drawQueued = true;
  requestAnimationFrame(() => { drawQueued = false; draw(); });
}

function draw() {
  const z = state.zoom;
  surface.style.transform = `translate(${state.panX}px, ${state.panY}px) scale(${z})`;
  surface.style.setProperty('--z', String(z));
  for (const f of frames.values()) {
    const o = originOf(f);
    place(f.clip, {
      x: o.x - CLIP_BLEED, y: o.y - CLIP_BLEED,
      w: f.width * z + CLIP_BLEED * 2, h: f.height * z + CLIP_BLEED * 2,
    });
  }
  drawLabels();
  for (const fn of drawers) {
    try { fn(); } catch (err) { console.error('[board] draw', err); }
  }
  sweepMarks();
}

function drawLabels() {
  const approved = state.mockup && state.mockup.status === 'approved';
  for (const f of frames.values()) {
    if (f.hidden) continue;
    const o = originOf(f);
    const note = widthNotes.get(f.id);
    const text = `${f.screen.name || 'Screen'}${approved ? ' · approved' : ''}${note ? ` · ${note}` : ''}`;
    const node = mark(`label:${f.id}`, topLayer, `cx-label ap${f.id === state.currentScreen ? ' sel live' : ''}`, 'button', (n) => {
      n.type = 'button';
      n.dataset.ui = '';
      n.addEventListener('click', () => setCurrent(n.dataset.screen));
      n.addEventListener('dblclick', () => focusScreen(n.dataset.screen));
    });
    node.dataset.screen = f.id;
    if (node.textContent !== text) {
      node.textContent = text;
      node.setAttribute('aria-label', `Screen ${text}. Press to make it the current screen.`);
    }
    place(node, { x: o.x, y: o.y - LABEL_RISE });
  }
  for (const g of layoutGroups) {
    const node = mark(`group:${g.key}`, topLayer, 'cx-group', 'div', (n) => n.append(h('span', { class: 'ap faint' })));
    const label = `${g.count} options`;
    if (node.firstChild.textContent !== label) node.firstChild.textContent = label;
    place(node, {
      x: state.panX + g.x * state.zoom,
      y: state.panY + g.y * state.zoom - LABEL_RISE - 10,
      w: g.w * state.zoom,
    });
  }
}

// ─── gestures and idleness ──────────────────────────────────────────────────

/*
 * While a gesture runs the board draws every frame (the page under it is changing) and no screen
 * is refreshed. A refresh that arrives meanwhile waits in whenIdle() and runs when the last
 * gesture ends.
 */
function beginGesture() {
  gestures++;
  if (gestures === 1) requestAnimationFrame(gestureTick);
}

function endGesture() {
  gestures = Math.max(0, gestures - 1);
  if (!gestures) for (const resolve of idleWaiters.splice(0)) resolve();
  requestDraw();
}

function gestureTick() {
  if (!gestures) return;
  emit('tick');
  draw();
  requestAnimationFrame(gestureTick);
}

function whenIdle() {
  if (!gestures) return Promise.resolve();
  return new Promise((resolve) => idleWaiters.push(resolve));
}

// ─── modes ──────────────────────────────────────────────────────────────────

function registerMode(name, handler) {
  modes[name] = handler;
  if (wantedMode === name && state.mode !== name) setMode(name);
}

function setMode(name) {
  wantedMode = name;
  if (!modes[name] || state.mode === name) { reflectMode(); return; }
  const old = modes[state.mode];
  if (old && old.leave) old.leave();
  state.mode = name;
  setCursor('');
  if (modes[name].enter) modes[name].enter();
  reflectMode();
  emit('mode', name);
  requestDraw();
}

function reflectMode() {
  for (const b of toolbar.querySelectorAll('[data-mode]')) {
    b.setAttribute('aria-pressed', b.dataset.mode === state.mode ? 'true' : 'false');
  }
}

function setCursor(css) {
  modeCursor = css || '';
  applyCursor();
}

function applyCursor() {
  shield.style.cursor = panning ? 'grabbing' : spaceHeld ? 'grab' : modeCursor || 'default';
}

/* Look: the screens are only looked at. A plain drag moves the board. */
modes.look = {
  pointerdown(e) { startPan(e); },
};

// ─── pointer, wheel and keys ────────────────────────────────────────────────

function onOverlayControl(e) {
  return !!(e.target && e.target.closest && e.target.closest('[data-ui]'));
}

function startPan(e) {
  panning = { id: e.pointerId, x: e.clientX, y: e.clientY, panX: state.panX, panY: state.panY };
  try { shield.setPointerCapture(e.pointerId); } catch { /* the pointer is already gone */ }
  applyCursor();
}

viewport.addEventListener('pointerdown', (e) => {
  if (onOverlayControl(e)) return;
  // Keys go to the document that has focus. While text is rewritten in a screen the focus must
  // stay in that screen, so the editor asks the board to leave it there (board.holdFocus).
  if (!board.holdFocus) viewport.focus({ preventScroll: true });
  if (e.button === 1 || (e.button === 0 && spaceHeld)) { e.preventDefault(); startPan(e); return; }
  if (e.button !== 0) return;
  const loc = locate(e);
  if (loc.frame) setCurrent(loc.frame.id);
  const handler = modes[state.mode];
  if (!handler || !handler.pointerdown) return;
  pressed = true;
  try { shield.setPointerCapture(e.pointerId); } catch { /* the pointer is already gone */ }
  handler.pointerdown(e, loc);
});

viewport.addEventListener('mousedown', (e) => {
  // A press on the shield would take the focus out of the screen being typed in.
  if (board.holdFocus && !onOverlayControl(e)) e.preventDefault();
});

viewport.addEventListener('pointermove', (e) => {
  if (panning) {
    if (e.pointerId !== panning.id) return;
    state.panX = panning.panX + (e.clientX - panning.x);
    state.panY = panning.panY + (e.clientY - panning.y);
    userMoved = true;
    requestDraw();
    return;
  }
  if (onOverlayControl(e) && !pressed) return;
  const handler = modes[state.mode];
  if (handler && handler.pointermove) handler.pointermove(e, locate(e));
});

function endPointer(e, cancelled) {
  if (panning && e.pointerId === panning.id) {
    panning = null;
    pressed = false;
    applyCursor();
    return;
  }
  if (!pressed) return;
  pressed = false;
  const handler = modes[state.mode];
  if (!handler) return;
  if (cancelled) { if (handler.pointercancel) handler.pointercancel(e); return; }
  if (handler.pointerup) handler.pointerup(e, locate(e));
}

viewport.addEventListener('pointerup', (e) => endPointer(e, false));
viewport.addEventListener('pointercancel', (e) => endPointer(e, true));
viewport.addEventListener('pointerleave', (e) => {
  const handler = modes[state.mode];
  if (!pressed && handler && handler.pointerleave) handler.pointerleave(e);
});
viewport.addEventListener('dblclick', (e) => {
  if (onOverlayControl(e)) return;
  const handler = modes[state.mode];
  if (handler && handler.dblclick) handler.dblclick(e, locate(e));
});
viewport.addEventListener('contextmenu', (e) => { if (!onOverlayControl(e)) e.preventDefault(); });

/** The nearest thing inside a screen that can still scroll the way the wheel turns. */
function scrollerAt(loc, dx, dy) {
  const frame = loc.frame;
  if (!frame || !frame.ready) return null;
  const doc = frame.doc, win = frame.win;
  const root = doc.scrollingElement || doc.documentElement;
  const vertical = Math.abs(dy) >= Math.abs(dx);
  const delta = vertical ? dy : dx;
  const room = (el) => {
    const pos = vertical ? el.scrollTop : el.scrollLeft;
    const max = vertical ? el.scrollHeight - el.clientHeight : el.scrollWidth - el.clientWidth;
    return max > 1 && (delta < 0 ? pos > 0.5 : pos < max - 0.5);
  };
  let el = doc.elementFromPoint(loc.fx, loc.fy);
  while (el && el !== root && el !== doc.body && el !== doc.documentElement) {
    const overflow = win.getComputedStyle(el)[vertical ? 'overflowY' : 'overflowX'];
    if ((overflow === 'auto' || overflow === 'scroll') && room(el)) return el;
    el = el.parentElement;
  }
  return room(root) ? root : null;
}

viewport.addEventListener('wheel', (e) => {
  // the style box and the comment note scroll themselves when they are taller than the board
  if (!e.ctrlKey && !e.metaKey && e.target.closest && e.target.closest('.cx-panel, .cx-note')) return;
  e.preventDefault();
  const loc = locate(e);
  if (e.ctrlKey || e.metaKey) {
    // a pinch arrives as ctrl+wheel with small deltas; a mouse wheel with large ones
    const step = clamp(e.deltaY, -60, 60);
    zoomAt(loc.ox, loc.oy, state.zoom * Math.exp(-step * 0.0085));
    return;
  }
  const unit = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? viewport.clientHeight : 1;
  let dx = e.deltaX * unit, dy = e.deltaY * unit;
  if (e.shiftKey && !dx) { dx = dy; dy = 0; }
  // One stream of wheel events keeps its target, as in a browser: a pan that passes over a
  // scrolling list goes on panning, and a list scrolled to its end does not start a pan.
  const now = performance.now();
  if (!wheelLatch || now - wheelLatch.at > WHEEL_LATCH_MS) {
    wheelLatch = { target: scrollerAt(loc, dx, dy), at: now };
  }
  wheelLatch.at = now;
  const target = wheelLatch.target;
  if (target && target.isConnected) {
    target.scrollLeft += dx / state.zoom;
    target.scrollTop += dy / state.zoom;
  } else {
    state.panX -= dx;
    state.panY -= dy;
    userMoved = true;
  }
  requestDraw();
}, { passive: false });

for (const type of ['dragenter', 'dragover']) {
  viewport.addEventListener(type, (e) => {
    // Always taken: a file let go over a page that refuses it would replace the board with the file.
    e.preventDefault();
    const handler = modes[state.mode];
    const accepted = handler && handler.dragover && handler.dragover(e, locate(e));
    if (e.dataTransfer) e.dataTransfer.dropEffect = accepted ? 'copy' : 'none';
  });
}
viewport.addEventListener('dragleave', (e) => {
  const handler = modes[state.mode];
  if (handler && handler.dragleave && !viewport.contains(e.relatedTarget)) handler.dragleave(e);
});
viewport.addEventListener('drop', (e) => {
  e.preventDefault();
  const handler = modes[state.mode];
  if (handler && handler.drop) handler.drop(e, locate(e));
});

window.addEventListener('keydown', (e) => {
  if (isTyping(e.target)) return;
  const mod = e.metaKey || e.ctrlKey;
  const key = e.key.length === 1 ? e.key.toLowerCase() : e.key;
  if (e.code === 'Space' && !mod && !(e.target.closest && e.target.closest('button, [role="slider"]'))) {
    e.preventDefault();
    if (!spaceHeld) { spaceHeld = true; applyCursor(); }
    return;
  }
  if (mod && !e.altKey && key === 'z') { e.preventDefault(); if (e.shiftKey) redo(); else undo(); return; }
  if (mod && !e.altKey && key === 'y') { e.preventDefault(); redo(); return; }
  if (mod && (key === '=' || key === '+')) { e.preventDefault(); zoomBy(ZOOM_STEP); return; }
  if (mod && key === '-') { e.preventDefault(); zoomBy(1 / ZOOM_STEP); return; }
  if (mod && key === '0') { e.preventDefault(); userMoved = false; fit(); return; }
  // A focused control of the board keeps the keys that work it.
  const onControl = e.target.closest && e.target.closest('[data-ui], #toolbar');
  if (onControl && (key === 'Enter' || key === ' ' || key === 'Tab')) return;
  const handler = modes[state.mode];
  if (handler && handler.key && handler.key(e)) e.preventDefault();
});
window.addEventListener('keyup', (e) => {
  if (e.code === 'Space' && spaceHeld) { spaceHeld = false; applyCursor(); }
});
window.addEventListener('blur', () => { spaceHeld = false; applyCursor(); });

new ResizeObserver(() => { if (!userMoved) fit(); else requestDraw(); }).observe(viewport);

// ─── Ops on the live page ───────────────────────────────────────────────────

const isCreation = (op) => op.op === 'insert' || op.op === 'duplicate';

/** An Op as the service takes it: the board's own bookkeeping fields (leading "_") left out. */
function wireOp(op) {
  const out = {};
  for (const k of Object.keys(op)) if (k[0] !== '_' && op[k] !== undefined) out[k] = op[k];
  return out;
}

/**
 * Carry one Op out on the frame's own document, exactly as the service will on the stored page,
 * and return the Ops that take it back (an empty list when the Op changed nothing, null when it
 * cannot be taken back).
 *
 * A part that an Op creates has no id until the service stamps one, so the Op that removes it
 * again is linked to its maker (`_pair`) and gets its `part` when the stamped page comes back.
 */
function applyOp(frame, op) {
  const doc = frame.doc;
  if (!doc) return [];
  const el = op.part ? frame.part(op.part) : null;
  switch (op.op) {
    case 'move': {
      const into = frame.part(op.into);
      if (!el || !into || el === into || el.contains(into)) return [];
      const from = partId(el.parentElement);
      const inverse = { op: 'move', part: op.part, into: from, before: partId(nextPartSibling(el)) || undefined };
      const before = op.before ? frame.part(op.before) : null;
      into.insertBefore(el, before && before.parentElement === into && before !== el ? before : null);
      frame.touch();
      return from ? [inverse] : null;
    }
    case 'set_style': {
      if (!el) return [];
      const old = el.style.getPropertyValue(op.prop);
      if (op.value === '' || op.value == null) el.style.removeProperty(op.prop);
      else el.style.setProperty(op.prop, String(op.value));
      requestDraw();
      return [{ op: 'set_style', part: op.part, prop: op.prop, value: old }];
    }
    case 'set_text': {
      if (!el) return [];
      const old = el.textContent;
      el.textContent = op.text;
      requestDraw();
      return [{ op: 'set_text', part: op.part, text: old }];
    }
    case 'set_attr': {
      if (!el) return [];
      const old = el.getAttribute(op.name);
      if (op.value == null) el.removeAttribute(op.name); else el.setAttribute(op.name, String(op.value));
      requestDraw();
      return [{ op: 'set_attr', part: op.part, name: op.name, value: old }];
    }
    case 'set_var': {
      const root = doc.documentElement;
      const old = root.style.getPropertyValue(op.name);
      if (op.value === '' || op.value == null) root.style.removeProperty(op.name);
      else root.style.setProperty(op.name, String(op.value));
      requestDraw();
      return [{ op: 'set_var', name: op.name, value: old }];
    }
    case 'insert': {
      const into = frame.part(op.into);
      if (!into) return [];
      const holder = doc.createElement('template');
      holder.innerHTML = op.html;
      const before = op.before ? frame.part(op.before) : null;
      into.insertBefore(holder.content, before && before.parentElement === into ? before : null);
      frame.touch();
      return [pendingRemoval(op)];
    }
    case 'duplicate': {
      if (!el) return [];
      const copy = el.cloneNode(true);
      // the copy's parts get their own ids from the service; until then they have none
      copy.removeAttribute('data-cx');
      for (const n of copy.querySelectorAll('[data-cx]')) n.removeAttribute('data-cx');
      el.after(copy);
      frame.touch();
      return [pendingRemoval(op)];
    }
    case 'remove': {
      if (!el) return [];
      const from = partId(el.parentElement);
      // Removing what an insert made refreshes that insert (its html now carries the stamped ids);
      // removing a duplicate's copy leaves the duplicate Op as it is.
      const reuse = !!op._pair && op._pair.op === 'insert';
      const inverse = reuse ? op._pair : { op: 'insert' };
      inverse.into = from;
      inverse.before = partId(nextPartSibling(el)) || undefined;
      inverse.html = el.outerHTML;
      if (reuse || !op._pair) { inverse._pair = op; op._pair = inverse; }
      el.remove();
      frame.touch();
      return from ? [inverse] : null;
    }
    default:
      return [];
  }
}

/** The Op that removes what `maker` creates. Its part is unknown until the stamped page is back. */
function pendingRemoval(maker) {
  const inverse = maker._pair || { op: 'remove', part: null };
  inverse._was = inverse.part || inverse._was || null;
  inverse.part = null;
  inverse._pair = maker;
  maker._pair = inverse;
  return inverse;
}

// ─── saving, and the undo history ───────────────────────────────────────────

/*
 * One gesture is one commit: its Ops are carried out on the page at once, sent as one
 * design.screen.edit call (calls of one screen go out in order), and kept with their inverse as
 * one step of history. Undo and redo send the stored Ops through the same call.
 */
function commit(frame, ops, { summary } = {}) {
  ops = (ops || []).filter(Boolean);
  if (!frame || !frame.ready || !ops.length) return Promise.resolve(null);
  const idsBefore = ops.some(isCreation) ? frame.ids() : null;
  const inverse = [];
  let reversible = true;
  for (const op of ops) {
    const back = applyOp(frame, op);
    if (back) inverse.unshift(...back); else reversible = false;
  }
  const entry = { screenId: frame.id, redo: ops, undo: inverse, summary: summary || 'Changed the screen' };
  history.redo.length = 0;
  // A change that cannot be taken back cuts the history: older steps describe a page that is gone.
  if (reversible) history.undo.push(entry); else history.undo.length = 0;
  postHistory();
  emit('changed', frame);
  return send(frame, ops, entry, idsBefore, entry.summary);
}

function send(frame, ops, entry, idsBefore, summary) {
  frame.pending++;
  const run = async () => {
    let result = null;
    try {
      const res = await call('design.screen.edit', {
        mockup_id: MOCKUP_ID,
        screen_id: frame.id,
        ops: ops.map(wireOp),
        by: 'user',
        note: summary,
      });
      const version = versionNumber(res.version);
      frame.lastOwn = Math.max(frame.lastOwn, version);
      if (state.mockup && version) state.mockup.version = Math.max(Number(state.mockup.version) || 0, version);
      let created = [];
      if (idsBefore) {
        // Created parts have ids only in the stored page: show it, then learn which they are.
        await frame.refresh();
        created = resolveCreations(frame, ops, idsBefore);
        // Later edits were drawn on the page this refresh replaced; show them again when they land.
        if (frame.pending > 1) frame.needsRefresh = true;
      }
      post('edited', { screen_id: frame.id, version, summary });
      say(summary);
      result = { version, created };
    } catch (err) {
      failEdit(frame, entry, err);
    } finally {
      frame.pending--;
      if (!frame.pending) frame.settle();
      postHistory();
    }
    return result;
  };
  const done = frame.queue.then(run, run);
  frame.queue = done;
  return done;
}

/** The stored screen did not change: forget the step and show the screen as it is stored. */
function failEdit(frame, entry, err) {
  for (const stack of [history.undo, history.redo]) {
    const i = stack.indexOf(entry);
    if (i >= 0) stack.splice(i, 1);
  }
  frame.needsRefresh = true;
  notify(`${errorText(err)} The screen is shown as it was last saved.`);
}

/**
 * After a call that created parts: find each new part in the stamped page and give its id to the
 * Op that removes it. A part that came back under another id (a delete taken back) is renamed
 * through the whole history, inner parts included.
 */
function resolveCreations(frame, ops, idsBefore) {
  const fresh = new Set([...frame.ids()].filter((id) => !idsBefore.has(id)));
  const isRoot = (el) => {
    const up = el.parentElement ? el.parentElement.closest('[data-cx]') : null;
    return !up || !fresh.has(partId(up));
  };
  const roots = [...fresh].map((id) => frame.part(id)).filter((el) => el && isRoot(el)).sort(documentOrder);
  const taken = new Set();
  const created = [];
  const renames = new Map();

  const claim = (el, op) => {
    if (!el) { dropEntryWith(op); return; }
    taken.add(el);
    const id = partId(el);
    created.push(id);
    const pair = op._pair;
    if (!pair) return;
    if (pair._was && pair._was !== id) renames.set(pair._was, id);
    if (op.op === 'insert') mapInnerIds(op.html, el, renames);
    pair.part = id;
    pair._was = null;
  };

  // Inserts at one place land in the order they were sent, just before `before`.
  const places = new Map();
  for (const op of ops) {
    if (op.op !== 'insert') continue;
    const key = `${op.into}\n${op.before || ''}`;
    if (!places.has(key)) places.set(key, []);
    places.get(key).push(op);
  }
  for (const list of places.values()) {
    const into = frame.part(list[0].into);
    const before = list[0].before ? frame.part(list[0].before) : null;
    const candidates = roots.filter((el) => !taken.has(el) && el.parentElement === into
      && (!before || (el.compareDocumentPosition(before) & Node.DOCUMENT_POSITION_FOLLOWING)));
    const mine = candidates.slice(-list.length);
    list.forEach((op, i) => claim(mine[i], op));
  }
  for (const op of ops) {
    if (op.op !== 'duplicate') continue;
    const original = frame.part(op.part);
    const copy = roots.find((el) => !taken.has(el) && prevPartSibling(el) === original)
      || roots.find((el) => !taken.has(el) && original && el.parentElement === original.parentElement);
    claim(copy, op);
  }
  if (renames.size) renameParts(renames);
  return created;
}

/** Pair the ids written in an inserted fragment with the ids the service gave the same nodes. */
function mapInnerIds(html, root, renames) {
  const holder = document.createElement('template');
  holder.innerHTML = html;
  const old = [...holder.content.querySelectorAll('[data-cx]')].map(partId);
  const now = [root, ...root.querySelectorAll('[data-cx]')].map(partId);
  if (old.length !== now.length) return;
  old.forEach((id, i) => { if (id !== now[i]) renames.set(id, now[i]); });
}

function renameParts(renames) {
  for (const entry of [...history.undo, ...history.redo]) {
    for (const op of [...entry.redo, ...entry.undo]) {
      for (const field of ['part', 'into', 'before', '_was']) {
        if (op[field] && renames.has(op[field])) op[field] = renames.get(op[field]);
      }
    }
  }
  emit('renamed', renames);
}

function dropEntryWith(op) {
  for (const stack of [history.undo, history.redo]) {
    for (let i = stack.length - 1; i >= 0; i--) {
      const e = stack[i];
      if (e.redo.includes(op) || e.undo.includes(op) || (op._pair && (e.redo.includes(op._pair) || e.undo.includes(op._pair)))) {
        stack.splice(i, 1);
      }
    }
  }
}

/** A step can run when every part it removes has been given its id. */
function runnable(ops) {
  return ops.every((op) => op.op !== 'remove' || !!op.part);
}

function stepHistory(from, to, direction) {
  // First let the editor finish what is in hand (text being rewritten becomes its own step,
  // which is then the one taken back).
  emit('before-history');
  const entry = from[from.length - 1];
  const ops = entry ? (direction === 'undo' ? entry.undo : entry.redo) : null;
  if (!entry || !runnable(ops)) return Promise.resolve(null);
  from.pop();
  const frame = frames.get(entry.screenId);
  if (!frame || !frame.ready) { postHistory(); return Promise.resolve(null); }
  const idsBefore = ops.some(isCreation) ? frame.ids() : null;
  for (const op of ops) applyOp(frame, op);
  to.push(entry);
  postHistory();
  emit('changed', frame);
  const summary = `${direction === 'undo' ? 'Undid' : 'Redid'}: ${entry.summary}`;
  return send(frame, ops, entry, idsBefore, summary);
}

function undo() { return stepHistory(history.undo, history.redo, 'undo'); }
function redo() { return stepHistory(history.redo, history.undo, 'redo'); }

function historyState() {
  const u = history.undo[history.undo.length - 1];
  const r = history.redo[history.redo.length - 1];
  return { can_undo: !!u && runnable(u.undo), can_redo: !!r && runnable(r.redo) };
}

function postHistory() {
  const s = historyState();
  post('history', s);
  const undoBtn = toolbar.querySelector('[data-act="undo"]');
  const redoBtn = toolbar.querySelector('[data-act="redo"]');
  if (undoBtn) undoBtn.disabled = !s.can_undo;
  if (redoBtn) redoBtn.disabled = !s.can_redo;
}

// ─── the pane ───────────────────────────────────────────────────────────────

/** Board to pane. The pane's origin is the app's own and is not known here; nothing secret is sent. */
function post(type, payload = {}) {
  emit(`post:${type}`, payload);
  if (embedded) window.parent.postMessage({ cx: 'design', type, ...payload }, '*');
}

window.addEventListener('message', (e) => {
  if (!embedded || e.source !== window.parent) return;
  const m = e.data;
  if (!m || m.cx !== 'design' || typeof m.type !== 'string') return;
  switch (m.type) {
    case 'mode':
      if (READ_ONLY && m.mode === 'edit') { setMode('look'); break; }
      if (['look', 'comment', 'edit'].includes(m.mode) || modes[m.mode]) setMode(m.mode);
      break;
    case 'focus':
      focusScreen(m.screen_id);
      break;
    case 'zoom':
      if (m.to === 'fit') { userMoved = false; fit(); }
      else if (m.to === 'in') zoomBy(ZOOM_STEP);
      else if (m.to === 'out') zoomBy(1 / ZOOM_STEP);
      break;
    case 'insert_part':
      if (typeof m.html === 'string' && m.html.trim()) {
        if (state.mode !== 'edit') setMode('edit');
        if (board.editor) board.editor.placePart({ name: String(m.name || 'a part'), html: m.html });
      }
      break;
    case 'undo':
      undo();
      break;
    case 'redo':
      redo();
      break;
    case 'apply_style': {
      // With `prop` it is that property; without, the editor picks the property from the token's
      // kind (a colour fills, a space is space inside, a radius rounds the corners).
      if (!board.editor || state.mode !== 'edit') break;
      const value = m.value == null ? '' : String(m.value);
      if (typeof m.prop === 'string' && m.prop) board.editor.applyStyle(m.prop, value);
      else board.editor.applyToken({ kind: String(m.kind || ''), name: String(m.name || ''), value });
      break;
    }
    case 'select':
      if (typeof m.part !== 'string' || !m.part) break;
      if (state.mode !== 'edit') setMode('edit');
      if (board.editor) board.editor.selectPart(m.part, m.screen_id);
      break;
    case 'move_part':
      // The pane's outline moved a part: one move Op, through the editor's own commit.
      if (typeof m.part !== 'string' || typeof m.into !== 'string') break;
      if (state.mode !== 'edit') setMode('edit');
      if (board.editor) board.editor.movePart(m.part, m.into, typeof m.before === 'string' && m.before ? m.before : null, m.screen_id);
      break;
    case 'refresh':
      reloadAll();
      break;
    case 'width':
      setWidth(m.width);
      break;
    case 'preview_vars':
      previewVars(Array.isArray(m.vars) ? m.vars : null);
      break;
    default:
      emit(`message:${m.type}`, m);
  }
});

// ─── a style tried on every screen, not saved (the pane's Style strip) ───────

/*
 * `preview_vars {vars: [{name, value}]}` sets custom properties on every screen's root element;
 * the values they replaced are remembered per screen and put back on `preview_vars {vars: null}`.
 * Nothing is committed and nothing goes into the history. A screen that loads again while a
 * style is tried gets it again.
 */
let tried = null;                     // [{name, value}] while a style is tried
const replaced = new Map();           // frame id → Map of name → [value, priority] before the try

function tryOn(frame) {
  const root = frame.ready && frame.doc ? frame.doc.documentElement : null;
  if (!root || !tried) return;
  let before = replaced.get(frame.id);
  if (!before) { before = new Map(); replaced.set(frame.id, before); }
  for (const { name, value } of tried) {
    if (!before.has(name)) before.set(name, [root.style.getPropertyValue(name), root.style.getPropertyPriority(name)]);
    root.style.setProperty(name, value);
  }
}

function putBack(frame) {
  const before = replaced.get(frame.id);
  replaced.delete(frame.id);
  const root = frame.ready && frame.doc ? frame.doc.documentElement : null;
  if (!before || !root) return;
  for (const [name, [value, priority]] of before) {
    if (value) root.style.setProperty(name, value, priority); else root.style.removeProperty(name);
  }
}

function previewVars(vars) {
  const list = (vars || []).filter((item) => item && typeof item.name === 'string' && item.name.startsWith('--') && typeof item.value === 'string');
  // A new try starts from the screens as stored.
  for (const f of frames.values()) putBack(f);
  tried = list.length ? list : null;
  if (tried) for (const f of frames.values()) tryOn(f);
  requestDraw();
}

for (const name of ['frame-ready', 'frame-synced']) {
  on(name, (frame) => {
    if (!tried || !frame) return;
    // A reload brought the stored values back: they are what is put back later.
    replaced.delete(frame.id);
    tryOn(frame);
  });
}

// ─── the outline of the screen in view, for the pane's Layers ───────────────

/*
 * The pane draws the current screen's parts as an indented list. It is told the whole outline
 * (every part with its parent, its tag and what a person would call it) when the screen loads and
 * whenever its tree or its words change; an outline equal to the last one sent is not sent again.
 */
let outlineQueued = false;
let outlineSent = '';

function queueOutline() {
  if (!embedded || outlineQueued) return;
  outlineQueued = true;
  requestAnimationFrame(() => { outlineQueued = false; postOutline(); });
}

function outlineFrame() {
  const current = state.currentScreen ? frames.get(state.currentScreen) : null;
  if (current) return current;
  const first = [...state.screens].sort((a, b) => (a.order || 0) - (b.order || 0))[0];
  return first ? frames.get(first.id) || null : null;
}

function postOutline() {
  const frame = outlineFrame();
  // A screen still loading, or one whose edit is not yet answered (new parts have no id), waits:
  // `frame-ready` and `frame-synced` come when it is whole.
  if (frame && (!frame.ready || !frame.doc)) return;
  const nodes = [];
  if (frame) {
    for (const el of frame.doc.querySelectorAll('[data-cx]')) {
      const up = el.parentElement ? el.parentElement.closest('[data-cx]') : null;
      nodes.push({
        part: partId(el),
        parent: partId(up),
        tag: el.localName,
        name: board.editor ? board.editor.nameOf(el) : el.localName,
      });
    }
  }
  const message = { screen_id: frame ? frame.id : '', nodes };
  const sig = JSON.stringify(message);
  if (sig === outlineSent) return;
  outlineSent = sig;
  post('outline', message);
}

for (const name of ['frame-ready', 'frame-synced', 'changed', 'current', 'renamed', 'mockup', 'mode']) on(name, queueOutline);

// ─── notices ────────────────────────────────────────────────────────────────

function notify(text, label = 'Not saved') {
  $('notice-label').textContent = label;
  $('notice-text').textContent = text;
  noticeBox.hidden = false;
}

function say(text) {
  liveRegion.textContent = text;
}

$('notice-close').addEventListener('click', () => { noticeBox.hidden = true; });

function showEmpty(text) {
  emptyNote.textContent = text;
  emptyNote.hidden = !text;
}

// ─── the mockup, and following its changes ──────────────────────────────────

let syncing = null;
let syncAgain = false;
let firstLayout = true;

/** Read the mockup again and bring the frames, comments and labels in line with it. */
function syncMockup() {
  if (syncing) { syncAgain = true; return syncing; }
  syncing = (async () => {
    do {
      syncAgain = false;
      try {
        adopt(await call('design.mockup.get', { mockup_id: MOCKUP_ID }));
      } catch (err) {
        if (!state.mockup) showEmpty(errorText(err));
        break;
      }
    } while (syncAgain);
    syncing = null;
  })();
  return syncing;
}

function adopt(res) {
  const hadProject = state.mockup ? state.mockup.project_id : null;
  state.mockup = res.mockup || null;
  state.screens = res.screens || [];
  state.versions = res.versions || [];
  state.comments = res.comments || [];
  const wanted = new Set(state.screens.map((s) => s.id));
  for (const [id, f] of frames) {
    if (wanted.has(id)) continue;
    f.remove();
    frames.delete(id);
    for (const stack of [history.undo, history.redo]) {
      for (let i = stack.length - 1; i >= 0; i--) if (stack[i].screenId === id) stack.splice(i, 1);
    }
  }
  for (const screen of state.screens) {
    const f = frames.get(screen.id);
    if (f) { f.screen = screen; f.iframe.title = screen.name || 'Screen'; f.resize(); }
    else frames.set(screen.id, new Frame(screen));
  }
  if (state.currentScreen && !frames.has(state.currentScreen)) state.currentScreen = null;
  layoutFrames();
  document.title = state.mockup && state.mockup.title ? `${state.mockup.title} · Design` : 'Design board';
  $('title').textContent = state.mockup ? state.mockup.title || '' : '';
  showEmpty(frames.size ? '' : 'No screens yet. Ask Cortex for a mockup.');
  if (firstLayout && frames.size) { firstLayout = false; fit(); }
  else if (!userMoved) fit();
  if (state.mockup && state.mockup.project_id && state.mockup.project_id !== hadProject) loadStyles();
  postHistory();
  emit('mockup', state.mockup);
  emit('comments', state.comments);
  requestDraw();
}

/** The project's own tokens and parts: what the style box offers. Without them it reads the screen. */
async function loadStyles() {
  try {
    const res = await call('design.styles.read', { project_id: state.mockup.project_id });
    state.tokens = res.tokens || [];
    state.parts = res.parts || [];
  } catch {
    state.tokens = [];
    state.parts = [];
  }
  emit('tokens', state.tokens);
  requestDraw();
}

async function reloadAll() {
  await syncMockup();
  if (state.mockup && state.mockup.project_id) loadStyles();
  for (const f of frames.values()) {
    if (f.pending) f.needsRefresh = true; else f.refresh();
  }
}

function onChanged(ev) {
  if (!ev || ev.mockup_id !== MOCKUP_ID) return;
  if (ev.kind === 'deleted' && !ev.screen_id) {
    for (const f of frames.values()) f.remove();
    frames.clear();
    history.undo.length = 0;
    history.redo.length = 0;
    state.screens = [];
    state.comments = [];
    showEmpty('This mockup was deleted.');
    postHistory();
    emit('comments', state.comments);
    requestDraw();
    return;
  }
  if (ev.kind === 'screen' && ev.screen_id && frames.has(ev.screen_id)) {
    frames.get(ev.screen_id).remoteChange(versionNumber(ev.version));
  }
  // names, sizes, the list of screens, comments and the approved state all come with the mockup
  syncMockup();
}

function follow() {
  // A member's board and a guest's page hear no events from here: the pane says `refresh` when
  // the member's board changes (it follows the member), and a guest sees the board as it loaded.
  if (READ_ONLY) return;
  let dropped = false;
  const source = new EventSource(`${BASE}/events`);
  source.onmessage = (m) => {
    let ev = null;
    try { ev = JSON.parse(m.data); } catch { return; }
    onChanged(ev);
  };
  source.onerror = () => { dropped = true; };
  // The stream reconnects by itself; changes made while it was down were not heard.
  source.onopen = () => { if (dropped) { dropped = false; reloadAll(); } };
}

// ─── the toolbar of a board opened on its own ───────────────────────────────

toolbar.hidden = embedded;
toolbar.addEventListener('click', (e) => {
  const btn = e.target.closest('button');
  if (!btn) return;
  if (btn.dataset.mode) setMode(btn.dataset.mode);
  else if (btn.dataset.act === 'undo') undo();
  else if (btn.dataset.act === 'redo') redo();
  else if (btn.dataset.act === 'in') zoomBy(ZOOM_STEP);
  else if (btn.dataset.act === 'out') zoomBy(1 / ZOOM_STEP);
  else if (btn.dataset.act === 'fit') { userMoved = false; fit(); }
});

// ─── what the other modules get ─────────────────────────────────────────────

/*
 * `install(board)` of every module receives this object. Fields:
 *   base, mockupId, embedded           where the board is and whether a pane holds it
 *   state                              {mockup, screens, versions, comments, tokens, parts, mode, zoom, panX, panY, currentScreen}
 *   frames                             Map of screen id → Frame {id, screen, doc, win, ready, clipIn, part(id), rect(el), pageBox(el), ids(), touch(), refresh()}
 *   layers                             {top}: the unclipped overlay layer; a frame's clipped layer is frame.clipIn
 *   call(method, params)               POST /call
 *   post(type, payload)                a message to the pane
 *   on(name, fn) / emit(name, data)    events: mockup, comments, tokens, mode, current, frame-ready, frame-synced,
 *                                      changed (frame), renamed (Map old id → new id), before-history, tick,
 *                                      post:<type> (every board→pane message), message:<type> (pane messages the
 *                                      board itself does not take: comment_focus, comment_cancel, and a module's own)
 *   registerMode(name, handler)        handler: enter, leave, pointerdown/move/up(e, loc), pointercancel, pointerleave,
 *                                      dblclick(e, loc), key(e) → true when used, dragover(e, loc) → true to accept,
 *                                      dragleave, drop(e, loc)
 *   setMode(name), setCursor(css)
 *   addDrawer(fn), requestDraw()       fn runs on every draw and names its marks:
 *   mark(key, parent, class, tag, init), outline(key, parent, box, class, {corners, handles}), readout(key, anchor, pieces)
 *   locate(e), pointIn(frame, loc), pick(loc), layerBox(frame, el), scaleBox(box), topBox(frame, box), originOf(frame)
 *   commit(frame, ops, {summary})      carry out, save and remember Ops → Promise of {version, created} or null
 *   applyOp(frame, op), undo(), redo(), historyState()
 *   beginGesture(), endGesture(), whenIdle()
 *   notify(text, label), say(text), focusScreen(id), setCurrent(id), fit()
 *   util                               {h, place, clamp, partId, cssEscape, nextPartSibling, prevPartSibling, documentOrder, versionNumber}
 *   editor                             set by editor.js (see its header)
 *   holdFocus                          true while a screen holds the keyboard (text being rewritten)
 */
const board = {
  base: BASE,
  mockupId: MOCKUP_ID,
  embedded,
  /** Looked at and commented on only: a member's board here, or a guest's page. */
  readOnly: READ_ONLY,
  guest: GUEST,
  state,
  frames,
  layers: { top: topLayer },
  viewport,
  call,
  post,
  on,
  emit,
  registerMode,
  setMode,
  setCursor,
  addDrawer(fn) { drawers.push(fn); requestDraw(); },
  requestDraw,
  mark,
  outline,
  readout,
  locate,
  pointIn,
  pick,
  layerBox,
  scaleBox,
  topBox,
  originOf,
  commit,
  applyOp,
  undo,
  redo,
  historyState,
  beginGesture,
  endGesture,
  whenIdle,
  notify,
  say,
  focusScreen,
  setCurrent,
  fit,
  util: { h, place, clamp, partId, cssEscape, nextPartSibling, prevPartSibling, documentOrder, versionNumber },
  editor: null,
  holdFocus: false,
};

// ─── start ──────────────────────────────────────────────────────────────────

async function loadModule(file, required) {
  try {
    const mod = await import(`./${file}`);
    if (mod && typeof mod.install === 'function') mod.install(board);
  } catch (err) {
    // vector.js, icons.js, effects.js and notes.js are optional; the board works without them.
    if (required) {
      console.error(`[board] ${file}`, err);
      notify(`A part of the board did not load (${file}). Looking still works.`, 'Board');
    }
  }
}

async function start() {
  if (!MOCKUP_ID) { showEmpty('No mockup was named in the address.'); return; }
  // A board that is only looked at and commented on gets no editing tools.
  for (const file of READ_ONLY ? ['comment.js'] : CORE_MODULES) await loadModule(file, true);
  for (const file of READ_ONLY ? ['presence.js'] : [...OPTIONAL_MODULES, 'presence.js']) await loadModule(file, false);
  if (READ_ONLY && wantedMode === 'edit') wantedMode = 'look';
  if (READ_ONLY) for (const b of toolbar.querySelectorAll('[data-mode="edit"], [data-act="undo"], [data-act="redo"]')) b.hidden = true;
  setMode(wantedMode);
  await syncMockup();
  follow();
  post('ready', { mockup_id: MOCKUP_ID });
  // The pane that just heard `ready` starts with no outline: it gets the whole one.
  outlineSent = '';
  queueOutline();
}

start();
