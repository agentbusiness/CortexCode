/*
 * Icons: pick one from a grid, get it as inline SVG.
 *
 * Where the icons come from, in this order:
 *
 *   1. the project's own parts that are icons (design.styles.read, already on board.state.parts);
 *   2. the icon packages the project has installed, read by the design service:
 *        design.icons.list {project_id, query?} → {sets: [{set, count}], icons: [{set, name}]}
 *        design.icons.read {project_id, set, name}      → {svg}
 *      A service that does not know these methods answers "unknown method": the project's sets
 *      are then left out and never asked for again;
 *   3. a basic set drawn here: 24 by 24, a 2 px round line, nothing filled.
 *
 * An icon in a screen is one <svg> part that paints with currentColor, so it takes the colour of
 * the text around it, and is as large as a step of the project's type scale. Replacing the
 * selected icon keeps its size, its colour and its place.
 *
 * Ops: {op: "insert", into, before?, html: "<svg …>"}; a replacement is the old icon's
 * {op: "remove"} and the new one's insert in one step; a size is two {op: "set_style"}.
 */

import { sanitizeSvg } from './vector.js';

const NS = 'http://www.w3.org/2000/svg';
const SIZE = 'cxiconsizecx';           // stands for the size in an icon's markup until it is used
const LIST_LIMIT = 96;                 // icons shown from one project set at a time
const READERS = 4;                     // project icons read at the same time
const PACKAGE_HINT = /node_modules|lucide|feather|phosphor|material-symbols|heroicons|tabler|icons?\b/i;
const VOID_TAGS = /^(img|input|br|hr|video|audio|canvas|iframe|embed|object|select|textarea|picture|progress|meter|svg|table|ul|ol)$/;

const p = (d) => `<path d="${d}"></path>`;
const c = (cx, cy, r) => `<circle cx="${cx}" cy="${cy}" r="${r}"></circle>`;
const r = (x, y, w, hgt, rx) => `<rect x="${x}" y="${y}" width="${w}" height="${hgt}"${rx ? ` rx="${rx}"` : ''}></rect>`;
const g = (points) => `<polygon points="${points}"></polygon>`;
const TRAY = 'M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4';

