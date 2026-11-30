/*
 * The compare page: the approved screen and the built page, at the same size.
 *
 * Served at <base_url>/compare/<mockup_id>/<screen_id>?url=<built url>. The comparison itself is
 * the host's (design.compare.run): it measures both pages part by part and answers with a list of
 * differences, each one plain sentence. This page shows the two pages three ways (side by side,
 * overlaid, or with a divider to swipe) and draws every difference as a numbered box on the built
 * side, beside the list of sentences.
 *
 * The built page is another origin, so its parts cannot be measured from here. A difference's box
 * is taken from the same part (data-cx) in the approved screen, moved or resized by the measured
 * values when the difference is one of place or size.
 *
 * Inside the Design pane (an <iframe>) the pane holds the controls and the list: this page hides
 * its own view switch, Check again and rail, and the two talk with `window.postMessage`, every
 * message marked `cx: "design"`. From the pane: `view {view: "side"|"overlay"|"swipe"}`,
 * `check {session_id?}` (measure again), `show_difference {index}`. To the pane: `comparing`,
 * `compared {pass, matched, differences}` after each run, `compare_failed {text}`, and
 * `difference {index}` when a numbered box is pressed. Opened on its own, it keeps its controls.
 */

const query = new URLSearchParams(location.search);
const segments = location.pathname.split('/').filter(Boolean);      // [key, "compare", mockup_id, screen_id]
const BASE = `${location.origin}/${segments[0] || ''}`;
const MOCKUP_ID = decodeURIComponent(segments[2] || '');
const SCREEN_ID = decodeURIComponent(segments[3] || '');
// Only a web address is ever put in the built frame: any other scheme would run as this page.
const BUILT_URL = /^https?:\/\//i.test(query.get('url') || '') ? query.get('url') : '';
const VIEWS = ['side', 'overlay', 'swipe'];
const embedded = window.parent !== window;
if (embedded) document.body.dataset.embedded = '';

/** Page to pane. The pane's origin is the app's own and is not known here; nothing secret is sent. */
function post(type, payload = {}) {
  if (embedded) window.parent.postMessage({ cx: 'design', type, ...payload }, '*');
}

const theme = query.get('theme');
if (theme === 'dark' || theme === 'light') document.documentElement.dataset.theme = theme;

const $ = (id) => document.getElementById(id);
const clamp = (v, lo, hi) => Math.min(hi, Math.max(lo, v));
const enc = encodeURIComponent;

const ui = {
  cmp: $('cmp'), stage: $('stage'), pair: $('pair'),
  approved: $('approved'), built: $('built'),
  approvedBox: $('approved-box'), builtBox: $('built-box'), builtScale: $('built-scale'),
  approvedLabel: $('approved-label'), builtLabel: $('built-label'),
  marks: $('marks'), divider: $('divider'), fade: $('fade'), views: $('views'),
  status: $('status'), pip: $('pip'), matched: $('matched'), count: $('count'), list: $('list'),
  problem: $('problem'), problemText: $('problem-text'), again: $('again'),
};

const state = {
  view: 'side',
  width: 1280,
  height: 800,
  scale: 1,
  fade: 0.5,          // how much of the built page shows in Overlay
  split: 0.5,         // where the divider stands in Swipe, as a share of the width
  differences: [],
  active: -1,
  version: 0,
  running: false,
  session: query.get('session') || '',     // the conversation whose browser tabs the comparison opens
};

function errorText(error) {
  if (!error) return '';
  if (typeof error === 'string') return error;
  return error.message || error.text || JSON.stringify(error);
}

async function call(method, params = {}) {
  let res;
  try {
    res = await fetch(`${BASE}/call`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ method, params }),
    });
  } catch {
    throw new Error('The design service did not answer.');
  }
  let body = null;
  try { body = await res.json(); } catch { body = null; }
  if (!body || body.ok !== true) throw new Error(errorText(body && body.error) || `The design service answered ${res.status}.`);
  return body.result || {};
}

// ─── size and view ──────────────────────────────────────────────────────────

