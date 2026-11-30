/*
 * Present mode: a mockup's screens in order, one per view, scaled to fit the window.
 *
 * Served at <base_url>/present/<mockup_id>; this file at <base_url>/board/assets/present.js. The
 * first path segment is the server's secret key, so base_url is read from `location`.
 *
 *   ?options=1     also show the options of a screen (they are skipped otherwise)
 *   ?screen=<id>   start at this screen
 *   ?theme=dark|light
 *
 * Each screen is a sandboxed <iframe> of /screen/<mockup_id>/latest/<screen_id> (no script runs
 * in it), laid out at the screen's own size and scaled down or up to the window. The shown
 * screen and its two neighbours are kept loaded, so a step never waits for a page.
 *
 * Next: right arrow, down arrow, page down, space, enter, a press on the right two thirds, a swipe
 * to the left. Before: left arrow, up arrow, page up, shift+space, backspace, a press on the left
 * third, a swipe to the right. A wheel or an up-and-down drag scrolls a screen that is longer
 * than its frame. Escape leaves: `{cx: "design", type: "present_end"}` goes to the page that
 * opened or holds this one. /events keeps the screens current while they are shown.
 *
 * To the holder: `present_at {index, count, screen_id}` on every step. From the holder:
 * `present_go {to: "next" | "prev" | "first" | "last" | <index>, screen_id?}`.
 */

const MARGIN = 20;              // px kept free round a screen (none in full screen)
const SWIPE = 48;               // px a drag must travel sideways to be a swipe
const CLICK_SLOP = 6;           // px a press may wander and still be a press

const query = new URLSearchParams(location.search);
const segments = location.pathname.split('/').filter(Boolean);     // [key, "present", mockup_id]
const BASE = `${location.origin}/${segments[0] || ''}`;
const MOCKUP_ID = decodeURIComponent(segments[2] || '');
const SHOW_OPTIONS = query.get('options') === '1';
const enc = encodeURIComponent;

const theme = query.get('theme');
if (theme === 'dark' || theme === 'light') document.documentElement.dataset.theme = theme;

const $ = (id) => document.getElementById(id);
const stage = $('stage');
const deck = $('deck');
const touch = $('touch');
const emptyNote = $('empty');
const countMark = $('count');
const nameMark = $('name');
const prevBtn = $('prev');
const nextBtn = $('next');
const fullBtn = $('full');
const leaveBtn = $('leave');
const liveRegion = $('live');

const holder = window.opener && window.opener !== window ? window.opener : window.parent !== window ? window.parent : null;

let mockup = null;
let screens = [];               // the screens that are presented, in order
let index = 0;
let wanted = query.get('screen') || '';      // the screen to show once the list is known
const views = new Map();        // screen id → {screen, node, iframe}
let loading = null;
let loadAgain = false;

// ─── the design service ─────────────────────────────────────────────────────

function errorText(error) {
  if (!error) return '';
  if (typeof error === 'string') return error;
  return error.message || error.text || JSON.stringify(error);
}

/** POST /call {method, params}: the result, or an Error carrying the service's own sentence. */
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

function post(type, payload = {}) {
  if (!holder) return;
  try { holder.postMessage({ cx: 'design', type, ...payload }, '*'); } catch { /* the holder is gone */ }
}

function showEmpty(text) {
  emptyNote.textContent = text;
  emptyNote.hidden = !text;
}

// ─── the screens ────────────────────────────────────────────────────────────

const widthOf = (screen) => Math.max(1, Number(screen.width) || 1280);
const heightOf = (screen) => Math.max(1, Number(screen.height) || 800);
const urlOf = (screen) => `${BASE}/screen/${enc(MOCKUP_ID)}/latest/${enc(screen.id)}`;

function frameFor(screen) {
  return Object.assign(document.createElement('iframe'), { title: screen.name || 'Screen', tabIndex: -1, referrerPolicy: 'no-referrer' });
}