/* The basic set: [name, other words a person might search by, the drawing]. */
const BASIC = [
  ['arrow-up', 'north', p('M12 19V5M5 12l7-7 7 7')],
  ['arrow-down', 'south', p('M12 5v14M19 12l-7 7-7-7')],
  ['arrow-left', 'back west', p('M19 12H5M12 19l-7-7 7-7')],
  ['arrow-right', 'forward next east', p('M5 12h14M12 5l7 7-7 7')],
  ['chevron-up', 'collapse caret', p('M18 15l-6-6-6 6')],
  ['chevron-down', 'expand caret dropdown', p('M6 9l6 6 6-6')],
  ['chevron-left', 'previous caret', p('M15 18l-6-6 6-6')],
  ['chevron-right', 'next caret', p('M9 18l6-6-6-6')],
  ['check', 'done tick yes ok', p('M20 6L9 17l-5-5')],
  ['close', 'x cancel dismiss remove', p('M18 6L6 18M6 6l12 12')],
  ['plus', 'add new create', p('M12 5v14M5 12h14')],
  ['minus', 'subtract remove less', p('M5 12h14')],
  ['search', 'find magnifier', c(11, 11, 7) + p('M21 21l-5-5')],
  ['menu', 'hamburger navigation', p('M3 6h18M3 12h18M3 18h18')],
  ['more', 'dots ellipsis options', c(5, 12, 1) + c(12, 12, 1) + c(19, 12, 1)],
  ['settings', 'gear cog preferences', c(12, 12, 3) + c(12, 12, 7)
    + p('M12 2v3M12 19v3M2 12h3M19 12h3M4.93 4.93l2.12 2.12M16.95 16.95l2.12 2.12M4.93 19.07l2.12-2.12M16.95 7.05l2.12-2.12')],
  ['user', 'person account profile', p('M20 21v-2a4 4 0 0 0-4-4H8a4 4 0 0 0-4 4v2') + c(12, 7, 4)],
  ['users', 'people team group', p('M17 21v-2a4 4 0 0 0-4-4H5a4 4 0 0 0-4 4v2') + c(9, 7, 4) + p('M23 21v-2a4 4 0 0 0-3-3.87M16 3.13a4 4 0 0 1 0 7.75')],
  ['home', 'house start', p('M3 9l9-7 9 7v11a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z') + p('M9 22V12h6v10')],
  ['file', 'document page', p('M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z') + p('M14 2v6h6')],
  ['folder', 'directory', p('M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z')],
  ['image', 'picture photo', r(3, 3, 18, 18, 2) + c(8.5, 8.5, 1.5) + p('M21 15l-5-5L5 21')],
  ['link', 'chain url', p('M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71') + p('M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71')],
  ['external', 'open new window launch', p('M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6') + p('M15 3h6v6') + p('M10 14L21 3')],
  ['download', 'save export', p(TRAY) + p('M7 10l5 5 5-5') + p('M12 15V3')],
  ['upload', 'import send', p(TRAY) + p('M17 8l-5-5-5 5') + p('M12 3v12')],
  ['edit', 'pencil write change', p('M12 20h9') + p('M16.5 3.5a2.12 2.12 0 0 1 3 3L7 19l-4 1 1-4z')],
  ['trash', 'delete bin remove', p('M3 6h18') + p('M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6') + p('M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2') + p('M10 11v6M14 11v6')],
  ['copy', 'duplicate clipboard', r(9, 9, 13, 13, 2) + p('M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1')],
  ['calendar', 'date day schedule', r(3, 4, 18, 18, 2) + p('M16 2v4M8 2v4M3 10h18')],
  ['clock', 'time hour history', c(12, 12, 10) + p('M12 6v6l4 2')],
  ['bell', 'notification alert', p('M18 8a6 6 0 0 0-12 0c0 7-3 9-3 9h18s-3-2-3-9') + p('M13.73 21a2 2 0 0 1-3.46 0')],
  ['mail', 'email envelope message', r(2, 4, 20, 16, 2) + p('M22 6l-10 7L2 6')],
  ['lock', 'secure private closed', r(3, 11, 18, 11, 2) + p('M7 11V7a5 5 0 0 1 10 0v4')],
  ['unlock', 'open public', r(3, 11, 18, 11, 2) + p('M7 11V7a5 5 0 0 1 9.9-1')],
  ['eye', 'show view visible', p('M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z') + c(12, 12, 3)],
  ['eye-off', 'hide hidden invisible', p('M17.94 17.94A10.07 10.07 0 0 1 12 20c-7 0-11-8-11-8a18.45 18.45 0 0 1 5.06-5.94M9.9 4.24A9.12 9.12 0 0 1 12 4c7 0 11 8 11 8a18.5 18.5 0 0 1-2.16 3.19m-6.72-1.07a3 3 0 1 1-4.24-4.24') + p('M1 1l22 22')],
  ['star', 'favourite favorite rate', g('12 2 15.09 8.26 22 9.27 17 14.14 18.18 21.02 12 17.77 5.82 21.02 7 14.14 2 9.27 8.91 8.26')],
  ['heart', 'like love', p('M20.84 4.61a5.5 5.5 0 0 0-7.78 0L12 5.67l-1.06-1.06a5.5 5.5 0 0 0-7.78 7.78l1.06 1.06L12 21.23l7.78-7.78 1.06-1.06a5.5 5.5 0 0 0 0-7.78z')],
  ['info', 'about details', c(12, 12, 10) + p('M12 16v-4M12 8h.01')],
  ['warning', 'alert caution triangle', p('M10.29 3.86L1.82 18a2 2 0 0 0 1.71 3h16.94a2 2 0 0 0 1.71-3L13.71 3.86a2 2 0 0 0-3.42 0z') + p('M12 9v4M12 17h.01')],
  ['error', 'fail wrong x circle', c(12, 12, 10) + p('M15 9l-6 6M9 9l6 6')],
  ['help', 'question support', c(12, 12, 10) + p('M9.09 9a3 3 0 0 1 5.83 1c0 2-3 3-3 3') + p('M12 17h.01')],
  ['filter', 'funnel narrow', g('22 3 2 3 10 12.46 10 19 14 21 14 12.46')],
  ['sort', 'order arrange', p('M7 20V4M3 8l4-4 4 4') + p('M17 4v16M13 16l4 4 4-4')],
  ['refresh', 'reload sync again', p('M23 4v6h-6') + p('M1 20v-6h6') + p('M3.51 9a9 9 0 0 1 14.85-3.36L23 10M1 14l4.64 4.36A9 9 0 0 0 20.49 15')],
  ['play', 'start run', g('5 3 19 12 5 21')],
  ['pause', 'hold wait', r(6, 4, 4, 16) + r(14, 4, 4, 16)],
  ['grid', 'tiles squares layout', r(3, 3, 7, 7) + r(14, 3, 7, 7) + r(14, 14, 7, 7) + r(3, 14, 7, 7)],
  ['list', 'rows lines bullets', p('M8 6h13M8 12h13M8 18h13M3 6h.01M3 12h.01M3 18h.01')],
  ['tag', 'label price', p('M20.59 13.41l-7.17 7.17a2 2 0 0 1-2.83 0L2 12V2h10l8.59 8.59a2 2 0 0 1 0 2.82z') + p('M7 7h.01')],
  ['cart', 'basket shop buy', c(9, 21, 1) + c(20, 21, 1) + p('M1 1h4l2.68 13.39a2 2 0 0 0 2 1.61h9.72a2 2 0 0 0 2-1.61L23 6H6')],
  ['card', 'payment credit', r(1, 4, 22, 16, 2) + p('M1 10h22')],
  ['bookmark', 'save keep', p('M19 21l-7-5-7 5V5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2z')],
  ['send', 'submit paper plane', p('M22 2L11 13') + p('M22 2l-7 20-4-9-9-4z')],
  ['share', 'nodes network', c(18, 5, 3) + c(6, 12, 3) + c(18, 19, 3) + p('M8.59 13.51l6.83 3.98M15.41 6.51l-6.82 3.98')],
  ['log-out', 'sign out exit leave', p('M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4') + p('M16 17l5-5-5-5') + p('M21 12H9')],
  ['message', 'chat comment speech', p('M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z')],
  ['pin', 'map place location', p('M21 10c0 7-9 13-9 13s-9-6-9-13a9 9 0 0 1 18 0z') + c(12, 10, 3)],
  ['chart', 'bars graph statistics', p('M18 20V10M12 20V4M6 20v-6')],
  ['sun', 'light day bright', c(12, 12, 5) + p('M12 1v2M12 21v2M4.22 4.22l1.42 1.42M18.36 18.36l1.42 1.42M1 12h2M21 12h2M4.22 19.78l1.42-1.42M18.36 5.64l1.42-1.42')],
  ['moon', 'dark night', p('M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z')],
];