/** Both pages are laid out at the screen's own size and scaled down together to fit the stage. */
function layout() {
  const side = state.view === 'side';
  const room = Math.max(120, ui.stage.clientWidth - 32 - 2);
  const each = side ? (room - 18 - 2) / 2 : room;
  state.scale = Math.min(1, each / state.width);
  const w = Math.round(state.width * state.scale), hgt = Math.round(state.height * state.scale);
  for (const [box, frame] of [[ui.approvedBox, ui.approved], [ui.builtBox, ui.built]]) {
    box.style.width = `${w + 2}px`;
    box.style.height = `${hgt + 2}px`;
    frame.style.width = `${state.width}px`;
    frame.style.height = `${state.height}px`;
    frame.parentElement.style.transform = `scale(${state.scale})`;
  }
  ui.pair.style.width = side ? '' : `${w + 2}px`;
  applyView();
  drawMarks();
}

function applyView() {
  const view = state.view;
  ui.cmp.dataset.view = view;
  for (const b of ui.views.querySelectorAll('button')) b.setAttribute('aria-pressed', b.dataset.view === view ? 'true' : 'false');
  ui.fade.hidden = view !== 'overlay';
  ui.divider.hidden = view !== 'swipe';
  ui.builtScale.style.opacity = view === 'overlay' ? String(state.fade) : '';
  const w = ui.builtBox.offsetWidth;
  if (view === 'swipe') {
    // the built page shows to the right of the divider, the approved screen to its left
    const x = Math.round(w * state.split);
    ui.builtBox.style.clipPath = `inset(0 0 0 ${x}px)`;
    ui.divider.style.left = `${x}px`;
    ui.divider.style.height = `${ui.builtBox.offsetHeight}px`;
    ui.divider.setAttribute('aria-valuenow', String(Math.round(state.split * 100)));
    ui.divider.setAttribute('aria-valuetext', splitWords(state.split));
  } else {
    ui.builtBox.style.clipPath = '';
  }
  ui.fade.firstElementChild.style.left = `${state.fade * 100}%`;
  ui.fade.setAttribute('aria-valuenow', String(Math.round(state.fade * 100)));
  ui.fade.setAttribute('aria-valuetext', fadeWords(state.fade));
}

function fadeWords(v) {
  if (v <= 0.02) return 'the approved screen only';
  if (v >= 0.98) return 'the built page only';
  if (v < 0.4) return 'mostly the approved screen';
  if (v > 0.6) return 'mostly the built page';
  return 'half and half';
}

function splitWords(v) {
  if (v <= 0.02) return 'the built page only';
  if (v >= 0.98) return 'the approved screen only';
  return v < 0.5 ? 'more of the built page' : v > 0.5 ? 'more of the approved screen' : 'half and half';
}

function setView(view) {
  if (!VIEWS.includes(view)) return;
  state.view = view;
  layout();
}

/**
 * A control that is dragged, never typed into: `read(e)` turns a pointer position into a share
 * between 0 and 1. The pointer is captured, so the drag goes on over the two pages.
 */
function draggable(node, read, write) {
  node.addEventListener('pointerdown', (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    node.focus();
    node.setPointerCapture(e.pointerId);
    write(read(e));
  });
  node.addEventListener('pointermove', (e) => {
    if (node.hasPointerCapture(e.pointerId)) write(read(e));
  });
  node.addEventListener('keydown', (e) => {
    const step = e.shiftKey ? 0.1 : 0.02;
    if (e.key === 'ArrowLeft' || e.key === 'ArrowDown') { e.preventDefault(); write(null, -step); }
    else if (e.key === 'ArrowRight' || e.key === 'ArrowUp') { e.preventDefault(); write(null, step); }
    else if (e.key === 'Home') { e.preventDefault(); write(0); }
    else if (e.key === 'End') { e.preventDefault(); write(1); }
  });
}

draggable(ui.fade, (e) => {
  const r = ui.fade.getBoundingClientRect();
  return (e.clientX - r.left) / r.width;
}, (value, nudge) => {
  state.fade = clamp(value == null ? state.fade + nudge : value, 0, 1);
  applyView();
});

draggable(ui.divider, (e) => {
  const r = ui.builtBox.getBoundingClientRect();
  return (e.clientX - r.left) / r.width;
}, (value, nudge) => {
  state.split = clamp(value == null ? state.split + nudge : value, 0, 1);
  applyView();
});

ui.views.addEventListener('click', (e) => {
  const b = e.target.closest('button[data-view]');
  if (b) setView(b.dataset.view);
});

new ResizeObserver(() => layout()).observe(ui.stage);

// ─── differences ────────────────────────────────────────────────────────────