function viewOf(screen) {
  let view = views.get(screen.id);
  if (view) { view.screen = screen; return view; }
  const iframe = frameFor(screen);
  iframe.setAttribute('sandbox', 'allow-same-origin');
  const node = document.createElement('div');
  node.className = 'pv';
  node.appendChild(iframe);
  deck.appendChild(node);
  iframe.src = urlOf(screen);
  view = { screen, node, iframe };
  views.set(screen.id, view);
  return view;
}

/**
 * Show a screen's newest page without a flash: the new page loads behind the shown one and takes
 * its place, at the same scroll, when it has arrived.
 */
function renew(view) {
  if (view.renewing) { view.again = true; return; }
  view.renewing = true;
  const fresh = frameFor(view.screen);
  fresh.setAttribute('sandbox', 'allow-same-origin');
  fresh.style.visibility = 'hidden';
  const done = () => {
    let top = 0, left = 0;
    try {
      const old = view.iframe.contentDocument.scrollingElement;
      top = old.scrollTop; left = old.scrollLeft;
    } catch { /* the old page never arrived */ }
    view.iframe.remove();
    view.iframe = fresh;
    fresh.style.visibility = '';
    try {
      const now = fresh.contentDocument.scrollingElement;
      now.scrollTop = top; now.scrollLeft = left;
    } catch { /* a page without a document has no scroll to keep */ }
    view.renewing = false;
    if (view.again) { view.again = false; renew(view); }
  };
  fresh.addEventListener('load', done, { once: true });
  fresh.addEventListener('error', done, { once: true });
  view.node.appendChild(fresh);
  fresh.src = urlOf(view.screen);
}

function place(view) {
  const screen = view.screen;
  const w = widthOf(screen), hgt = heightOf(screen);
  const margin = document.fullscreenElement ? 0 : MARGIN;
  const sw = stage.clientWidth, sh = stage.clientHeight;
  const z = Math.max(0.01, Math.min((sw - margin * 2) / w, (sh - margin * 2) / hgt));
  view.scale = z;
  const s = view.node.style;
  s.width = `${w}px`;
  s.height = `${hgt}px`;
  s.setProperty('--z', String(z));
  s.transform = `translate(${Math.round((sw - w * z) / 2)}px, ${Math.round((sh - hgt * z) / 2)}px) scale(${z})`;
}

/** Bring the page in line with `screens` and `index`: the shown screen, its neighbours, the mark. */
function show() {
  const count = screens.length;
  index = count ? Math.min(Math.max(index, 0), count - 1) : 0;
  const keep = new Set();
  for (const at of [index, index + 1, index - 1]) {
    const screen = screens[at];
    if (!screen) continue;
    const view = viewOf(screen);
    keep.add(screen.id);
    view.node.classList.toggle('on', at === index);
    view.node.setAttribute('aria-hidden', at === index ? 'false' : 'true');
    place(view);
  }
  for (const [id, view] of views) {
    if (keep.has(id)) continue;
    view.node.remove();
    views.delete(id);
  }
  const screen = screens[index] || null;
  countMark.textContent = count ? `${index + 1} / ${count}` : '';
  nameMark.textContent = screen ? screen.name || 'Screen' : '';
  prevBtn.disabled = index <= 0;
  nextBtn.disabled = index >= count - 1;
  const title = mockup && mockup.title ? mockup.title : 'Mockup';
  document.title = screen ? `${screen.name || 'Screen'} · ${title}` : `${title} · Presenting`;
  if (!mockup) return;
  showEmpty(count ? '' : 'This mockup has no screens to present.');
  if (screen) {
    liveRegion.textContent = `Screen ${index + 1} of ${count}: ${screen.name || 'Screen'}`;
    post('present_at', { index, count, screen_id: screen.id });
  }
}

function go(to) {
  const count = screens.length;
  if (!count) return;
  const next = to === 'next' ? index + 1 : to === 'prev' ? index - 1 : to === 'first' ? 0 : to === 'last' ? count - 1 : Number(to);
  if (!Number.isFinite(next)) return;
  const clamped = Math.min(Math.max(Math.round(next), 0), count - 1);
  if (clamped === index) return;
  index = clamped;
  show();
}