const STYLE_ID = 'cx-icons-style';
const CSS = `
.cx-actions{position:absolute;right:12px;top:12px;display:flex;gap:6px;}
.cx-actions .detent{background:var(--ground);}
.cx-icons{right:12px;top:44px;width:292px;max-height:calc(100% - 56px);z-index:2;}
.cx-icons .top{display:flex;align-items:center;gap:8px;}
.cx-icons .top .ap:first-child{flex:1;}
.cx-icons .sets{display:flex;flex-wrap:wrap;gap:0;margin-top:8px;border-top:1px solid var(--rule-2);border-left:1px solid var(--rule-2);}
.cx-icons .sets button{height:22px;padding:0 8px;border:0;border-right:1px solid var(--rule-2);border-bottom:1px solid var(--rule-2);background:transparent;color:var(--ink-3);
  font-family:var(--font-apparatus);font-size:9.5px;font-weight:600;letter-spacing:.1em;text-transform:uppercase;cursor:pointer;white-space:nowrap;}
.cx-icons .sets button:hover{color:var(--ink);}
.cx-icons .sets button[aria-pressed="true"]{color:var(--rubric);box-shadow:inset 0 -1px 0 var(--rubric);}
.cx-icon-grid{display:grid;grid-template-columns:repeat(auto-fill,30px);gap:0;margin-top:9px;border-top:1px solid var(--rule);border-left:1px solid var(--rule);}
.cx-icon{width:30px;height:30px;padding:0;border:0;border-right:1px solid var(--rule);border-bottom:1px solid var(--rule);background:transparent;color:var(--ink-2);
  cursor:pointer;display:inline-flex;align-items:center;justify-content:center;}
.cx-icon:hover{color:var(--rubric);background:var(--rubric-wash);}
.cx-icon svg{display:block;}
.cx-icon.wait::after{content:"";width:5px;height:5px;box-shadow:inset 0 0 0 1px var(--ink-3);}
.cx-icons .foot{display:block;margin-top:9px;line-height:1.4;}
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

const escapeAttr = (s) => String(s).replace(/&/g, '&amp;').replace(/"/g, '&quot;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
const tidy = (name) => String(name || '').replace(/[-_]+/g, ' ').trim();
const isBlack = (v) => /^(#000|#000000|black|rgb\(\s*0\s*,?\s*0\s*,?\s*0\s*\))$/i.test(String(v || '').trim());

/** A basic icon's markup, its size still to be filled in. */
function basicMarkup(name, body) {
  return `<svg xmlns="${NS}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" `
    + `aria-hidden="true" data-icon="basic/${escapeAttr(name)}" style="width:${SIZE};height:${SIZE};flex:0 0 auto;vertical-align:middle">${body}</svg>`;
}

/**
 * An icon file from a package, as markup that is safe in a screen and paints with currentColor:
 * its own size and classes are dropped, a black paint becomes the text colour, and an icon that
 * names no paint at all is a filled one.
 */
function packageMarkup(svgText, set, name) {
  const clean = sanitizeSvg(svgText, {
    prepare(root) {
      for (const el of [root, ...root.querySelectorAll('*')]) {
        for (const attr of ['fill', 'stroke']) if (isBlack(el.getAttribute(attr))) el.setAttribute(attr, 'currentColor');
        el.removeAttribute('class');
      }
      if (!root.hasAttribute('fill') && !root.hasAttribute('stroke')) root.setAttribute('fill', 'currentColor');
      root.removeAttribute('width');
      root.removeAttribute('height');
      root.removeAttribute('id');
      root.setAttribute('aria-hidden', 'true');
      root.setAttribute('data-icon', `${set}/${name}`);
      root.setAttribute('style', `width:${SIZE};height:${SIZE};flex:0 0 auto;vertical-align:middle`);
    },
  });
  return clean ? clean.html : '';
}

const sized = (markup, size) => markup.split(SIZE).join(size);

export function install(board) {
  const { h, partId, nextPartSibling } = board.util;
  const state = board.state;
  addStyles();

  const basic = BASIC.map(([name, words, body]) => ({ name, words: `${name} ${words}`.toLowerCase(), markup: basicMarkup(name, body) }));
  let panel = null;             // the picker, while it is open
  let query = '';
  let current = 'basic';        // which set is shown
  let remote = [];              // the project's installed sets: [{set, title, count, icons: [{name, svg?}]}]
  let remoteFor = null;         // the project and query `remote` was read for
  let remoteKnown = true;       // false once the service said it does not know design.icons.*
  let remoteNote = '';
  let asked = 0;                // newest design.icons.list call; older answers are dropped
  const read = new Map();       // "set/name" → markup, '' when the file was no drawing
  let queue = [];               // project icons waiting to be read: {set, name, button}
  let reading = 0;

  // ─── where an icon would go ───────────────────────────────────────────────

  const isIcon = (el) => !!el && el.namespaceURI === NS && el.localName === 'svg' && !el.ownerSVGElement;

  function hasOwnText(el) {
    for (const n of el.childNodes) if (n.nodeType === 3 && n.nodeValue.trim()) return true;
    return false;
  }

  /**
   * What picking an icon does now: replace the selected icon, go into the selected piece of
   * text (a button, a link, a label), or follow the pointer until it is dropped at a place.
   */
  function destination() {
    const editor = board.editor;
    const els = editor && state.mode === 'edit' ? editor.selection() : [];
    const frame = els.length ? frameOf(els[0]) : null;
    if (frame && els.length === 1) {
      const el = els[0];
      if (isIcon(el) && el.parentElement && partId(el.parentElement)) return { kind: 'replace', frame, el, words: 'Replaces the selected icon' };
      const wordy = el.namespaceURI !== NS && !VOID_TAGS.test(el.localName) && hasOwnText(el) && ![...el.children].some((k) => partId(k) && !isIcon(k));
      if (wordy) return { kind: 'into', frame, el, words: `Goes into ${editor.nameOf(el)}` };
    }
    return { kind: 'place', words: 'Follows the pointer until you drop it on a screen' };
  }

  function frameOf(el) {
    for (const frame of board.frames.values()) if (frame.ready && frame.doc === el.ownerDocument) return frame;
    return null;
  }

  /** The step of the project's type scale an icon beside this text takes: the first one a little larger than the text. */
  function sizeBeside(frame, el) {
    const fontPx = parseFloat(frame.win.getComputedStyle(el).fontSize) || 16;
    const ladder = board.editor.stepsFor(frame).type;
    const step = ladder.find((s) => s.px >= fontPx * 1.1) || ladder[ladder.length - 1];
    return step ? step.css : '1.25em';
  }

  /** Put the picked icon where `destination()` says. */
  function use(name, markup) {
    if (!markup || !board.editor) return;
    if (state.mode !== 'edit') board.setMode('edit');
    const dest = destination();
    const label = `the ${tidy(name)} icon`;
    if (dest.kind === 'replace') {
      const old = dest.el;
      const holder = document.createElement('template');
      holder.innerHTML = sized(markup, '1em');
      const fresh = holder.content.firstElementChild;
      // the new icon takes the old one's size, colour and class as they were written
      for (const attr of ['style', 'class', 'width', 'height']) {
        if (old.hasAttribute(attr)) fresh.setAttribute(attr, old.getAttribute(attr)); else fresh.removeAttribute(attr);
      }
      const ops = [
        { op: 'remove', part: partId(old) },
        { op: 'insert', into: partId(old.parentElement), before: partId(nextPartSibling(old)) || undefined, html: fresh.outerHTML },
      ];
      board.commit(dest.frame, ops, { summary: `Replaced an icon with ${label}` }).then((res) => {
        const el = res && res.created.length ? dest.frame.part(res.created[res.created.length - 1]) : null;
        if (el) board.editor.select(dest.frame, [el]);
        refreshPanel();
      });
      return;
    }
    if (dest.kind === 'into') {
      const el = dest.el;
      const first = [...el.children].find((k) => partId(k));
      const op = { op: 'insert', into: partId(el), before: partId(first) || undefined, html: sized(markup, sizeBeside(dest.frame, el)) };
      board.commit(dest.frame, [op], { summary: `Added ${label} to ${board.editor.nameOf(el)}` });
      return;
    }
    // sized by the text of wherever it lands
    close();
    board.editor.placePart({ name: label, html: sized(markup, '1.25em') });
  }

  // ─── the project's sets ───────────────────────────────────────────────────

  /** The project's own parts that are icons, as one set. */
  function partIcons() {
    const out = [];
    for (const part of state.parts || []) {
      if (!part || typeof part.html !== 'string' || !/<svg[\s>]/i.test(part.html)) continue;
      if (!PACKAGE_HINT.test(`${part.source || ''} ${part.name || ''}`)) continue;
      // only a part that is an icon and nothing else
      if (!/^\s*<svg[\s>][\s\S]*<\/svg>\s*$/i.test(part.html)) continue;
      out.push({ name: String(part.name || 'icon'), svg: part.html });
    }
    return out;
  }

  function loadRemote() {
    const project = state.mockup ? state.mockup.project_id : null;
    if (!project || !remoteKnown) return;
    const key = `${project}\n${query}`;
    if (remoteFor === key) return;
    remoteFor = key;
    const mine = ++asked;
    remoteNote = 'Reading the project’s icon sets';
    const params = { project_id: project };
    if (query) params.query = query;
    board.call('design.icons.list', params).then((res) => {
      if (mine !== asked) return;
      // The answer is {sets: [{set, count}], icons: [{set, name}]}: the icons are grouped here by
      // their set, at most LIST_LIMIT of each; the svg of each is read when it is drawn.
      const bySet = new Map();
      for (const i of (Array.isArray(res.icons) ? res.icons : [])) {
        if (!i || !i.set || !i.name) continue;
        const list = bySet.get(String(i.set)) || [];
        if (list.length < LIST_LIMIT) list.push({ name: String(i.name), svg: '' });
        bySet.set(String(i.set), list);
      }
      remote = (Array.isArray(res.sets) ? res.sets : []).map((s) => ({
        set: String(s.set || ''),
        title: String(s.set || ''),
        count: Number(s.count) || 0,
        icons: bySet.get(String(s.set || '')) || [],
      })).filter((s) => s.set);
      remoteNote = '';
      refreshPanel();
    }, (err) => {
      if (mine !== asked) return;
      remote = [];
      if (/unknown method/i.test(String((err && err.message) || err))) { remoteKnown = false; remoteNote = ''; }
      else { remoteFor = null; remoteNote = 'The project’s icon sets could not be read'; }
      refreshPanel();
    });
  }

  /** Read waiting project icons, a few at a time; a grid drawn again replaces the queue. */
  function pump() {
    const project = state.mockup ? state.mockup.project_id : null;
    if (!project) { queue = []; return; }
    while (reading < READERS && queue.length) {
      const job = queue.shift();
      const key = `${job.set}/${job.name}`;
      if (read.has(key)) { show(job.button, read.get(key)); continue; }
      reading++;
      board.call('design.icons.read', { project_id: project, set: job.set, name: job.name })
        .then((res) => packageMarkup(String(res.svg || ''), job.set, job.name), () => '')
        .then((markup) => {
          reading--;
          read.set(key, markup);
          show(job.button, markup);
          pump();
        });
    }
  }

  function show(button, markup) {
    if (!button.isConnected) return;
    button.classList.remove('wait');
    if (!markup) { button.disabled = true; return; }
    button.innerHTML = sized(markup, '16px');
  }

  // ─── the picker ───────────────────────────────────────────────────────────

  function setsNow() {
    const sets = [{ id: 'basic', title: 'Basic' }];
    if (partIcons().length) sets.push({ id: 'parts', title: 'Project' });
    for (const s of remote) sets.push({ id: `set:${s.set}`, title: s.title });
    return sets;
  }

  function iconsNow() {
    const q = query.trim().toLowerCase();
    if (current === 'basic') {
      return basic.filter((i) => !q || i.words.includes(q)).map((i) => ({ name: i.name, markup: i.markup }));
    }
    if (current === 'parts') {
      return partIcons().filter((i) => !q || i.name.toLowerCase().includes(q)).map((i) => {
        const key = `parts/${i.name}`;
        if (!read.has(key)) read.set(key, packageMarkup(i.svg, 'project', i.name));
        return { name: i.name, markup: read.get(key) };
      }).filter((i) => i.markup);
    }
    const set = remote.find((s) => `set:${s.set}` === current);
    if (!set) return [];
    return set.icons.map((i) => {
      const key = `${set.set}/${i.name}`;
      if (!read.has(key) && i.svg) read.set(key, packageMarkup(i.svg, set.set, i.name));
      return { name: i.name, set: set.set, markup: read.has(key) ? read.get(key) : null };
    }).filter((i) => i.markup !== '');
  }

  function build() {
    const sets = setsNow();
    if (!sets.some((s) => s.id === current)) current = 'basic';
    const icons = iconsNow();
    queue = [];
    const grid = h('div', { class: 'cx-icon-grid', role: 'group', 'aria-label': 'Icons' }, icons.map((icon) => {
      const button = h('button', { type: 'button', class: 'cx-icon', title: tidy(icon.name), 'aria-label': `${tidy(icon.name)} icon` });
      if (icon.markup) button.innerHTML = sized(icon.markup, '16px');
      else { button.classList.add('wait'); queue.push({ set: icon.set, name: icon.name, button }); }
      button.addEventListener('click', () => use(icon.name, read.get(`${icon.set}/${icon.name}`) || icon.markup));
      return button;
    }));
    const remoteSet = remote.find((s) => `set:${s.set}` === current);
    let count = `${icons.length} ${icons.length === 1 ? 'icon' : 'icons'}`;
    if (remoteSet && remoteSet.count > icons.length) count = `${icons.length} of ${remoteSet.count} icons · search to narrow`;
    if (!icons.length) count = query ? `No icon is called “${query.trim()}” here` : 'This set is empty';
    const foot = h('span', { class: 'ap faint foot', role: 'status' }, [count, destination().words, remoteNote].filter(Boolean).join(' · '));
    const tabs = sets.length > 1
      ? h('div', { class: 'sets', role: 'group', 'aria-label': 'Icon set' }, sets.map((s) => h('button', {
        type: 'button', 'aria-pressed': s.id === current ? 'true' : 'false', onclick: () => { current = s.id; refreshPanel(); },
      }, s.title)))
      : null;
    return { tabs, grid, foot };
  }

  /** Draw the sets, the grid and the foot again; the search field is kept, with its caret. */
  function refreshPanel() {
    if (!panel) return;
    const { tabs, grid, foot } = build();
    for (const node of [...panel.node.children]) if (node !== panel.top && node !== panel.input) node.remove();
    if (tabs) panel.node.append(tabs);
    panel.node.append(grid, foot);
    pump();
  }

  function open() {
    if (!board.editor) return;
    if (state.mode !== 'edit') board.setMode('edit');
    if (panel) { panel.input.focus(); return; }
    const input = h('input', {
      class: 'cx-ask', type: 'search', placeholder: 'Search icons by name', autocomplete: 'off', spellcheck: 'false', 'aria-label': 'Search icons by name',
    });
    input.value = query;
    input.addEventListener('input', () => { query = input.value; loadRemote(); refreshPanel(); });
    input.addEventListener('keydown', (e) => {
      if (e.key === 'Enter') {
        e.preventDefault();
        const first = panel && panel.node.querySelector('.cx-icon:not(:disabled)');
        if (first) first.click();
      }
    });
    const top = h('div', { class: 'top' },
      h('span', { class: 'ap live', text: 'Icons' }),
      h('button', { type: 'button', class: 'detent tiny', onclick: close }, 'Close'));
    const node = h('div', { class: 'cx-panel cx-icons', 'data-ui': '', role: 'dialog', 'aria-label': 'Icons' }, top, input);
    node.addEventListener('keydown', (e) => {
      if (e.key !== 'Escape') return;
      // the picker takes this Escape; the mode under it keeps its selection
      e.preventDefault();
      e.stopPropagation();
      close();
    });
    board.layers.top.appendChild(node);
    panel = { node, top, input };
    loadRemote();
    refreshPanel();
    input.focus();
  }

  function close() {
    if (!panel) return;
    panel.node.remove();
    panel = null;
    queue = [];
    board.viewport.focus({ preventScroll: true });
  }

  // ─── the style box ────────────────────────────────────────────────────────

  function section({ frame, elements, row, seg }) {
    const icon = elements.length === 1 && isIcon(elements[0]) ? elements[0] : null;
    const box = h('div', {});
    box.append(row('Icon', h('button', { type: 'button', class: 'detent tiny', onclick: open }, icon ? 'Replace icon' : 'Add icon')));
    if (icon) {
      const ladder = board.editor.stepsFor(frame).type;
      const picks = ladder.length <= 4 ? ladder : [ladder[0], ladder[Math.round((ladder.length - 1) / 3)], ladder[Math.round(((ladder.length - 1) * 2) / 3)], ladder[ladder.length - 1]];
      const width = frame.rect(icon).w;
      box.append(row('Size', seg('Icon size', [...new Set(picks)].map((s) => ({
        label: s.label, on: Math.abs(s.px - width) < 0.5,
        pick: () => board.editor.applyProps({ width: s.css, height: s.css }, { whole: `Set the size of the icon to ${s.label}` }),
      })))));
    }
    return box;
  }

  // ─── keeping up with the board ────────────────────────────────────────────

  const button = h('button', { type: 'button', class: 'detent', 'data-act': 'icons', title: 'Pick an icon', onclick: () => (panel ? close() : open()) }, 'Icons');
  button.hidden = state.mode === 'draw';
  actionBar(board).appendChild(button);

  board.on('mode', (mode) => {
    button.hidden = mode === 'draw';
    if (mode !== 'edit') close();
  });
  board.on('post:selection', () => { if (panel) refreshPanel(); });
  board.on('tokens', () => { if (panel) refreshPanel(); });
  board.on('mockup', () => { if (panel) loadRemote(); });
  board.on('message:icons', () => open());

  if (board.editor) board.editor.addSection(section);

  board.icons = { open, close, names: () => basic.map((i) => i.name) };
}