const PLACE_X = /^(x|left|margin-left)$/i;
const PLACE_Y = /^(y|top|margin-top)$/i;
const SIZE_W = /^(w|width)$/i;
const SIZE_H = /^(h|height)$/i;

function numberOf(v) {
  const n = parseFloat(String(v == null ? '' : v));
  return Number.isFinite(n) ? n : null;
}

/** Where a difference is on the built page, in the screen's own px; null when it has no place. */
function boxOf(diff) {
  let doc = null;
  try { doc = ui.approved.contentDocument; } catch { doc = null; }
  if (!doc || !diff.part) return null;
  const sel = `[data-cx="${window.CSS && CSS.escape ? CSS.escape(diff.part) : diff.part}"]`;
  const el = doc.querySelector(sel);
  if (!el) return null;
  const r = el.getBoundingClientRect();
  const root = doc.scrollingElement || doc.documentElement;
  const box = { x: r.left + root.scrollLeft, y: r.top + root.scrollTop, w: r.width, h: r.height };
  const expected = numberOf(diff.expected), actual = numberOf(diff.actual);
  if (expected != null && actual != null) {
    const prop = String(diff.property || '');
    if (PLACE_X.test(prop)) box.x += actual - expected;
    else if (PLACE_Y.test(prop)) box.y += actual - expected;
    else if (SIZE_W.test(prop)) box.w = actual;
    else if (SIZE_H.test(prop)) box.h = actual;
  }
  return box;
}

function drawMarks() {
  ui.marks.replaceChildren();
  const s = state.scale;
  state.differences.forEach((diff, i) => {
    const box = boxOf(diff);
    if (!box) return;
    const mark = document.createElement('button');
    mark.type = 'button';
    mark.className = `cx-hl${i === state.active ? ' on' : ''}`;
    mark.setAttribute('aria-label', `Difference ${i + 1}: ${diff.text || ''}`);
    Object.assign(mark.style, {
      left: `${Math.round(box.x * s)}px`, top: `${Math.round(box.y * s)}px`,
      width: `${Math.max(6, Math.round(box.w * s))}px`, height: `${Math.max(6, Math.round(box.h * s))}px`,
    });
    mark.addEventListener('click', () => activate(i, 'mark'));
    const pin = document.createElement('span');
    pin.className = `cx-pin${i === state.active ? ' on' : ''}`;
    pin.textContent = String(i + 1);
    // the number sits at the box's top right corner, kept inside the page
    pin.style.left = `${clamp(Math.round((box.x + box.w) * s) + 3, 1, Math.max(1, Math.round(state.width * s) - 16))}px`;
    pin.style.top = `${clamp(Math.round(box.y * s) - 7, 1, Math.max(1, Math.round(state.height * s) - 16))}px`;
    ui.marks.append(mark, pin);
  });
}

function drawList() {
  ui.list.replaceChildren();
  state.differences.forEach((diff, i) => {
    const row = document.createElement('button');
    row.type = 'button';
    row.className = i === state.active ? 'on' : '';
    const n = document.createElement('span');
    n.className = 'ap live';
    n.textContent = String(i + 1);
    const words = document.createElement('span');
    words.textContent = diff.text || `${diff.property || 'A property'} of ${diff.part || 'a part'} differs.`;
    row.append(n, words);
    if (diff.source) {
      const src = document.createElement('span');
      src.className = 'src';
      src.textContent = String(diff.source);
      row.append(src);
    }
    row.addEventListener('click', () => activate(i, 'list'));
    const li = document.createElement('li');
    li.append(row);
    ui.list.append(li);
  });
}

/** Light one difference up in both places, and bring the other one into view. */
function activate(i, from) {
  state.active = i;
  drawMarks();
  drawList();
  const reduce = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  const how = { block: 'nearest', inline: 'nearest', behavior: reduce ? 'auto' : 'smooth' };
  const mark = ui.marks.querySelector('.cx-hl.on');
  if (from === 'list' || from === 'pane') {
    if (mark) mark.scrollIntoView(how);
    // the pane's own list keeps the focus; this page's list takes it only when it is the one shown
    if (from === 'list' && ui.list.children[i]) ui.list.children[i].firstElementChild.focus();
  } else {
    const row = ui.list.children[i];
    if (row) row.scrollIntoView(how);
    if (mark) mark.focus();
    post('difference', { index: i });
  }
}

// ─── running the comparison ─────────────────────────────────────────────────