function goToScreen(id) {
  const at = screens.findIndex((s) => s.id === id);
  if (at >= 0) go(at);
  return at >= 0;
}

/** Read the mockup again; the screen that is shown stays shown when it is still there. */
function load() {
  if (loading) { loadAgain = true; return loading; }
  loading = (async () => {
    do {
      loadAgain = false;
      try {
        const res = await call('design.mockup.get', { mockup_id: MOCKUP_ID });
        const shownId = wanted || (screens[index] ? screens[index].id : '');
        mockup = res.mockup || null;
        const all = [...(res.screens || [])].sort((a, b) => (a.order || 0) - (b.order || 0));
        const ids = new Set(all.map((s) => s.id));
        // an option is another take on a screen that is itself in the list
        const isOption = (s) => !!s.option_of && s.option_of !== s.id && ids.has(s.option_of);
        screens = SHOW_OPTIONS ? all : all.filter((s) => !isOption(s));
        const at = shownId ? screens.findIndex((s) => s.id === shownId) : -1;
        if (at >= 0) index = at;
        wanted = '';
        show();
      } catch (err) {
        if (!mockup) showEmpty(errorText(err));
        break;
      }
    } while (loadAgain);
    loading = null;
  })();
  return loading;
}

// ─── leaving, full screen ───────────────────────────────────────────────────

function leave() {
  if (document.fullscreenElement && document.exitFullscreen) document.exitFullscreen().catch(() => {});
  post('present_end', {});
  // a window this mode was opened in closes with it; a page held in a pane is closed by the pane
  if (window.opener && window.opener !== window) window.close();
}

function toggleFull() {
  if (document.fullscreenElement) { document.exitFullscreen().catch(() => {}); return; }
  const root = document.documentElement;
  if (!root.requestFullscreen) { liveRegion.textContent = 'Full screen is not available here.'; return; }
  root.requestFullscreen().catch(() => { liveRegion.textContent = 'Full screen is not allowed here.'; nameMark.textContent = 'Full screen is not allowed here'; });
}

document.addEventListener('fullscreenchange', () => {
  const on = !!document.fullscreenElement;
  fullBtn.setAttribute('aria-pressed', on ? 'true' : 'false');
  fullBtn.textContent = on ? 'Leave full screen' : 'Full screen';
  show();
  stage.focus({ preventScroll: true });
});

// ─── keys, presses, swipes, the wheel ───────────────────────────────────────

window.addEventListener('keydown', (e) => {
  if (e.metaKey || e.ctrlKey || e.altKey) return;
  const onButton = e.target && e.target.closest && e.target.closest('button');
  switch (e.key) {
    case 'ArrowRight': case 'ArrowDown': case 'PageDown':
      e.preventDefault(); go('next'); break;
    case 'ArrowLeft': case 'ArrowUp': case 'PageUp': case 'Backspace':
      e.preventDefault(); go('prev'); break;
    case ' ': case 'Enter':
      if (onButton) return;                   // a focused button keeps the keys that press it
      e.preventDefault(); go(e.shiftKey ? 'prev' : 'next'); break;
    case 'Home': e.preventDefault(); go('first'); break;
    case 'End': e.preventDefault(); go('last'); break;
    case 'f': case 'F': e.preventDefault(); toggleFull(); break;
    case 'Escape':
      // in full screen the browser itself takes Escape and only leaves full screen
      e.preventDefault(); leave(); break;
    default: break;
  }
});

function scrollShown(dx, dy) {
  const view = screens[index] ? views.get(screens[index].id) : null;
  if (!view) return;
  try {
    const se = view.iframe.contentDocument.scrollingElement;
    se.scrollLeft += dx / (view.scale || 1);
    se.scrollTop += dy / (view.scale || 1);
  } catch { /* the page has not arrived yet */ }
}

let press = null;