function setStatus(kind, words) {
  ui.pip.className = `pip ${kind === 'running' ? 'run' : kind === 'pass' ? 'done' : kind === 'idle' ? 'hollow' : ''}`.trim();
  ui.status.className = `ap ${kind === 'pass' ? 'origin' : kind === 'idle' ? 'faint' : 'live'}`;
  ui.status.textContent = words;
}

function showProblem(words) {
  ui.problem.hidden = !words;
  ui.problemText.textContent = words || '';
}

function show(result) {
  state.differences = Array.isArray(result.differences) ? result.differences : [];
  state.active = -1;
  const n = state.differences.length;
  const matched = Number(result.matched) || 0;
  if (result.pass && !n) setStatus('pass', 'Matches the approved screen');
  else setStatus('differs', `${n} difference${n === 1 ? '' : 's'}`);
  ui.matched.textContent = matched ? `${matched} ${n ? 'other ' : ''}part${matched === 1 ? '' : 's'} match${matched === 1 ? 'es' : ''}` : '';
  ui.count.textContent = n ? `Differences · ${n}` : 'No differences';
  drawList();
  drawMarks();
}

async function run() {
  if (state.running) return;
  if (!BUILT_URL) {
    const words = 'No built page (an http address) was named. Open this page from a screen check.';
    setStatus('idle', 'Nothing to compare');
    showProblem(words);
    post('compare_failed', { text: words });
    return;
  }
  state.running = true;
  ui.again.disabled = true;
  showProblem('');
  setStatus('running', 'Comparing');
  post('comparing');
  try {
    const params = { mockup_id: MOCKUP_ID, screen_id: SCREEN_ID, url: BUILT_URL };
    if (state.version) params.version = state.version;
    if (state.session) params.session_id = state.session;
    const result = await call('design.compare.run', params);
    show(result);
    post('compared', {
      pass: result.pass === true && state.differences.length === 0,
      matched: Number(result.matched) || 0,
      differences: state.differences,
    });
  } catch (err) {
    const words = `${errorText(err)} Start the built page, then press Check again.`;
    setStatus('idle', 'Not compared');
    showProblem(words);
    post('compare_failed', { text: words });
  } finally {
    state.running = false;
    ui.again.disabled = false;
  }
}

/** Show the build as it is now, then measure it again. */
function checkAgain() {
  if (state.running) return;
  if (BUILT_URL) ui.built.src = BUILT_URL;
  run();
}

ui.again.addEventListener('click', checkAgain);

// The pane that embeds this page: only it is heard, and only messages marked as the design's.
window.addEventListener('message', (e) => {
  if (!embedded || e.source !== window.parent) return;
  const m = e.data;
  if (!m || m.cx !== 'design' || typeof m.type !== 'string') return;
  if (m.type === 'view') setView(String(m.view));
  else if (m.type === 'check') {
    if (typeof m.session_id === 'string') state.session = m.session_id;
    checkAgain();
  } else if (m.type === 'show_difference') {
    const i = Number(m.index);
    if (Number.isInteger(i) && i >= 0 && i < state.differences.length) activate(i, 'pane');
  }
});

async function start() {
  let screenName = 'Approved';
  try {
    const res = await call('design.mockup.get', { mockup_id: MOCKUP_ID });
    const screen = (res.screens || []).find((s) => s.id === SCREEN_ID);
    if (screen) {
      state.width = Math.max(1, Number(screen.width) || state.width);
      state.height = Math.max(1, Number(screen.height) || state.height);
      screenName = screen.name || screenName;
    }
    state.version = Number(res.mockup && res.mockup.approved_version) || 0;
    document.title = `${screenName} · compare`;
  } catch (err) {
    showProblem(errorText(err));
  }
  ui.approvedLabel.textContent = state.version ? `Approved · version ${state.version}` : `${screenName} · latest`;
  let builtWords = BUILT_URL;
  try { const u = new URL(BUILT_URL); builtWords = `${u.host}${u.pathname === '/' ? '' : u.pathname}`; } catch { /* shown as given */ }
  ui.builtLabel.textContent = BUILT_URL ? `Built · ${builtWords}` : 'Built';
  ui.approved.addEventListener('load', drawMarks);
  ui.approved.src = `${BASE}/screen/${enc(MOCKUP_ID)}/${state.version || 'latest'}/${enc(SCREEN_ID)}`;
  if (BUILT_URL) ui.built.src = BUILT_URL;
  layout();
  run();
}

start();