touch.addEventListener('pointerdown', (e) => {
  if (e.button !== 0) return;
  stage.focus({ preventScroll: true });
  press = { id: e.pointerId, x: e.clientX, y: e.clientY, lastY: e.clientY, lastX: e.clientX, axis: '' };
  try { touch.setPointerCapture(e.pointerId); } catch { /* the pointer is already gone */ }
});

touch.addEventListener('pointermove', (e) => {
  if (!press || e.pointerId !== press.id) return;
  const dx = e.clientX - press.x, dy = e.clientY - press.y;
  // the first clear direction of a drag decides what it is: sideways steps, up and down scrolls
  if (!press.axis && Math.hypot(dx, dy) > CLICK_SLOP) press.axis = Math.abs(dx) > Math.abs(dy) ? 'x' : 'y';
  if (press.axis === 'y') scrollShown(0, press.lastY - e.clientY);
  press.lastX = e.clientX;
  press.lastY = e.clientY;
});

touch.addEventListener('pointerup', (e) => {
  const p = press;
  press = null;
  if (!p || e.pointerId !== p.id) return;
  const dx = e.clientX - p.x;
  if (p.axis === 'x') {
    if (Math.abs(dx) >= SWIPE) go(dx < 0 ? 'next' : 'prev');
    return;
  }
  if (p.axis === 'y') return;
  const r = touch.getBoundingClientRect();
  go(e.clientX - r.left < r.width / 3 ? 'prev' : 'next');
});

touch.addEventListener('pointercancel', () => { press = null; });
touch.addEventListener('contextmenu', (e) => e.preventDefault());

stage.addEventListener('wheel', (e) => {
  e.preventDefault();
  if (e.ctrlKey || e.metaKey) return;        // a pinch does not zoom a presented screen
  const unit = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? stage.clientHeight : 1;
  scrollShown(e.deltaX * unit, e.deltaY * unit);
}, { passive: false });

prevBtn.addEventListener('click', () => go('prev'));
nextBtn.addEventListener('click', () => go('next'));
fullBtn.addEventListener('click', toggleFull);
leaveBtn.addEventListener('click', leave);

new ResizeObserver(() => { for (const view of views.values()) place(view); }).observe(stage);

// ─── the holder, and following changes ──────────────────────────────────────

window.addEventListener('message', (e) => {
  if (!holder || e.source !== holder) return;
  const m = e.data;
  if (!m || m.cx !== 'design' || typeof m.type !== 'string') return;
  if (m.type === 'present_go') {
    if (m.screen_id && goToScreen(String(m.screen_id))) return;
    if (m.to != null) go(m.to);
  } else if (m.type === 'theme' && (m.theme === 'dark' || m.theme === 'light')) {
    document.documentElement.dataset.theme = m.theme;
  } else if (m.type === 'refresh') {
    for (const view of views.values()) renew(view);
    load();
  }
});

function onChanged(ev) {
  if (!ev || ev.mockup_id !== MOCKUP_ID) return;
  if (ev.kind === 'deleted' && !ev.screen_id) {
    for (const view of views.values()) view.node.remove();
    views.clear();
    screens = [];
    show();
    showEmpty('This mockup was deleted.');
    return;
  }
  if (ev.kind === 'comment') return;          // comments are not shown while presenting
  if (ev.kind === 'screen' && ev.screen_id && views.has(ev.screen_id)) renew(views.get(ev.screen_id));
  // names, sizes and the list of screens come with the mockup
  load();
}

function follow() {
  let dropped = false;
  const source = new EventSource(`${BASE}/events`);
  source.onmessage = (m) => {
    let ev = null;
    try { ev = JSON.parse(m.data); } catch { return; }
    onChanged(ev);
  };
  source.onerror = () => { dropped = true; };
  // The stream reconnects by itself; changes made while it was down were not heard.
  source.onopen = () => {
    if (!dropped) return;
    dropped = false;
    for (const view of views.values()) renew(view);
    load();
  };
}

async function start() {
  if (!MOCKUP_ID) { showEmpty('No mockup was named in the address.'); return; }
  await load();
  follow();
  stage.focus({ preventScroll: true });
  post('present_ready', { mockup_id: MOCKUP_ID });
}

start();
