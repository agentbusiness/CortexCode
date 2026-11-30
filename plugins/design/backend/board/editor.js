/*
 * Edit mode: the screen is a live page moved with the mouse.
 *
 * Every gesture works on the real DOM of the screen and ends as a list of Ops:
 *
 *   {op: "move", part, into, before?}      drag a part to another place in the layout
 *   {op: "set_style", part, prop, value}   pull an edge or a space, pick in the style box
 *   {op: "set_text", part, text}           double-click and rewrite
 *   {op: "set_attr", part, name, value}    drop a picture on a picture
 *   {op: "insert", into, before?, html}    drop a picture or one of the project's parts, wrap
 *   {op: "remove", part}                   delete
 *   {op: "duplicate", part}                duplicate
 *
 * The Ops of one gesture go to board.commit, which carries them out on the page, sends them in
 * one design.screen.edit call and keeps their inverse for undo. Parts are addressed by data-cx;
 * an element without one is never the target: the editor walks up to the nearest that has it.
 *
 * Nothing here is typed as a number. Sizes and spaces move through the project's own steps
 * (design.styles.read); when the project declares none, the steps are read from the values the
 * screen already uses. Holding Alt while pulling an edge allows free pixels.
 *
 * For later modules, `board.editor` offers: selection(), select(frame, elements), selectPart(id),
 * applyStyle(prop, value, words), applyProps(props, words), applyToken({kind, name, value}),
 * movePart(part, into, before, screenId), stepsFor(frame), nameOf(el),
 * describe(el), summarize(frame, ops, words), dropAt(frame, fx, fy, dragged, tags),
 * insertAt(frame, drop, html, label), placePart({name, html}), addSection(fn) where
 * fn({frame, elements, row, seg}) returns a node for the style box or null, and refresh().
 */

const SLOP = 4;                 // px a press may wander before it becomes a drag
const HANDLE_REACH = 6;         // px around a handle that still grabs it
const STRIP = 6;                // px of an edge strip that grabs a space
const SCAN_LIMIT = 1500;        // parts read when deriving steps or looking for alignment
const AUTOSCROLL_EDGE = 28;     // board px from a screen's edge where a drag scrolls it
const AUTOSCROLL_STEP = 12;

/* Tags that are one thing, never a place to put other parts. */
const LEAF_TAGS = new Set(['img', 'input', 'br', 'hr', 'video', 'audio', 'canvas', 'iframe', 'embed', 'object',
  'select', 'textarea', 'svg', 'picture', 'progress', 'meter', 'button', 'a', 'p', 'h1', 'h2', 'h3', 'h4', 'h5',
  'h6', 'span', 'label', 'small', 'strong', 'em', 'b', 'i', 'u', 'code', 'pre', 'option', 'summary', 'legend',
  'figcaption', 'blockquote']);
const REPLACED_TAGS = new Set(['img', 'video', 'canvas', 'svg', 'picture', 'iframe']);
/* Tags whose content is not words a person can rewrite in place. */
const WORDLESS_TAGS = new Set(['img', 'input', 'br', 'hr', 'video', 'audio', 'canvas', 'iframe', 'embed', 'object',
  'select', 'textarea', 'svg', 'picture', 'progress', 'meter', 'table', 'thead', 'tbody', 'tfoot', 'tr', 'ul', 'ol']);
/* Parents that take one kind of child only. */
const STRICT_CHILD = { table: ['thead', 'tbody', 'tfoot', 'tr'], thead: ['tr'], tbody: ['tr'], tfoot: ['tr'], tr: ['td', 'th'], ul: ['li'], ol: ['li'], dl: ['dt', 'dd'] };

const FRACTIONS = [['Quarter', '25%'], ['Third', '33.333%'], ['Half', '50%'], ['Two thirds', '66.667%'], ['Three quarters', '75%']];
const SPACE_WORDS = ['Hairline', 'Tightest', 'Tight', 'Snug', 'Regular', 'Relaxed', 'Roomy', 'Wide', 'Widest'];
const SPACE_PICKS = { 1: [4], 2: [2, 6], 3: [2, 4, 6], 4: [2, 3, 4, 6], 5: [1, 2, 4, 6, 7], 6: [1, 2, 3, 4, 6, 7], 7: [1, 2, 3, 4, 5, 6, 7], 8: [0, 1, 2, 3, 4, 5, 6, 7], 9: [0, 1, 2, 3, 4, 5, 6, 7, 8] };
const TYPE_WORDS = ['Tiny', 'Label', 'Small', 'Regular', 'Medium', 'Large', 'Title', 'Display', 'Huge'];
const TYPE_PICKS = { 1: [3], 2: [2, 5], 3: [2, 3, 5], 4: [2, 3, 5, 6], 5: [1, 2, 3, 5, 6], 6: [1, 2, 3, 4, 5, 6], 7: [0, 1, 2, 3, 4, 5, 6], 8: [0, 1, 2, 3, 4, 5, 6, 7], 9: [0, 1, 2, 3, 4, 5, 6, 7, 8] };
const WEIGHTS = [['Regular', 400], ['Medium', 500], ['Semi', 600], ['Bold', 700]];
const TYPE_HINT = /font|text|type|\bfs\b/i;
const DIM_HINT = /width|height|container|measure|column|sidebar|page|max|min/i;

/* What the pane is told about each selected part. */
const STYLE_PROPS = ['color', 'background-color', 'border-color', 'border-radius', 'font-family', 'font-size',
  'font-weight', 'text-align', 'display', 'flex-direction', 'justify-content', 'align-items', 'gap', 'padding',
  'margin', 'width', 'height'];

/* How a style is called in a sentence. */
const STYLE_THINGS = [
  [/^padding/, 'space inside'], [/^margin/, 'space around'], [/gap$/, 'space between the parts'],
  [/^background/, 'fill'], [/^border.*color$/, 'line colour'], [/^color$/, 'text colour'],
  [/^font-size$/, 'text size'], [/^font-weight$/, 'weight'], [/radius$/, 'corners'],
  [/^(display|flex-direction|grid-template-columns)$/, 'layout'],
  [/^(justify-content|align-items|justify-items|text-align)$/, 'alignment'],
  [/^width$/, 'width'], [/^height$/, 'height'], [/^flex$/, 'width'],
];

export function install(board) {
  const { h, place, clamp, partId, nextPartSibling, prevPartSibling, documentOrder } = board.util;
  const state = board.state;

  // ─── what the editor holds ────────────────────────────────────────────────

  const sel = { screenId: null, ids: [] };
  let hover = null;             // {frame, el}: the part under an idle pointer
  let hoverZone = null;         // a handle or a space strip under an idle pointer
  let gesture = null;           // the press or drag in progress
  let text = null;              // the text being rewritten
  let placing = null;           // a part from the pane waiting to be dropped
  let fileDrop = null;          // where a dragged picture file would land
  let hint = null;              // a sentence shown by the pointer until the next press
  let lastLoc = null;
  let colorTarget = 'fill';
  let panel = null;             // the style box
  let crumbs = null;            // the breadcrumb by the selection
  let selectionQueued = false;
  const sections = [];          // extra rows of the style box, added by other modules

  // ─── reading the page ─────────────────────────────────────────────────────

  const styleOf = (frame, el) => frame.win.getComputedStyle(el);
  const partChildren = (el) => [...el.children].filter((c) => partId(c));
  const partParent = (el) => (el && el.parentElement ? el.parentElement.closest('[data-cx]') : null);
  const px = (v) => parseFloat(v) || 0;

  function short(value, max = 28) {
    const s = String(value || '').replace(/\s+/g, ' ').trim();
    if (s.length <= max) return s;
    const cut = s.slice(0, max);
    const space = cut.lastIndexOf(' ');
    return `${(space > max * 0.5 ? cut.slice(0, space) : cut).trim()}…`;
  }

  function hasOwnText(el) {
    for (const n of el.childNodes) if (n.nodeType === 3 && n.nodeValue.trim()) return true;
    return false;
  }

  /** What a person would call this part: its label, its title, its own few words, or its kind. */
  function nameOf(el) {
    if (!el) return 'this part';
    const tag = el.localName;
    const said = el.getAttribute('aria-label') || el.getAttribute('alt') || el.getAttribute('title');
    if (said) return short(said);
    if (tag === 'input' || tag === 'select' || tag === 'textarea') {
      const label = el.id ? el.ownerDocument.querySelector(`label[for="${board.util.cssEscape(el.id)}"]`) : null;
      return short((label && label.textContent) || el.getAttribute('placeholder') || el.getAttribute('name') || '') || 'the field';
    }
    const own = short(el.textContent);
    if (!partChildren(el).length && own) return own;
    const head = el.querySelector('h1, h2, h3, h4, h5, h6, legend, label, th, [class*="label" i], [class*="title" i], [class*="heading" i]');
    if (head && short(head.textContent)) return short(head.textContent);
    if (own && own.length <= 28 && el.textContent.trim().length <= 28) return own;
    const kinds = { img: 'the picture', svg: 'the drawing', table: 'the table', ul: 'the list', ol: 'the list', nav: 'the navigation', header: 'the top bar', footer: 'the foot', form: 'the form', button: 'the button', main: 'the page', body: 'the page' };
    if (kinds[tag]) return kinds[tag];
    return own || 'this part';
  }

  /** The kind of thing a part is, for the style box's heading: "a group of 3 cards". */
  function describe(el) {
    const tag = el.localName;
    if (REPLACED_TAGS.has(tag)) return 'a picture';
    if (tag === 'button' || el.getAttribute('role') === 'button') return 'a button';
    if (tag === 'input' || tag === 'select' || tag === 'textarea') return 'a field';
    if (tag === 'table') return 'a table';
    if (/^h[1-6]$/.test(tag)) return 'a title';
    const kids = partChildren(el);
    if (!kids.length) return el.textContent.trim() ? 'text' : 'an empty box';
    const nouns = ['card', 'chip', 'row', 'item', 'button', 'tab', 'cell', 'column', 'field', 'link'];
    const byTag = { li: 'item', tr: 'row', td: 'cell', th: 'cell', button: 'button', a: 'link', input: 'field' };
    let noun = byTag[kids[0].localName] || '';
    if (!noun) {
      const classes = String(kids[0].getAttribute('class') || '').toLowerCase();
      noun = nouns.find((n) => classes.includes(n)) || 'part';
    }
    if (!kids.every((k) => k.localName === kids[0].localName)) noun = 'part';
    return `a group of ${kids.length} ${noun}${kids.length === 1 ? '' : 's'}`;
  }

  function names(els) {
    if (els.length === 1) return nameOf(els[0]);
    if (els.length === 2) return `${nameOf(els[0])} and ${nameOf(els[1])}`;
    return `${els.length} parts`;
  }

  /** Can other parts be put inside this one? */
  function canHold(frame, el) {
    if (!el || !partId(el)) return false;
    if (LEAF_TAGS.has(el.localName) || el.closest('svg')) return false;
    const display = styleOf(frame, el).display;
    if (display === 'inline' || display === 'contents' || display === 'none') return false;
    return partChildren(el).length > 0 || !hasOwnText(el);
  }

  /** Does this parent take parts of these tags? A list takes list items, a table row takes cells. */
  function accepts(container, tags) {
    const allowed = STRICT_CHILD[container.localName];
    return !allowed || tags.every((t) => allowed.includes(t));
  }

  /** The children that take part in the layout: shown, and not lifted out of the flow. */
  function flowChildren(frame, el) {
    return partChildren(el).filter((k) => {
      const cs = styleOf(frame, k);
      if (cs.display === 'none' || cs.position === 'absolute' || cs.position === 'fixed') return false;
      const r = k.getBoundingClientRect();
      return r.width > 0 || r.height > 0;
    });
  }

  function contentBox(frame, el) {
    const r = frame.rect(el);
    const cs = styleOf(frame, el);
    const l = px(cs.borderLeftWidth) + px(cs.paddingLeft), t = px(cs.borderTopWidth) + px(cs.paddingTop);
    const rr = px(cs.borderRightWidth) + px(cs.paddingRight), b = px(cs.borderBottomWidth) + px(cs.paddingBottom);
    return { x: r.x + l, y: r.y + t, w: Math.max(0, r.w - l - rr), h: Math.max(0, r.h - t - b) };
  }

  /**
   * Which way a container lays its children out: "row" or "column". Read from its style where it
   * says (flex, grid) and from where the children really are otherwise, so it is right for any
   * writing direction.
   */
  function flowOf(frame, container, kids) {
    const cs = styleOf(frame, container);
    if (cs.display.includes('flex')) return cs.flexDirection.startsWith('column') ? 'column' : 'row';
    if (cs.display.includes('grid')) return 'row';
    if (kids.length >= 2) {
      const a = frame.rect(kids[0]), b = frame.rect(kids[1]);
      const overlap = Math.min(a.y + a.h, b.y + b.h) - Math.max(a.y, b.y);
      return overlap > Math.min(a.h, b.h) / 2 ? 'row' : 'column';
    }
    if (kids.length === 1) return styleOf(frame, kids[0]).display.startsWith('inline') ? 'row' : 'column';
    return 'column';
  }

  /** Children grouped into the lines they sit on, top to bottom, each line left to right. */
  function linesOf(kids, boxes) {
    const lines = [];
    for (const k of [...kids].sort((a, b) => boxes.get(a).y - boxes.get(b).y)) {
      const r = boxes.get(k);
      const mid = r.y + r.h / 2;
      const line = lines.find((l) => mid >= l.top && mid <= l.bottom);
      if (line) { line.items.push(k); line.top = Math.min(line.top, r.y); line.bottom = Math.max(line.bottom, r.y + r.h); }
      else lines.push({ top: r.y, bottom: r.y + r.h, items: [k] });
    }
    lines.sort((a, b) => a.top - b.top);
    for (const l of lines) l.items.sort((a, b) => boxes.get(a).x - boxes.get(b).x);
    return lines;
  }

  // ─── the project's steps ──────────────────────────────────────────────────

  function pxOf(value) {
    const m = /^(-?\d*\.?\d+)(px|rem|em)?$/.exec(String(value == null ? '' : value).trim());
    if (!m) return NaN;
    const n = parseFloat(m[1]);
    return m[2] === 'rem' || m[2] === 'em' ? n * 16 : n;
  }

  function tidyName(name) {
    const s = String(name || '').replace(/^--/, '').replace(/[-_.]+/g, ' ').trim();
    return s ? s[0].toUpperCase() + s.slice(1) : 'Step';
  }

  /** Name a ladder of sizes in plain words: three steps are Tight, Regular, Roomy. */
  function nameLadder(steps, words, picks) {
    const chosen = picks[steps.length];
    steps.forEach((s, i) => { s.label = chosen ? words[chosen[i]] : tidyName(s.name) || `Step ${i + 1}`; });
    return steps;
  }

  /** A token as it is written into a style: by its name when the screen defines it, else its value. */
  function tokenCss(frame, token) {
    const name = String(token.name || '');
    if (name.startsWith('--') && styleOf(frame, frame.doc.documentElement).getPropertyValue(name).trim()) return `var(${name})`;
    return String(token.value);
  }

  function ladderFrom(frame, tokens) {
    const seen = new Set();
    return tokens
      .map((t) => ({ name: t.name, px: pxOf(t.value), css: tokenCss(frame, t) }))
      .filter((s) => Number.isFinite(s.px) && s.px > 0 && !seen.has(s.px) && seen.add(s.px))
      .sort((a, b) => a.px - b.px);
  }

  /** The values a screen already uses, most used first: the steps of a project that declares none. */
  function usedIn(frame) {
    const count = { space: new Map(), type: new Map(), radius: new Map(), color: new Map() };
    const bump = (map, key) => { if (key) map.set(key, (map.get(key) || 0) + 1); };
    const els = [...frame.doc.querySelectorAll('[data-cx]')].slice(0, SCAN_LIMIT);
    for (const el of els) {
      const cs = styleOf(frame, el);
      for (const p of ['paddingTop', 'paddingLeft', 'marginTop', 'marginBottom', 'rowGap', 'columnGap']) {
        const v = Math.round(px(cs[p]));
        if (v > 0 && v <= 96) bump(count.space, v);
      }
      bump(count.type, Math.round(px(cs.fontSize) * 2) / 2);
      const r = Math.round(px(cs.borderTopLeftRadius));
      if (r > 0) bump(count.radius, r);
      bump(count.color, cs.color);
      if (cs.backgroundColor !== 'rgba(0, 0, 0, 0)' && cs.backgroundColor !== 'transparent') bump(count.color, cs.backgroundColor);
      if (px(cs.borderTopWidth) > 0) bump(count.color, cs.borderTopColor);
    }
    const top = (map, n) => [...map.entries()].sort((a, b) => b[1] - a[1]).slice(0, n).map((e) => e[0]);
    const ladder = (map, n) => top(map, n).sort((a, b) => a - b).map((v) => ({ name: '', px: v, css: `${v}px` }));
    return {
      space: ladder(count.space, 7),
      type: ladder(count.type, 7),
      radius: ladder(count.radius, 4),
      color: top(count.color, 12).map((v) => ({ label: hexOf(v), css: v, value: v })),
    };
  }

  /**
   * The steps offered on one screen: the project's tokens by kind, and for a kind the project
   * does not declare, the values this screen already uses.
   */
  function stepsFor(frame) {
    if (frame._steps) return frame._steps;
    const groups = { color: [], space: [], type: [], dim: [], radius: [] };
    for (const t of state.tokens) {
      if (t.kind === 'color') groups.color.push(t);
      else if (t.kind === 'space') groups.space.push(t);
      else if (t.kind === 'radius') groups.radius.push(t);
      else if (t.kind === 'size') {
        const n = pxOf(t.value);
        if (!Number.isFinite(n)) continue;
        if (TYPE_HINT.test(t.name)) groups.type.push(t);
        else if (DIM_HINT.test(t.name) || n > 72) groups.dim.push(t);
        else groups.type.push(t);
      } else if (t.kind === 'font' && TYPE_HINT.test(t.name) && Number.isFinite(pxOf(t.value))) groups.type.push(t);
    }
    let read = null;
    const used = () => read || (read = usedIn(frame));
    let space = ladderFrom(frame, groups.space);
    if (!space.length) space = used().space.length ? used().space : [4, 8, 16, 24].map((v) => ({ name: '', px: v, css: `${v}px` }));
    let type = ladderFrom(frame, groups.type);
    if (!type.length) type = used().type.length ? used().type : [12, 14, 18].map((v) => ({ name: '', px: v, css: `${v}px` }));
    let radius = ladderFrom(frame, groups.radius);
    if (!radius.length) radius = used().radius;
    const dim = nameLadder(ladderFrom(frame, groups.dim), [], {});
    let colors = groups.color
      .filter((t) => !/var\(/.test(String(t.value)) && cssColor(t.value))
      .map((t) => ({ label: tidyName(t.name), css: tokenCss(frame, t), value: String(t.value) }));
    if (!colors.length) colors = used().color;
    // Soft is a small radius, Round the largest the project has (or a full pill when it has one step).
    const soft = radius.length ? radius[Math.floor((radius.length - 1) / 2)] : { px: 6, css: '6px' };
    const round = radius.length > 1 ? radius[radius.length - 1] : { px: 9999, css: '9999px' };
    frame._steps = {
      space: nameLadder(space, SPACE_WORDS, SPACE_PICKS),
      type: nameLadder(type, TYPE_WORDS, TYPE_PICKS),
      dim,
      colors,
      corners: [
        { label: 'Square', px: 0, css: '0' },
        { label: 'Soft', px: soft.px, css: soft.css },
        { label: 'Round', px: round.px, css: round.css },
      ],
    };
    return frame._steps;
  }

  function spaceLadder(frame) {
    return [{ label: 'None', px: 0, css: '0' }, ...stepsFor(frame).space];
  }

  function nearest(ladder, value) {
    let best = ladder[0];
    for (const s of ladder) if (Math.abs(s.px - value) < Math.abs(best.px - value)) best = s;
    return best;
  }

  /** The three steps the style box shows from a longer ladder (the whole ladder when it is short). */
  function anchors(ladder, labels) {
    const picked = ladder.filter((s) => labels.includes(s.label));
    if (picked.length >= 2) return picked;
    if (ladder.length <= 4) return ladder;
    const last = ladder.length - 1;
    return [ladder[Math.round(last * 0.25)], ladder[Math.round(last * 0.5)], ladder[Math.round(last * 0.75)]];
  }

  // colours are compared as the browser computes them, whatever way they were written
  const probe = document.createElement('span');
  probe.hidden = true;
  document.body.appendChild(probe);
  const colorCache = new Map();
  function cssColor(value) {
    const key = String(value);
    if (colorCache.has(key)) return colorCache.get(key);
    probe.style.color = '';
    probe.style.color = key;
    const out = probe.style.color ? getComputedStyle(probe).color : '';
    colorCache.set(key, out);
    return out;
  }

  function hexOf(rgb) {
    const m = /rgba?\(([^)]+)\)/.exec(String(rgb));
    if (!m) return String(rgb);
    const [r, g, b] = m[1].split(/[\s,/]+/).map(Number);
    return `#${[r, g, b].map((n) => clamp(Math.round(n) || 0, 0, 255).toString(16).padStart(2, '0')).join('').toUpperCase()}`;
  }

  // ─── the selection ────────────────────────────────────────────────────────

  const selFrame = () => (sel.screenId ? board.frames.get(sel.screenId) || null : null);

  /** The selected elements that are still in the page, in the page's order. */
  function selection() {
    const frame = selFrame();
    if (!frame || !frame.ready) return [];
    return sel.ids.map((id) => frame.part(id)).filter(Boolean).sort(documentOrder);
  }

  /** The selection without parts that sit inside another selected part. */
  function selectionRoots() {
    const els = selection();
    return els.filter((el) => !els.some((other) => other !== el && other.contains(el)));
  }

  function isSelected(el) {
    return sel.ids.includes(partId(el));
  }

  function insideSelection(frame, el) {
    if (frame.id !== sel.screenId) return false;
    return selection().some((s) => s === el || s.contains(el));
  }

  function select(frame, els, { add = false } = {}) {
    const ids = (els || []).map(partId).filter(Boolean);
    if (!frame || !ids.length) { clearSelection(); return; }
    if (add && sel.screenId === frame.id) {
      for (const id of ids) {
        const at = sel.ids.indexOf(id);
        if (at >= 0) sel.ids.splice(at, 1); else sel.ids.push(id);
      }
    } else {
      sel.screenId = frame.id;
      sel.ids = ids;
    }
    if (!sel.ids.length) sel.screenId = null;
    board.setCurrent(frame.id);
    selectionChanged();
  }

  function clearSelection() {
    if (!sel.ids.length && !sel.screenId) return;
    sel.screenId = null;
    sel.ids = [];
    selectionChanged();
  }

  function selectPart(id, screenId) {
    const order = [board.frames.get(screenId), selFrame(), board.frames.get(state.currentScreen), ...board.frames.values()];
    for (const frame of order) {
      const el = frame && frame.ready ? frame.part(id) : null;
      if (el) { select(frame, [el]); return true; }
    }
    return false;
  }

  function selectParent() {
    const els = selection();
    const frame = selFrame();
    if (!els.length) return false;
    const up = partParent(els[0]);
    if (up) select(frame, [up]); else clearSelection();
    return true;
  }

  function selectionChanged() {
    hoverZone = null;
    renderPanel();
    queueSelectionPost();
    board.requestDraw();
  }

  /** Tell the pane what is selected, once per turn however many things changed. */
  function queueSelectionPost() {
    if (selectionQueued) return;
    selectionQueued = true;
    queueMicrotask(() => {
      selectionQueued = false;
      const frame = selFrame();
      const parts = selection().map((el) => {
        const cs = styleOf(frame, el);
        const styles = {};
        for (const p of STYLE_PROPS) styles[p] = cs.getPropertyValue(p);
        return { part: partId(el), tag: el.localName, text: short(el.textContent, 120), box: frame.pageBox(el), styles };
      });
      board.post('selection', { screen_id: sel.screenId || state.currentScreen || '', parts });
    });
  }

  // ─── sentences ────────────────────────────────────────────────────────────

  const quote = (s) => `“${short(s, 40)}”`;

  function thingOf(prop) {
    const found = STYLE_THINGS.find(([re]) => re.test(prop));
    return found ? found[1] : prop;
  }

  /** "above Period", "left of Total", "into Totals": where a slot is, said by what is beside it. */
  function placeWords(drop) {
    const column = drop.flow === 'column';
    if (drop.next) return `${column ? 'above' : 'left of'} ${nameOf(drop.next)}`;
    if (drop.prev) return `${column ? 'below' : 'right of'} ${nameOf(drop.prev)}`;
    return `into ${nameOf(drop.container)}`;
  }

  /** The same, worked out from a move or insert Op against the page as it is now. */
  function placeOfOp(frame, op, moved = []) {
    const container = frame.part(op.into);
    if (!container) return '';
    const before = op.before ? frame.part(op.before) : null;
    const kids = flowChildren(frame, container).filter((k) => !moved.includes(k));
    const flow = flowOf(frame, container, kids);
    if (before) return placeWords({ flow, next: before, container });
    const last = kids[kids.length - 1];
    return placeWords({ flow, prev: last || null, container });
  }

  /**
   * One plain sentence for a list of Ops, written from the Ops themselves and the page as it is
   * before they are carried out. `words` lets a gesture name what the Ops cannot say:
   * {label} the step's name ("Roomy"), {thing} what was set ("layout"), {whole} the full sentence.
   */
  function summarize(frame, ops, words = {}) {
    if (words.whole) return words.whole;
    if (!ops.length) return '';
    const kinds = new Set(ops.map((o) => o.op));
    const subjects = [...new Set(ops.map((o) => o.part).filter(Boolean))].map((id) => frame.part(id)).filter(Boolean);
    const who = subjects.length ? names(subjects) : 'the screen';
    const first = ops[0];
    if (kinds.size === 1) {
      switch (first.op) {
        case 'move':
          return `Moved ${who} ${placeOfOp(frame, first, subjects)}`.trim();
        case 'set_style': {
          const thing = words.thing || thingOf(first.prop);
          if (first.value === '' && !words.label) return `Cleared the ${thing} of ${who}`;
          return `Set the ${thing} of ${who} to ${words.label || first.value}`;
        }
        case 'set_text': {
          const el = frame.part(first.part);
          return `Rewrote ${quote(el ? el.textContent : '')} as ${quote(first.text)}`;
        }
        case 'set_attr':
          return first.name === 'src' ? `Replaced ${who} with another picture` : `Set ${first.name} on ${who}`;
        case 'insert':
          return `Added ${words.label || 'a part'} ${placeOfOp(frame, first)}`.trim();
        case 'remove':
          return `Removed ${who}`;
        case 'duplicate':
          return `Duplicated ${who}`;
        case 'set_var':
          return `Set ${first.name} to ${words.label || first.value}`;
        default:
          break;
      }
    }
    return `Made ${ops.length} changes to ${who}`;
  }

  function commit(frame, ops, words) {
    if (!ops.length) return Promise.resolve(null);
    return board.commit(frame, ops, { summary: summarize(frame, ops, words) });
  }

  /** After a change that made new parts, the new parts become the selection. */
  function commitAndSelect(frame, ops, words) {
    const mine = sel.ids.join('\n');
    return commit(frame, ops, words).then((res) => {
      if (!res || !res.created.length || sel.ids.join('\n') !== mine) return res;
      select(frame, res.created.map((id) => frame.part(id)).filter(Boolean));
      return res;
    });
  }

  // ─── where a dragged part can land ────────────────────────────────────────

  /**
   * Insertion in DOM terms for slot `s` of one visual run (a column, or one line of a row).
   * A run drawn against the DOM order (right-to-left text, a reversed flex) is `reversed`: there
   * the visually earlier neighbour comes later in the DOM.
   */
  function domSlot(run, s, kids, index, reversed) {
    const a = run[s - 1] || null, b = run[s] || null;
    const after = (k) => kids[index.get(k) + 1] || null;
    let ref = null;
    if (a && b) ref = reversed ? a : b;
    else if (b) ref = reversed ? after(b) : b;
    else if (a) ref = reversed ? a : after(a);
    return { ref, prev: a, next: b };
  }

  const runsBackwards = (run, index) => run.length > 1 && index.get(run[0]) > index.get(run[1]);

  /**
   * The slot among a container's children nearest to a point: the sibling to insert before (or
   * none, for the end), the visual neighbours, and the line to draw. Everything is decided from
   * where the children are drawn, so reversed and right-to-left layouts need no special case.
   */
  function slotIn(frame, container, fx, fy, dragged) {
    const kids = flowChildren(frame, container).filter((k) => !dragged.includes(k));
    const content = contentBox(frame, container);
    let flow = flowOf(frame, container, kids);
    if (!kids.length) {
      const line = flow === 'row'
        ? { x: content.x, y: content.y, w: 0, h: Math.max(content.h, 12) }
        : { x: content.x, y: content.y, w: content.w, h: 0 };
      return { ref: null, prev: null, next: null, flow, line };
    }
    const boxes = new Map(kids.map((k) => [k, frame.rect(k)]));
    const index = new Map(kids.map((k, i) => [k, i]));
    const lines = flow === 'row' ? linesOf(kids, boxes) : null;
    // a "row" whose every line holds one child is a column in all but name (a one-column grid)
    if (lines && lines.length > 1 && lines.every((l) => l.items.length === 1)) flow = 'column';
    if (flow === 'column') {
      const order = [...kids].sort((a, b) => boxes.get(a).y - boxes.get(b).y || index.get(a) - index.get(b));
      let s = order.findIndex((k) => fy < boxes.get(k).y + boxes.get(k).h / 2);
      if (s < 0) s = order.length;
      const slot = domSlot(order, s, kids, index, runsBackwards(order, index));
      const a = slot.prev ? boxes.get(slot.prev) : null, b = slot.next ? boxes.get(slot.next) : null;
      const y = a && b ? (a.y + a.h + b.y) / 2 : b ? b.y - 3 : a.y + a.h + 3;
      return { ...slot, flow, line: { x: content.x, y, w: content.w, h: 0 } };
    }
    let line = lines.find((l) => fy >= l.top && fy <= l.bottom);
    if (!line) line = lines.reduce((best, l) => (Math.min(Math.abs(fy - l.top), Math.abs(fy - l.bottom)) < Math.min(Math.abs(fy - best.top), Math.abs(fy - best.bottom)) ? l : best));
    let s = line.items.findIndex((k) => fx < boxes.get(k).x + boxes.get(k).w / 2);
    if (s < 0) s = line.items.length;
    const a = line.items[s - 1] ? boxes.get(line.items[s - 1]) : null;
    const b = line.items[s] ? boxes.get(line.items[s]) : null;
    const x = a && b ? (a.x + a.w + b.x) / 2 : b ? b.x - 3 : a.x + a.w + 3;
    // a line of one child takes its direction from a longer line of the same container
    const guideLine = line.items.length > 1 ? line : lines.find((l) => l.items.length > 1);
    const slot = domSlot(line.items, s, kids, index, guideLine ? runsBackwards(guideLine.items, index) : false);
    return { ...slot, flow, line: { x, y: line.top, w: 0, h: line.bottom - line.top } };
  }

  /** Near an outer edge of a container the person means "beside it", not "inside it". */
  function besideEdge(frame, parent, el, fx, fy) {
    const kids = flowChildren(frame, parent);
    const flow = flowOf(frame, parent, kids);
    const r = frame.rect(el);
    if (flow === 'column') {
      const band = Math.min(12, r.h * 0.25);
      return fy < r.y + band || fy > r.y + r.h - band;
    }
    const band = Math.min(12, r.w * 0.25);
    return fx < r.x + band || fx > r.x + r.w - band;
  }

  /** Would this drop leave every dragged part exactly where it is? */
  function staysPut(container, ref, dragged) {
    if (!dragged.length || dragged.some((d) => d.parentElement !== container)) return false;
    const all = partChildren(container);
    const rest = all.filter((k) => !dragged.includes(k));
    const at = ref ? rest.indexOf(ref) : rest.length;
    const next = [...rest.slice(0, at), ...dragged, ...rest.slice(at)];
    return next.every((k, i) => k === all[i]);
  }

  /** What else in the screen the dropped part's leading edge will line up with. */
  function alignmentOf(frame, drop, dragged) {
    const cs = styleOf(frame, drop.container);
    const flexish = cs.display.includes('flex') || cs.display.includes('grid');
    if (flexish && !['normal', 'stretch', 'flex-start', 'start'].includes(cs.alignItems)) return null;
    const column = drop.flow === 'column';
    const edge = column ? drop.line.x : drop.line.y;
    let best = null;
    const els = [...frame.doc.querySelectorAll('[data-cx]')].slice(0, SCAN_LIMIT);
    for (const el of els) {
      if (el === drop.prev || el === drop.next || el.contains(drop.container)) continue;
      if (dragged.some((d) => d.contains(el))) continue;
      const r = frame.rect(el);
      if (!r.w || !r.h) continue;
      if (Math.abs((column ? r.x : r.y) - edge) > 0.75) continue;
      const title = /^h[1-6]$/.test(el.localName);
      const far = column ? Math.abs(r.y - drop.line.y) : Math.abs(r.x - drop.line.x);
      const score = (title ? 0 : 1e6) + far;
      if (!best || score < best.score) best = { el, r, score, title };
    }
    if (!best) return null;
    const line = column
      ? { x: edge, y: Math.min(best.r.y, drop.line.y), w: 0, h: Math.max(best.r.y + best.r.h, drop.line.y) - Math.min(best.r.y, drop.line.y) }
      : { x: Math.min(best.r.x, drop.line.x), y: edge, w: Math.max(best.r.x + best.r.w, drop.line.x) - Math.min(best.r.x, drop.line.x), h: 0 };
    return { line, words: `lined up with ${best.title ? 'the title' : nameOf(best.el)}` };
  }

  /**
   * Where something let go at a point of a screen would land: the container, the sibling it goes
   * before, the line and guide to draw, and the words for the readout. `dragged` are the parts
   * being moved (none for something new); `tags` are the tags of what is coming.
   */
  function dropAt(frame, fx, fy, dragged = [], tags = []) {
    if (!frame || !frame.ready) return null;
    if (fx < 0 || fy < 0 || fx >= frame.width || fy >= frame.height) return null;
    const raw = frame.doc.elementFromPoint(fx, fy);
    let el = raw && raw.closest ? raw.closest('[data-cx]') : null;
    // the inside of a dragged part is not a place to land: step out of it
    for (let stepped = true; stepped && el;) {
      stepped = false;
      for (const d of dragged) if (d.contains(el)) { el = partParent(d); stepped = true; break; }
    }
    // below the last part of a short page there is nothing under the pointer: the page itself takes it
    if (!el && !dragged.length) el = frame.doc.querySelector('[data-cx]');
    if (!el) return null;
    let container = null;
    if (canHold(frame, el)) {
      const parent = partParent(el);
      container = parent && canHold(frame, parent) && besideEdge(frame, parent, el, fx, fy) ? parent : el;
    } else {
      container = partParent(el);
    }
    while (container && !(canHold(frame, container) && accepts(container, tags))) container = partParent(container);
    if (!container) return null;
    const slot = slotIn(frame, container, fx, fy, dragged);
    const drop = { frame, container, ...slot };
    drop.stays = staysPut(container, slot.ref, dragged);
    drop.guide = drop.stays ? null : alignmentOf(frame, drop, dragged);
    drop.words = placeWords(drop);
    return drop;
  }

  /** The picture under a point, when a dropped picture should replace it. */
  function pictureAt(frame, fx, fy) {
    const raw = frame.ready ? frame.doc.elementFromPoint(fx, fy) : null;
    return raw && raw.localName === 'img' && partId(raw) ? raw : null;
  }

  function drawDrop(drop, key) {
    const frame = drop.frame;
    const l = board.scaleBox(drop.line);
    // in a column the part lands between two rows (a level line); in a row, between two columns
    const upright = drop.flow !== 'column';
    const node = board.mark(`${key}-line`, frame.clipIn, `cx-line ${upright ? 'v' : 'h'}`);
    place(node, upright ? { x: l.x, y: l.y, w: 1, h: l.h } : { x: l.x, y: l.y, w: l.w, h: 1 });
    board.outline(`${key}-into`, frame.clipIn, board.layerBox(frame, drop.container), 'hover live');
    if (drop.guide) {
      const g = board.scaleBox(drop.guide.line);
      const guide = board.mark(`${key}-guide`, frame.clipIn, 'cx-guide');
      place(guide, upright ? { x: g.x, y: g.y, w: g.w, h: 1 } : { x: g.x, y: g.y, w: 1, h: g.h });
    }
  }

  // ─── handles and space strips of the selected part ────────────────────────

  /** The gaps between the children of a flex or grid container, as boxes that can be pulled. */
  function gapZones(frame, el) {
    const cs = styleOf(frame, el);
    if (!cs.display.includes('flex') && !cs.display.includes('grid')) return [];
    const kids = flowChildren(frame, el);
    if (kids.length < 2) return [];
    const boxes = new Map(kids.map((k) => [k, frame.rect(k)]));
    const content = contentBox(frame, el);
    const zones = [];
    const lines = linesOf(kids, boxes);
    const column = flowOf(frame, el, kids) === 'column' || (lines.length > 1 && lines.every((l) => l.items.length === 1));
    if (column) {
      const order = [...kids].sort((a, b) => boxes.get(a).y - boxes.get(b).y);
      for (let i = 0; i + 1 < order.length; i++) {
        const a = boxes.get(order[i]), b = boxes.get(order[i + 1]);
        zones.push({ kind: 'gap', axis: 'y', box: { x: content.x, y: a.y + a.h, w: content.w, h: b.y - (a.y + a.h) } });
      }
    } else {
      for (const line of lines) {
        for (let i = 0; i + 1 < line.items.length; i++) {
          const a = boxes.get(line.items[i]), b = boxes.get(line.items[i + 1]);
          zones.push({ kind: 'gap', axis: 'x', box: { x: a.x + a.w, y: line.top, w: b.x - (a.x + a.w), h: line.bottom - line.top } });
        }
      }
    }
    return zones.filter((zn) => zn.box.w >= 0 && zn.box.h >= 0);
  }

  /** The box, in screen px, that a padding or margin strip stands for. */
  function spaceBox(frame, el, zone) {
    if (zone.kind === 'gap') return zone.box;
    const r = frame.rect(el);
    const cs = styleOf(frame, el);
    const min = STRIP / state.zoom;
    const side = zone.side;
    if (zone.kind === 'pad') {
      const bt = px(cs.borderTopWidth), bb = px(cs.borderBottomWidth), bl = px(cs.borderLeftWidth), br = px(cs.borderRightWidth);
      const t = Math.max(px(cs[`padding${side[0].toUpperCase()}${side.slice(1)}`]), min);
      if (side === 'top') return { x: r.x + bl, y: r.y + bt, w: r.w - bl - br, h: t };
      if (side === 'bottom') return { x: r.x + bl, y: r.y + r.h - bb - t, w: r.w - bl - br, h: t };
      if (side === 'left') return { x: r.x + bl, y: r.y + bt, w: t, h: r.h - bt - bb };
      return { x: r.x + r.w - br - t, y: r.y + bt, w: t, h: r.h - bt - bb };
    }
    const t = Math.max(px(cs[`margin${side[0].toUpperCase()}${side.slice(1)}`]), min);
    if (side === 'top') return { x: r.x, y: r.y - t, w: r.w, h: t };
    if (side === 'bottom') return { x: r.x, y: r.y + r.h, w: r.w, h: t };
    if (side === 'left') return { x: r.x - t, y: r.y, w: t, h: r.h };
    return { x: r.x + r.w, y: r.y, w: t, h: r.h };
  }

  /**
   * What of the single selected part is under the pointer: a size handle (corner or edge), the
   * gap between two of its children, the strip inside an edge (padding) or outside it (margin).
   */
  function zoneAt(loc) {
    const els = selection();
    const frame = selFrame();
    if (els.length !== 1 || !frame || text) return null;
    const el = els[0];
    const p = board.pointIn(frame, loc);
    const slack = 10 / state.zoom;
    if (p.fx < -slack || p.fy < -slack || p.fx > frame.width + slack || p.fy > frame.height + slack) return null;
    const b = board.topBox(frame, board.layerBox(frame, el));
    const { ox, oy } = loc;
    const near = (x, y) => Math.abs(ox - x) <= HANDLE_REACH && Math.abs(oy - y) <= HANDLE_REACH;
    const movable = !!partParent(el);
    const x1 = b.x + b.w, y1 = b.y + b.h, xm = b.x + b.w / 2, ym = b.y + b.h / 2;
    if (movable && near(b.x, b.y)) return { kind: 'size', edge: 'nw', el };
    if (movable && near(x1, b.y)) return { kind: 'size', edge: 'ne', el };
    if (movable && near(b.x, y1)) return { kind: 'size', edge: 'sw', el };
    if (movable && near(x1, y1)) return { kind: 'size', edge: 'se', el };
    if (movable && b.w >= 28) {
      if (near(xm, b.y)) return { kind: 'size', edge: 'n', el };
      if (near(xm, y1)) return { kind: 'size', edge: 's', el };
    }
    if (movable && b.h >= 28) {
      if (near(b.x, ym)) return { kind: 'size', edge: 'w', el };
      if (near(x1, ym)) return { kind: 'size', edge: 'e', el };
    }
    const inX = ox >= b.x && ox <= x1, inY = oy >= b.y && oy <= y1;
    if (partChildren(el).length) {
      for (const zone of gapZones(frame, el)) {
        const g = board.topBox(frame, board.scaleBox(zone.box));
        const thick = zone.axis === 'y' ? g.h : g.w;
        if (thick >= 3 && ox >= g.x && ox <= g.x + g.w && oy >= g.y && oy <= g.y + g.h) return { ...zone, el };
      }
      if (b.w >= 40 && b.h >= 40 && inX && inY) {
        if (oy - b.y <= STRIP) return { kind: 'pad', side: 'top', el };
        if (y1 - oy <= STRIP) return { kind: 'pad', side: 'bottom', el };
        if (ox - b.x <= STRIP) return { kind: 'pad', side: 'left', el };
        if (x1 - ox <= STRIP) return { kind: 'pad', side: 'right', el };
      }
    }
    if (movable) {
      if (inX && oy < b.y && b.y - oy <= STRIP + 1) return { kind: 'margin', side: 'top', el };
      if (inX && oy > y1 && oy - y1 <= STRIP + 1) return { kind: 'margin', side: 'bottom', el };
      if (inY && ox < b.x && b.x - ox <= STRIP + 1) return { kind: 'margin', side: 'left', el };
      if (inY && ox > x1 && ox - x1 <= STRIP + 1) return { kind: 'margin', side: 'right', el };
    }
    return null;
  }

  function cursorFor(zone) {
    if (!zone) return '';
    if (zone.kind === 'size') {
      return { n: 'ns-resize', s: 'ns-resize', e: 'ew-resize', w: 'ew-resize', nw: 'nwse-resize', se: 'nwse-resize', ne: 'nesw-resize', sw: 'nesw-resize' }[zone.edge];
    }
    if (zone.kind === 'gap') return zone.axis === 'y' ? 'row-resize' : 'col-resize';
    return zone.side === 'top' || zone.side === 'bottom' ? 'row-resize' : 'col-resize';
  }

  // ─── inline styles during a pull ──────────────────────────────────────────

  function snapshot(el, props) {
    const out = {};
    for (const p of props) out[p] = el.style.getPropertyValue(p);
    return out;
  }

  function applyProps(el, props) {
    for (const [p, v] of Object.entries(props)) {
      if (v === '' || v == null) el.style.removeProperty(p); else el.style.setProperty(p, v);
    }
  }

  /** set_style Ops for every property whose value differs from what the element had. */
  function styleOps(el, saved, props) {
    const ops = [];
    for (const [prop, value] of Object.entries(props)) {
      if ((saved[prop] || '') === (value || '')) continue;
      ops.push({ op: "set_style", part: partId(el), prop, value: value || '' });
    }
    return ops;
  }

  // ─── size: pulling a handle through the natural choices ───────────────────

  /**
   * The sizes a part can take along one dimension, each measured on the live page: fitting its
   * content, filling the space, the fractions of its container, and the project's named sizes.
   */
  function sizeChoices(frame, el, dim) {
    const parent = el.parentElement;
    const pcs = parent ? styleOf(frame, parent) : null;
    const mainAxis = !!pcs && pcs.display.includes('flex') && ((dim === 'width') === !pcs.flexDirection.startsWith('column'));
    const rigid = mainAxis ? { flex: '0 0 auto' } : {};
    const list = [
      { label: 'Fit', props: { [dim]: 'fit-content', ...rigid } },
      mainAxis ? { label: 'Fill', props: { [dim]: '', flex: '1 1 0%' } } : { label: 'Fill', props: { [dim]: '100%' } },
    ];
    if (dim === 'width' && !mainAxis) for (const [label, value] of FRACTIONS) list.push({ label, props: { width: value } });
    for (const s of stepsFor(frame).dim) list.push({ label: s.label, props: { [dim]: s.css, ...rigid } });
    const saved = snapshot(el, ['width', 'height', 'flex']);
    const seen = [];
    const out = [];
    for (const c of list) {
      applyProps(el, c.props);
      c.px = el.getBoundingClientRect()[dim];
      applyProps(el, saved);
      if (seen.some((v) => Math.abs(v - c.px) < 0.5)) continue;   // two names for one size: keep the first
      seen.push(c.px);
      out.push(c);
    }
    return { choices: out, rigid };
  }

  function startSize(zone, e) {
    const frame = selFrame();
    const el = zone.el;
    const r = frame.rect(el);
    const edge = zone.edge;
    const replaced = REPLACED_TAGS.has(el.localName);
    const axes = {};
    if (/[ew]/.test(edge)) axes.width = { ...sizeChoices(frame, el, 'width'), start: r.w, sign: edge.includes('w') ? -1 : 1, pick: null };
    // a picture pulled by a corner keeps its shape: only its width is chosen
    if (/[ns]/.test(edge) && !(replaced && axes.width)) axes.height = { ...sizeChoices(frame, el, 'height'), start: r.h, sign: edge.includes('n') ? -1 : 1, pick: null };
    begin({ kind: 'size', frame, el, axes, replaced, x: e.clientX, y: e.clientY, saved: snapshot(el, ['width', 'height', 'flex']) });
    updateSize(e);
  }

  function updateSize(e) {
    const g = gesture;
    if (!g.el.isConnected) { cancelGesture(); return; }
    const z = state.zoom;
    const props = {};
    for (const [dim, axis] of Object.entries(g.axes)) {
      const delta = (dim === 'width' ? e.clientX - g.x : e.clientY - g.y) / z;
      const want = Math.max(1, axis.start + axis.sign * delta);
      if (e.altKey) {
        const n = Math.round(want);
        axis.pick = { label: `${n} px`, props: { [dim]: `${n}px`, ...axis.rigid } };
      } else {
        axis.pick = axis.choices.reduce((best, c) => (Math.abs(c.px - want) < Math.abs(best.px - want) ? c : best));
      }
      Object.assign(props, axis.pick.props);
    }
    if (g.replaced && g.axes.width && !g.axes.height) props.height = 'auto';
    g.props = props;
    applyProps(g.el, g.saved);
    applyProps(g.el, props);
  }

  function finishSize() {
    const g = gesture;
    applyProps(g.el, g.saved);
    const ops = g.el.isConnected && g.props ? styleOps(g.el, g.saved, g.props) : [];
    const dims = Object.entries(g.axes);
    const label = dims.map(([, a]) => (a.pick ? a.pick.label : '')).filter(Boolean).join(' by ');
    end();
    commit(g.frame, ops, { thing: dims.length > 1 ? 'size' : dims[0][0], label });
  }

  // ─── space: pulling padding, margin and gap through the spacing steps ─────

  const SPACE_WORDS_BY_KIND = { pad: 'Space inside', margin: 'Space around', gap: 'Space between' };

  function spaceProps(zone, every) {
    if (zone.kind === 'gap') return [zone.axis === 'y' ? 'row-gap' : 'column-gap'];
    const base = zone.kind === 'pad' ? 'padding' : 'margin';
    return every ? ['top', 'right', 'bottom', 'left'].map((s) => `${base}-${s}`) : [`${base}-${zone.side}`];
  }

  function startSpace(zone, e) {
    const frame = selFrame();
    const el = zone.el;
    const prop = spaceProps(zone, false)[0];
    const start = px(styleOf(frame, el).getPropertyValue(prop));
    const all = spaceProps(zone, true);
    begin({ kind: 'space', frame, el, zone, start, ladder: spaceLadder(frame), saved: snapshot(el, all), x: e.clientX, y: e.clientY });
    updateSpace(e);
  }

  function updateSpace(e) {
    const g = gesture;
    if (!g.el.isConnected) { cancelGesture(); return; }
    const dx = (e.clientX - g.x) / state.zoom, dy = (e.clientY - g.y) / state.zoom;
    const zone = g.zone;
    // pulling an inner strip inwards, an outer strip outwards, or a gap along its axis, adds space
    let delta;
    if (zone.kind === 'gap') delta = zone.axis === 'y' ? dy : dx;
    else {
      const inward = { top: dy, bottom: -dy, left: dx, right: -dx }[zone.side];
      delta = zone.kind === 'pad' ? inward : -inward;
    }
    const want = Math.max(0, g.start + delta);
    g.pick = e.altKey
      ? { label: `${Math.round(want)} px`, css: `${Math.round(want)}px`, px: Math.round(want) }
      : nearest(g.ladder, want);
    g.every = e.shiftKey && zone.kind !== 'gap';
    g.props = Object.fromEntries(spaceProps(zone, g.every).map((p) => [p, g.pick.css]));
    applyProps(g.el, g.saved);
    applyProps(g.el, g.props);
  }

  function finishSpace() {
    const g = gesture;
    applyProps(g.el, g.saved);
    const unchanged = !g.every && g.pick && Math.abs(g.pick.px - g.start) < 0.5;
    const ops = g.el.isConnected && g.props && !unchanged ? styleOps(g.el, g.saved, g.props) : [];
    end();
    commit(g.frame, ops, { label: g.pick ? g.pick.label : '' });
  }

  // ─── moving parts ─────────────────────────────────────────────────────────

  function startMove(frame, els, loc) {
    const movable = els.filter((el) => partParent(el));
    if (!movable.length) return false;
    const first = board.topBox(frame, board.layerBox(frame, movable[0]));
    begin({ kind: 'move', frame, els: movable, tags: movable.map((el) => el.localName), drop: null, other: false, grab: { x: loc.ox - first.x, y: loc.oy - first.y } });
    board.setCursor('grabbing');
    return true;
  }

  function updateMove(loc) {
    const g = gesture;
    if (g.els.some((el) => !el.isConnected)) { cancelGesture(); return; }
    g.other = !!loc.frame && loc.frame !== g.frame;
    const p = board.pointIn(g.frame, loc);
    g.drop = g.other ? null : dropAt(g.frame, p.fx, p.fy, g.els, g.tags);
  }

  function finishMove() {
    const g = gesture;
    const drop = g.drop;
    end();
    board.setCursor('');
    if (!drop || drop.stays || !drop.container.isConnected) return;
    const into = partId(drop.container);
    const before = partId(drop.ref) || undefined;
    const els = g.els.filter((el) => el.isConnected);
    const ops = els.map((el) => ({ op: "move", part: partId(el), into, before }));
    // the readout's words were worked out from where things are drawn: the sentence keeps them
    commit(g.frame, ops, { whole: `Moved ${names(els)} ${drop.words}` });
  }

  /** A drag near the top or bottom of a screen scrolls it, so a part can travel a long page. */
  function autoScroll(frame, loc) {
    if (!frame.ready) return;
    const p = board.pointIn(frame, loc);
    if (p.fx < 0 || p.fx > frame.width) return;
    const edge = AUTOSCROLL_EDGE / state.zoom;
    const root = frame.doc.scrollingElement || frame.doc.documentElement;
    if (p.fy < edge && p.fy > -edge) root.scrollTop -= AUTOSCROLL_STEP;
    else if (p.fy > frame.height - edge && p.fy < frame.height + edge) root.scrollTop += AUTOSCROLL_STEP;
  }

  // ─── marquee ──────────────────────────────────────────────────────────────

  function startMarquee(press) {
    begin({ kind: 'marquee', x0: press.loc.ox, y0: press.loc.oy, x1: press.loc.ox, y1: press.loc.oy, add: press.shift });
  }

  function finishMarquee() {
    const g = gesture;
    end();
    const box = { x: Math.min(g.x0, g.x1), y: Math.min(g.y0, g.y1), w: Math.abs(g.x1 - g.x0), h: Math.abs(g.y1 - g.y0) };
    // the screen the marquee covers most is the one it selects in
    let frame = null, most = 0;
    for (const f of board.frames.values()) {
      const o = board.originOf(f);
      const w = Math.min(box.x + box.w, o.x + f.width * state.zoom) - Math.max(box.x, o.x);
      const hgt = Math.min(box.y + box.h, o.y + f.height * state.zoom) - Math.max(box.y, o.y);
      if (w > 0 && hgt > 0 && w * hgt > most) { most = w * hgt; frame = f; }
    }
    if (!frame || !frame.ready) { if (!g.add) clearSelection(); return; }
    const o = board.originOf(frame);
    const z = state.zoom;
    const m = { x: (box.x - o.x) / z, y: (box.y - o.y) / z, w: box.w / z, h: box.h / z };
    const inside = [...frame.doc.querySelectorAll('[data-cx]')].filter((el) => {
      const r = frame.rect(el);
      return (r.w > 0 || r.h > 0) && r.x >= m.x && r.y >= m.y && r.x + r.w <= m.x + m.w && r.y + r.h <= m.y + m.h;
    });
    const outer = inside.filter((el) => !inside.some((other) => other !== el && other.contains(el)));
    if (!outer.length) { if (!g.add) clearSelection(); return; }
    if (g.add && sel.screenId === frame.id) {
      const more = outer.filter((el) => !isSelected(el));
      if (more.length) select(frame, more, { add: true });
    } else select(frame, outer);
  }

  // ─── rewriting text in place ──────────────────────────────────────────────

  function textTarget(frame, el) {
    if (!el || WORDLESS_TAGS.has(el.localName) || el.closest('svg')) return null;
    return el.children.length ? null : el;
  }

  /**
   * Only this one element becomes editable. The keyboard is the screen's while it is: the board
   * leaves the focus there and places the caret itself from the shield's pointer events.
   */
  function startText(frame, el) {
    select(frame, [el]);
    const onKey = (e) => {
      if (e.key === 'Enter' && !e.shiftKey) { e.preventDefault(); commitText(); }
      else if (e.key === 'Escape') { e.preventDefault(); cancelText(); }
      else if ((e.metaKey || e.ctrlKey) && ['b', 'i', 'u'].includes(e.key.toLowerCase())) e.preventDefault();
    };
    const onPaste = (e) => {
      // pasted text arrives as words only, whatever it was copied from
      e.preventDefault();
      const words = e.clipboardData ? e.clipboardData.getData('text/plain') : '';
      frame.doc.execCommand('insertText', false, words.replace(/\s*\n\s*/g, ' '));
    };
    text = {
      frame, el, id: partId(el), before: el.textContent,
      attrs: { contenteditable: el.getAttribute('contenteditable'), spellcheck: el.getAttribute('spellcheck') },
      onKey, onPaste,
    };
    el.setAttribute('contenteditable', 'plaintext-only');
    if (el.contentEditable !== 'plaintext-only') el.setAttribute('contenteditable', 'true');
    el.setAttribute('spellcheck', 'false');
    el.addEventListener('keydown', onKey);
    el.addEventListener('paste', onPaste);
    board.holdFocus = true;
    board.beginGesture();
    board.setCursor('text');
    focusText();
    const range = frame.doc.createRange();
    range.selectNodeContents(el);
    const s = frame.win.getSelection();
    s.removeAllRanges();
    s.addRange(range);
    renderPanel();
  }

  function focusText() {
    if (!text) return;
    try { text.frame.win.focus(); text.el.focus({ preventScroll: true }); } catch { /* the frame is being replaced */ }
  }

  function stopText() {
    const t = text;
    text = null;
    if (gesture && gesture.kind === 'caret') gesture = null;
    t.el.removeEventListener('keydown', t.onKey);
    t.el.removeEventListener('paste', t.onPaste);
    for (const [name, value] of Object.entries(t.attrs)) {
      if (value == null) t.el.removeAttribute(name); else t.el.setAttribute(name, value);
    }
    try { t.frame.win.getSelection().removeAllRanges(); } catch { /* nothing selected */ }
    board.holdFocus = false;
    board.setCursor('');
    board.viewport.focus({ preventScroll: true });
    return t;
  }

  function commitText() {
    if (!text) return;
    const now = String(text.el.innerText == null ? text.el.textContent : text.el.innerText).replace(/ /g, ' ').replace(/\s*\n\s*/g, ' ').replace(/\n+$/, '');
    const t = stopText();
    // back to the stored words first: the Op below writes the new ones and remembers the old
    t.el.textContent = t.before;
    board.endGesture();
    if (t.el.isConnected && now !== t.before) commit(t.frame, [{ op: "set_text", part: t.id, text: now }]);
    renderPanel();
  }

  function cancelText() {
    if (!text) return;
    const t = stopText();
    t.el.textContent = t.before;
    board.endGesture();
    renderPanel();
  }

  function insideText(loc) {
    if (!text || loc.frame !== text.frame) return false;
    const r = text.frame.rect(text.el);
    return loc.fx >= r.x - 2 && loc.fx <= r.x + r.w + 2 && loc.fy >= r.y - 2 && loc.fy <= r.y + r.h + 2;
  }

  function caretAt(frame, fx, fy) {
    const d = frame.doc;
    if (d.caretPositionFromPoint) {
      const p = d.caretPositionFromPoint(fx, fy);
      return p && p.offsetNode ? { node: p.offsetNode, offset: p.offset } : null;
    }
    if (d.caretRangeFromPoint) {
      const r = d.caretRangeFromPoint(fx, fy);
      return r ? { node: r.startContainer, offset: r.startOffset } : null;
    }
    return null;
  }

  /** A press inside the text being rewritten puts the caret there; a drag selects. */
  function pressInText(e, loc) {
    const at = caretAt(text.frame, loc.fx, loc.fy);
    const s = text.frame.win.getSelection();
    focusText();
    if (!at || !text.el.contains(at.node)) return;
    if (e.shiftKey && s.anchorNode) s.setBaseAndExtent(s.anchorNode, s.anchorOffset, at.node, at.offset);
    else s.collapse(at.node, at.offset);
    gesture = { kind: 'caret', anchor: e.shiftKey && s.anchorNode ? { node: s.anchorNode, offset: s.anchorOffset } : at };
  }

  function dragInText(loc) {
    const p = board.pointIn(text.frame, loc);
    const at = caretAt(text.frame, p.fx, p.fy);
    if (!at || !text.el.contains(at.node)) return;
    text.frame.win.getSelection().setBaseAndExtent(gesture.anchor.node, gesture.anchor.offset, at.node, at.offset);
  }

  // ─── actions on the selection ─────────────────────────────────────────────

  function removeSelection() {
    const frame = selFrame();
    const els = selectionRoots().filter((el) => partParent(el));
    if (!frame || !els.length) return;
    const up = partParent(els[0]);
    const ops = els.map((el) => ({ op: "remove", part: partId(el) }));
    const done = commit(frame, ops);
    if (up && up.isConnected) select(frame, [up]); else clearSelection();
    return done;
  }

  function duplicateSelection() {
    const frame = selFrame();
    const els = selectionRoots().filter((el) => partParent(el));
    if (!frame || !els.length) return;
    return commitAndSelect(frame, els.map((el) => ({ op: "duplicate", part: partId(el) })));
  }

  /** Put the selected siblings into one new box laid out as a row or a stack. */
  function wrapSelection(direction) {
    const frame = selFrame();
    const els = selectionRoots();
    if (!frame || !els.length) return;
    const parent = els[0].parentElement;
    if (!partId(parent) || els.some((el) => el.parentElement !== parent)) {
      hint = { text: 'Pick parts that sit side by side to wrap them', loc: lastLoc };
      board.requestDraw();
      return;
    }
    const ladder = stepsFor(frame).space;
    const gap = (ladder.find((s) => s.label === 'Regular') || ladder[Math.floor(ladder.length / 2)]).css;
    let after = nextPartSibling(els[els.length - 1]);
    while (after && els.includes(after)) after = nextPartSibling(after);
    const html = `<div style="display:flex;flex-direction:${direction};gap:${gap}">${els.map((el) => el.outerHTML).join('')}</div>`;
    const whole = `Wrapped ${names(els)} in a ${direction === 'row' ? 'row' : 'stack'}`;
    const ops = [
      ...els.map((el) => ({ op: "remove", part: partId(el) })),
      { op: "insert", into: partId(parent), before: partId(after) || undefined, html },
    ];
    return commitAndSelect(frame, ops, { whole });
  }

  /** Set one style on every selected part. `words`: {label, thing} for the sentence. */
  function applyStyle(prop, value, words) {
    return applyProps2({ [prop]: value }, words);
  }

  /** Set several styles at once on every selected part, as one step. */
  function applyProps2(props, words) {
    const frame = selFrame();
    const els = selection();
    if (!frame || !els.length) return Promise.resolve(null);
    if (text) commitText();
    const ops = [];
    for (const el of els) {
      for (const [prop, value] of Object.entries(props)) {
        if (el.style.getPropertyValue(prop) === (value == null ? '' : String(value))) continue;
        ops.push({ op: "set_style", part: partId(el), prop, value: value == null ? '' : String(value) });
      }
    }
    return commit(frame, ops, words);
  }

  /**
   * One of the project's tokens, picked in the pane's "From the project", set on every selected
   * part. The token's kind says which style it is: a colour goes where the style box's colour
   * row points (fill, text or line), a space is the space between the parts of a row, stack or
   * grid and the space inside anything else, a radius is the corners, a size is the text's size
   * or (a named width) the part's width, a font is the typeface, a shadow the shadow.
   */
  function applyToken(token) {
    const frame = selFrame();
    const els = selection();
    const value = String(token && token.value != null ? token.value : '').trim();
    if (!frame || !els.length || !value) return Promise.resolve(null);
    const name = String(token.name || '');
    const css = tokenCss(frame, { name, value });
    const label = name ? tidyName(name) : value;
    const set = (props, thing) => applyProps2(props, { thing: thing || thingOf(Object.keys(props)[0]), label });
    switch (String(token.kind || '')) {
      case 'color': {
        const prop = { fill: 'background-color', text: 'color', line: 'border-color' }[colorTarget];
        const props = { [prop]: css };
        if (colorTarget === 'line') {
          const cs = styleOf(frame, els[0]);
          if (px(cs.borderTopWidth) === 0 || cs.borderTopStyle === 'none') Object.assign(props, { 'border-style': 'solid', 'border-width': '1px' });
        }
        return set(props, thingOf(prop));
      }
      case 'space': {
        const cs = styleOf(frame, els[0]);
        const laidOut = (cs.display.includes('flex') || cs.display.includes('grid')) && partChildren(els[0]).length > 1;
        return set(laidOut ? { gap: css } : { padding: css });
      }
      case 'radius':
        return set({ 'border-radius': css });
      case 'size': {
        const n = pxOf(value);
        const dimension = !TYPE_HINT.test(name) && (DIM_HINT.test(name) || (Number.isFinite(n) && n > 72));
        return set(dimension ? { width: css } : { 'font-size': css });
      }
      case 'font':
        return set(Number.isFinite(pxOf(value)) ? { 'font-size': css } : { 'font-family': css }, Number.isFinite(pxOf(value)) ? '' : 'typeface');
      case 'shadow':
        return set({ 'box-shadow': css }, 'shadow');
      default:
        board.say('That style has no place on a part');
        return Promise.resolve(null);
    }
  }

  /**
   * Move one part into another, before one of its children (at the end without `before`): what a
   * drag in the pane's outline asks for. The same rules as a drag on the screen: the place must be
   * able to hold parts of this kind, and a part never goes inside itself.
   */
  function movePart(part, into, before, screenId) {
    const frame = [board.frames.get(screenId), selFrame(), board.frames.get(state.currentScreen), ...board.frames.values()]
      .find((f) => f && f.ready && f.part(part) && f.part(into));
    if (!frame) return Promise.resolve(null);
    if (text) commitText();
    cancelGesture();
    const el = frame.part(part);
    const container = frame.part(into);
    const ref = before ? frame.part(before) : null;
    if (!el || !container || !partParent(el) || el === container || el.contains(container)) return Promise.resolve(null);
    if ((before && (!ref || ref.parentElement !== container)) || ref === el) return Promise.resolve(null);
    if (!canHold(frame, container) || !accepts(container, [el.localName])) {
      board.notify(`${nameOf(container)} cannot hold ${nameOf(el)}. Drop it beside another part instead.`, 'Not moved');
      return Promise.resolve(null);
    }
    if (staysPut(container, ref, [el])) return Promise.resolve(null);
    const done = commit(frame, [{ op: "move", part, into, before: ref ? before : undefined }]);
    select(frame, [el]);
    return done;
  }

  /** Move the selected part one place among its siblings; `earlier` is up or left on the page. */
  function reorder(earlier) {
    const frame = selFrame();
    const els = selectionRoots();
    if (!frame || els.length !== 1 || !partParent(els[0])) return;
    const el = els[0];
    const parent = el.parentElement;
    if (!partId(parent)) return;
    const kids = flowChildren(frame, parent);
    const at = kids.indexOf(el);
    if (at < 0 || kids.length < 2) return;
    // which DOM neighbour is the visual "earlier" one depends on the direction the layout runs
    const other = kids[at === 0 ? 1 : at - 1];
    const a = frame.rect(el), b = frame.rect(other);
    const column = flowOf(frame, parent, kids) === 'column';
    const otherIsEarlier = column ? b.y < a.y : (Math.abs(b.y - a.y) > Math.min(a.h, b.h) / 2 ? b.y < a.y : b.x < a.x);
    const domEarlier = (at === 0) !== otherIsEarlier;     // true: lower DOM index is visually earlier
    const towardStart = earlier === domEarlier;
    const target = towardStart ? kids[at - 1] : kids[at + 1];
    if (!target) return;
    const before = towardStart ? target : kids[at + 2] || nextPartSibling(target);
    return commit(frame, [{ op: "move", part: partId(el), into: partId(parent), before: partId(before && before !== el ? before : null) || undefined }]);
  }

  /** Arrow keys step the space before a part through the spacing steps. */
  function nudge(key) {
    const frame = selFrame();
    const els = selectionRoots().filter((el) => partParent(el));
    if (!frame || !els.length) return;
    const prop = key === 'ArrowUp' || key === 'ArrowDown' ? 'margin-top' : 'margin-left';
    const more = key === 'ArrowDown' || key === 'ArrowRight';
    const ladder = spaceLadder(frame);
    const ops = [];
    let label = '';
    for (const el of els) {
      const now = px(styleOf(frame, el).getPropertyValue(prop));
      const at = ladder.indexOf(nearest(ladder, now));
      const next = ladder[clamp(at + (more ? 1 : -1), 0, ladder.length - 1)];
      if (Math.abs(next.px - now) < 0.5) continue;
      label = next.label;
      ops.push({ op: "set_style", part: partId(el), prop, value: next.css });
    }
    if (!ops.length) {
      hint = { text: more ? 'That is the widest step' : 'No space left to take away', loc: lastLoc };
      board.requestDraw();
      return;
    }
    return commit(frame, ops, { label });
  }

  // ─── new things: a part from the pane, a picture file ─────────────────────

  /** One root element for what is inserted, so that it is one part with one id. */
  function singleRoot(html) {
    const holder = document.createElement('template');
    holder.innerHTML = String(html).trim();
    const els = holder.content.children;
    const loose = [...holder.content.childNodes].some((n) => n.nodeType === 3 && n.nodeValue.trim());
    if (els.length === 1 && !loose) return { html: els[0].outerHTML, tag: els[0].localName };
    return { html: `<div>${holder.innerHTML}</div>`, tag: 'div' };
  }

  function insertAt(frame, drop, html, label) {
    if (!drop || !drop.container.isConnected) return Promise.resolve(null);
    const op = { op: "insert", into: partId(drop.container), before: partId(drop.ref) || undefined, html };
    return commitAndSelect(frame, [op], { whole: `Added ${label || 'a part'} ${drop.words}` });
  }

  /** The pane sent one of the project's parts: it follows the pointer until it is dropped. */
  function placePart(part) {
    if (text) commitText();
    cancelGesture();
    placing = { name: part.name, ...singleRoot(part.html), drop: null };
    board.setCursor('copy');
    hint = null;
    board.requestDraw();
  }

  function updatePlacing(loc) {
    placing.loc = loc;
    placing.drop = loc.frame ? dropAt(loc.frame, loc.fx, loc.fy, [], [placing.tag]) : null;
    board.requestDraw();
  }

  function dropPlacing(loc) {
    updatePlacing(loc);
    const p = placing;
    if (!p.drop) return;                        // not over a place to land: keep carrying it
    placing = null;
    board.setCursor('');
    insertAt(p.drop.frame, p.drop, p.html, p.name);
  }

  function stopPlacing() {
    placing = null;
    board.setCursor('');
    board.requestDraw();
  }

  const hasFiles = (e) => !!e.dataTransfer && [...e.dataTransfer.types].includes('Files');

  function readAsDataUrl(file) {
    return new Promise((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(String(reader.result));
      reader.onerror = () => reject(reader.error || new Error('The file could not be read.'));
      reader.readAsDataURL(file);
    });
  }

  function escapeAttr(s) {
    return String(s).replace(/&/g, '&amp;').replace(/"/g, '&quot;').replace(/</g, '&lt;');
  }

  /** Picture files let go on a screen become <img> parts holding the picture as a data URL. */
  async function dropFiles(files, target) {
    const pictures = files.filter((f) => f.type.startsWith('image/'));
    if (!pictures.length) { board.notify('Only pictures can be dropped on a screen.', 'Drop'); return; }
    const frame = target.frame;
    let urls;
    try { urls = await Promise.all(pictures.map(readAsDataUrl)); } catch (err) { board.notify(String(err.message || err), 'Drop'); return; }
    if (target.replace) {
      if (!target.replace.isConnected) return;
      commit(frame, [{ op: "set_attr", part: partId(target.replace), name: 'src', value: urls[0] }]);
      return;
    }
    const drop = target.drop;
    if (!drop || !drop.container.isConnected) return;
    const ops = urls.map((url, i) => ({
      op: "insert",
      into: partId(drop.container),
      before: partId(drop.ref && drop.ref.isConnected ? drop.ref : null) || undefined,
      html: `<img src="${url}" alt="${escapeAttr(pictures[i].name.replace(/\.[^.]+$/, ''))}" style="max-width:100%">`,
    }));
    commitAndSelect(frame, ops, { whole: `Added ${pictures.length === 1 ? 'a picture' : `${pictures.length} pictures`} ${drop.words}` });
  }

  // ─── gestures: begin, end, cancel ─────────────────────────────────────────

  function begin(g) {
    gesture = g;
    hover = null;
    hoverZone = null;
    hint = null;
    board.beginGesture();
    if (panel) panel.hidden = true;
    if (crumbs) crumbs.hidden = true;
  }

  function end() {
    gesture = null;
    board.endGesture();
    renderPanel();
  }

  /** Drop the gesture and leave the page as it was before it began. */
  function cancelGesture() {
    const g = gesture;
    if (!g) return false;
    if (g.kind === 'press' || g.kind === 'caret') { gesture = null; return g.kind === 'press'; }
    if ((g.kind === 'size' || g.kind === 'space') && g.el.isConnected) applyProps(g.el, g.saved);
    end();
    board.setCursor('');
    return true;
  }

  // ─── the mode's handler ───────────────────────────────────────────────────

  function onPointerDown(e, loc) {
    lastLoc = loc;
    hint = null;
    if (placing) { gesture = { kind: 'press', placing: true, x: e.clientX, y: e.clientY, loc }; return; }
    if (text) {
      if (insideText(loc)) { pressInText(e, loc); return; }
      commitText();
    }
    const zone = zoneAt(loc);
    gesture = { kind: 'press', zone, hit: board.pick(loc), x: e.clientX, y: e.clientY, loc, shift: e.shiftKey };
  }

  /** A press that has moved far enough becomes the drag its starting point stands for. */
  function promote(e, loc) {
    const g = gesture;
    gesture = null;
    if (g.placing) { gesture = g; return; }
    if (g.zone) {
      if (g.zone.kind === 'size') startSize(g.zone, e); else startSpace(g.zone, e);
      return;
    }
    if (!g.hit || g.shift) { startMarquee(g); return; }
    const { frame, el } = g.hit;
    if (insideSelection(frame, el)) {
      if (!startMove(frame, selectionRoots(), g.loc)) startMarquee(g);
      return;
    }
    // A press on a container's own ground draws a marquee over what is in it; a press on a
    // single thing takes that thing along.
    if (partChildren(el).length || !partParent(el)) { startMarquee(g); return; }
    select(frame, [el]);
    if (!startMove(frame, [el], g.loc)) startMarquee(g);
  }

  function onPointerMove(e, loc) {
    lastLoc = loc;
    const g = gesture;
    if (!g) {
      if (placing) { updatePlacing(loc); return; }
      if (text) { board.setCursor(insideText(loc) ? 'text' : ''); return; }
      hoverZone = zoneAt(loc);
      const hit = hoverZone ? null : board.pick(loc);
      hover = hit && !(hit.frame.id === sel.screenId && isSelected(hit.el)) ? hit : null;
      board.setCursor(cursorFor(hoverZone));
      board.requestDraw();
      return;
    }
    if (g.kind === 'press') {
      if (Math.hypot(e.clientX - g.x, e.clientY - g.y) < SLOP) return;
      promote(e, loc);
      if (!gesture || gesture.kind === 'press') return;
    }
    switch (gesture.kind) {
      case 'move': updateMove(loc); break;
      case 'marquee': gesture.x1 = loc.ox; gesture.y1 = loc.oy; break;
      case 'size': updateSize(e); break;
      case 'space': updateSpace(e); break;
      case 'caret': dragInText(loc); break;
      default: break;
    }
  }

  function click(g, e, loc) {
    if (g.placing) { dropPlacing(loc); return; }
    const hit = g.hit;
    if (!hit) { if (!e.shiftKey) clearSelection(); return; }
    if (e.shiftKey) { select(hit.frame, [hit.el], { add: sel.screenId === hit.frame.id }); return; }
    select(hit.frame, [hit.el]);
  }

  function onPointerUp(e, loc) {
    lastLoc = loc;
    const g = gesture;
    if (!g) return;
    switch (g.kind) {
      case 'press': gesture = null; click(g, e, loc); break;
      case 'move': updateMove(loc); if (gesture === g) finishMove(); break;
      case 'marquee': g.x1 = loc.ox; g.y1 = loc.oy; finishMarquee(); break;
      case 'size': finishSize(); break;
      case 'space': finishSpace(); break;
      case 'caret': gesture = null; focusText(); break;
      default: gesture = null;
    }
    board.requestDraw();
  }

  function onDoubleClick(e, loc) {
    if (text) {
      if (insideText(loc)) {
        const s = text.frame.win.getSelection();
        if (s.modify) { s.modify('move', 'backward', 'word'); s.modify('extend', 'forward', 'word'); }
        focusText();
      }
      return;
    }
    const hit = board.pick(loc);
    if (!hit) return;
    const target = textTarget(hit.frame, hit.el);
    if (target) { startText(hit.frame, target); return; }
    hint = {
      text: hit.el.children.length ? 'Double-click one piece of text to rewrite it' : 'This part holds no text to rewrite',
      loc,
    };
    board.requestDraw();
  }

  function onKey(e) {
    if (text) return false;
    const mod = e.metaKey || e.ctrlKey;
    const key = e.key.length === 1 ? e.key.toLowerCase() : e.key;
    if (key === 'Escape') {
      if (cancelGesture()) return true;
      if (placing) { stopPlacing(); return true; }
      if (hint) { hint = null; board.requestDraw(); }
      return selectParent();
    }
    if (gesture) return false;
    if (key === 'Delete' || key === 'Backspace') { removeSelection(); return true; }
    if (mod && key === 'd') { duplicateSelection(); return true; }
    if (mod && key === 'g') { wrapSelection(e.shiftKey ? 'row' : 'column'); return true; }
    if (key === 'Enter' && !mod) {
      const els = selection();
      if (els.length !== 1) return false;
      const target = textTarget(selFrame(), els[0]);
      if (target) startText(selFrame(), target);
      else { const kid = partChildren(els[0])[0]; if (kid) select(selFrame(), [kid]); }
      return true;
    }
    if (key === 'Tab' && !mod) {
      const els = selection();
      if (els.length !== 1) return false;
      const next = e.shiftKey ? prevPartSibling(els[0]) : nextPartSibling(els[0]);
      if (next) select(selFrame(), [next]);
      return true;
    }
    if (key.startsWith('Arrow') && sel.ids.length) {
      if (mod) reorder(key === 'ArrowUp' || key === 'ArrowLeft'); else nudge(key);
      return true;
    }
    return false;
  }

  function onDragOver(e, loc) {
    if (hasFiles(e)) {
      const replace = loc.frame ? pictureAt(loc.frame, loc.fx, loc.fy) : null;
      fileDrop = { loc, frame: loc.frame, replace, drop: replace || !loc.frame ? null : dropAt(loc.frame, loc.fx, loc.fy, [], ['img']) };
      board.requestDraw();
      return !!(fileDrop.replace || fileDrop.drop);
    }
    if (placing) { updatePlacing(loc); return !!placing.drop; }
    return false;
  }

  function onDrop(e, loc) {
    if (hasFiles(e)) {
      onDragOver(e, loc);
      const target = fileDrop;
      fileDrop = null;
      board.requestDraw();
      if (target && (target.replace || target.drop)) dropFiles([...e.dataTransfer.files], target);
      return;
    }
    if (placing) dropPlacing(loc);
  }

  // ─── the style box ────────────────────────────────────────────────────────

  function row(label, ...content) {
    return h('div', { class: 'row' }, h('span', { class: 'ap faint', text: label }), ...content);
  }

  /** A segment set: options are {label, on, title, pick()}. */
  function seg(name, options) {
    return h('div', { class: 'seg-set', role: 'group', 'aria-label': name },
      options.map((o) => h('button', {
        type: 'button', 'aria-pressed': o.on ? 'true' : 'false', title: o.title || null, disabled: o.disabled || null,
        onclick: () => o.pick(),
      }, o.label)));
  }

  function colorRows(frame, cs) {
    const steps = stepsFor(frame);
    const targets = { fill: ['background-color', cs.backgroundColor], text: ['color', cs.color], line: ['border-color', cs.borderTopColor] };
    const [prop, now] = targets[colorTarget];
    const pickTarget = (t) => () => { colorTarget = t; renderPanel(); };
    const paint = (sw) => () => {
      const props = { [prop]: sw.css };
      // a line colour shows only on a part that has a line
      if (colorTarget === 'line' && (px(cs.borderTopWidth) === 0 || cs.borderTopStyle === 'none')) Object.assign(props, { 'border-style': 'solid', 'border-width': '1px' });
      applyProps2(props, { thing: thingOf(prop), label: sw.label });
    };
    const none = () => applyProps2({ [prop]: colorTarget === 'text' ? '' : 'transparent' }, { thing: thingOf(prop), label: 'none' });
    return [
      row('Colour', seg('What the colour is for', [
        { label: 'Fill', on: colorTarget === 'fill', pick: pickTarget('fill') },
        { label: 'Text', on: colorTarget === 'text', pick: pickTarget('text') },
        { label: 'Line', on: colorTarget === 'line', pick: pickTarget('line') },
      ])),
      h('div', { class: 'swatches', role: 'group', 'aria-label': `${colorTarget} colour` },
        steps.colors.slice(0, 28).map((sw) => h('button', {
          type: 'button', class: 'cx-sw', title: sw.label, 'aria-label': sw.label,
          'aria-pressed': cssColor(sw.value) === now ? 'true' : 'false',
          style: { background: sw.value }, onclick: paint(sw),
        })),
        h('button', { type: 'button', class: 'cx-sw none', title: 'None', 'aria-label': 'No colour', 'aria-pressed': 'false', onclick: none })),
    ];
  }

  function layoutOf(cs) {
    if (cs.display.includes('grid')) return 'grid';
    if (cs.display.includes('flex')) return cs.flexDirection.startsWith('column') ? 'stack' : 'row';
    return 'block';
  }

  function alignRow(cs) {
    const layout = layoutOf(cs);
    const word = (v) => (/center/.test(v) ? 'center' : /end|right/.test(v) ? 'end' : 'start');
    let col, line, set;
    if (layout === 'row') {
      col = word(cs.justifyContent); line = word(cs.alignItems);
      set = (c, r) => ({ 'justify-content': flexWord(c), 'align-items': flexWord(r) });
    } else if (layout === 'stack') {
      col = word(cs.alignItems); line = word(cs.justifyContent);
      set = (c, r) => ({ 'align-items': flexWord(c), 'justify-content': flexWord(r) });
    } else if (layout === 'grid') {
      col = word(cs.justifyItems); line = word(cs.alignItems);
      set = (c, r) => ({ 'justify-items': c, 'align-items': r });
    } else {
      // plain flow has no vertical alignment to give: only the middle row of the pad is live
      col = word(cs.textAlign); line = 'center';
      set = (c) => ({ 'text-align': c });
    }
    const words = { start: ['left', 'top'], center: ['centre', 'middle'], end: ['right', 'bottom'] };
    const cells = [];
    for (const r of ['start', 'center', 'end']) {
      for (const c of ['start', 'center', 'end']) {
        const label = layout === 'block' ? words[c][0] : `${words[r][1]} ${words[c][0]}`;
        cells.push(h('button', {
          type: 'button', title: label, 'aria-label': `Align ${label}`,
          'aria-pressed': c === col && r === line ? 'true' : 'false',
          disabled: layout === 'block' && r !== 'center' ? true : null,
          onclick: () => applyProps2(set(c, r), { thing: 'alignment', label }),
        }));
      }
    }
    return row('Align', h('div', { class: 'cx-pad', role: 'group', 'aria-label': 'Alignment' }, cells));
  }

  const flexWord = (w) => (w === 'center' ? 'center' : `flex-${w}`);

  const FOCUSABLE = 'button:not(:disabled), input';

  function renderPanel() {
    // The box is drawn again after every change; a person working it with the keyboard keeps
    // their place (the same control, by its position).
    const held = panel && panel.contains(document.activeElement)
      ? [...panel.querySelectorAll(FOCUSABLE)].indexOf(document.activeElement) : -1;
    buildPanel();
    if (held >= 0 && panel) {
      const again = panel.querySelectorAll(FOCUSABLE)[held];
      if (again) again.focus({ preventScroll: true });
    }
  }

  function buildPanel() {
    if (panel) { panel.remove(); panel = null; }
    if (crumbs) { crumbs.remove(); crumbs = null; }
    const frame = selFrame();
    const els = selection();
    if (state.mode !== 'edit' || !frame || !els.length || text) return;
    const el = els[0];
    const cs = styleOf(frame, el);
    const steps = stepsFor(frame);
    const head = els.length === 1 ? `${nameOf(el)} · ${describe(el)}` : `${els.length} parts`;

    const fontPx = px(cs.fontSize);
    const typeRow = row('Size', seg('Text size', anchors(steps.type, ['Small', 'Regular', 'Large']).map((s) => ({
      label: s.label, on: Math.abs(s.px - fontPx) < 0.5,
      pick: () => applyProps2({ 'font-size': s.css }, { label: s.label }),
    }))));
    const weight = Number(cs.fontWeight) || 400;
    const nearestWeight = WEIGHTS.reduce((best, w) => (Math.abs(w[1] - weight) < Math.abs(best[1] - weight) ? w : best));
    const weightRow = row('Weight', seg('Text weight', WEIGHTS.map(([label, value]) => ({
      label, on: nearestWeight[1] === value,
      pick: () => applyProps2({ 'font-weight': String(value) }, { label }),
    }))));
    const radius = px(cs.borderTopLeftRadius);
    const r = frame.rect(el);
    const corner = radius < 0.5 ? 'Square' : radius >= Math.min(r.w, r.h) / 2 - 0.5 ? 'Round' : 'Soft';
    const cornerRow = row('Corners', seg('Corners', steps.corners.map((s) => ({
      label: s.label, on: corner === s.label,
      pick: () => applyProps2({ 'border-radius': s.css }, { label: s.label }),
    }))));
    const layout = layoutOf(cs);
    const kidCount = partChildren(el).length;
    const columns = clamp(Math.ceil(Math.sqrt(Math.max(kidCount, 1))), 2, 4);
    const layoutRow = row('Lay out', seg('Layout', [
      { label: 'Row', on: layout === 'row', pick: () => applyProps2({ display: 'flex', 'flex-direction': 'row' }, { thing: 'layout', label: 'a row' }) },
      { label: 'Stack', on: layout === 'stack', pick: () => applyProps2({ display: 'flex', 'flex-direction': 'column' }, { thing: 'layout', label: 'a stack' }) },
      { label: 'Grid', on: layout === 'grid', pick: () => applyProps2({ display: 'grid', 'grid-template-columns': `repeat(${columns}, minmax(0, 1fr))` }, { thing: 'layout', label: 'a grid' }) },
    ]));
    const ladder = [{ label: 'None', px: 0, css: '0' }, ...anchors(steps.space, ['Tight', 'Regular', 'Roomy'])];
    const pads = ['paddingTop', 'paddingRight', 'paddingBottom', 'paddingLeft'].map((p) => px(cs[p]));
    const evenPad = pads.every((v) => Math.abs(v - pads[0]) < 0.5) ? pads[0] : -1;
    const insideRow = row('Inside', seg('Space inside', ladder.map((s) => ({
      label: s.label, on: Math.abs(s.px - evenPad) < 0.5,
      pick: () => applyProps2({ padding: s.css }, { label: s.label }),
    }))));
    const gapNow = px(cs.rowGap) || px(cs.columnGap);
    const betweenRow = layout === 'block' ? null : row('Between', seg('Space between', ladder.map((s) => ({
      label: s.label, on: Math.abs(s.px - gapNow) < 0.5,
      pick: () => applyProps2({ gap: s.css }, { label: s.label }),
    }))));
    const inlineWidth = el.style.getPropertyValue('width');
    const grows = px(cs.flexGrow) > 0;
    const wideRow = row('Wide', seg('Width', [
      { label: 'Fit', on: inlineWidth === 'fit-content', pick: () => applyProps2({ width: 'fit-content', flex: '0 0 auto' }, { thing: 'width', label: 'Fit' }) },
      { label: 'Fill', on: inlineWidth === '100%' || grows, pick: () => applyProps2({ width: '100%' }, { thing: 'width', label: 'Fill' }) },
    ]));

    const extra = [];
    for (const make of sections) {
      try { const node = make({ frame, elements: els, row, seg }); if (node) extra.push(node); } catch (err) { console.error('[editor] section', err); }
    }

    const ask = h('input', {
      class: 'cx-ask', type: 'text', placeholder: 'Tell Cortex what to change here', autocomplete: 'off',
      'aria-label': `Tell Cortex what to change in ${nameOf(el)}`,
    });
    ask.addEventListener('keydown', (e) => {
      if (e.key === 'Escape') { ask.value = ''; board.viewport.focus({ preventScroll: true }); return; }
      if (e.key !== 'Enter' || !ask.value.trim()) return;
      e.preventDefault();
      board.post('ask', { screen_id: frame.id, part: partId(el), text: ask.value.trim() });
      board.say('Sent to Cortex');
      ask.value = '';
    });

    const canChange = els.every((x) => partParent(x));
    panel = h('div', { class: 'cx-panel', 'data-ui': '', role: 'group', 'aria-label': `Style of ${head}` },
      h('span', { class: 'ap head', text: head }),
      ...colorRows(frame, cs), typeRow, weightRow, cornerRow, layoutRow, alignRow(cs),
      insideRow, betweenRow, wideRow, ...extra,
      h('div', { class: 'row' },
        h('button', { type: 'button', class: 'detent tiny', disabled: canChange ? null : true, onclick: duplicateSelection }, 'Duplicate'),
        h('button', { type: 'button', class: 'detent tiny', disabled: canChange ? null : true, onclick: () => wrapSelection('row') }, 'Wrap row'),
        h('button', { type: 'button', class: 'detent tiny', disabled: canChange ? null : true, onclick: () => wrapSelection('column') }, 'Wrap stack'),
        h('button', { type: 'button', class: 'detent tiny', disabled: canChange ? null : true, onclick: removeSelection }, 'Delete')),
      ask);
    board.layers.top.appendChild(panel);

    // the breadcrumb: the part and what it sits in; a press on an outer one selects it
    if (els.length === 1) {
      const chain = [];
      for (let n = el; n && chain.length < 4; n = partParent(n)) chain.unshift(n);
      crumbs = h('div', { class: 'cx-read crumbs', 'data-ui': '', role: 'group', 'aria-label': 'Selected part and what holds it' },
        chain.map((n) => h('button', {
          type: 'button', class: 'cx-crumb', 'aria-current': n === el ? 'true' : null,
          title: n === el ? null : `Select ${nameOf(n)}`,
          onclick: () => { if (n !== el) select(frame, [n]); },
        }, short(nameOf(n), 18))));
      board.layers.top.appendChild(crumbs);
    }
    if (gesture && gesture.kind !== 'press') { panel.hidden = true; if (crumbs) crumbs.hidden = true; }
    board.requestDraw();
  }

  /** The box goes beside the selection, on the first side that has room; it never covers it. */
  function placePanel(b) {
    const vw = board.viewport.clientWidth, vh = board.viewport.clientHeight;
    const w = panel.offsetWidth, hgt = panel.offsetHeight;
    const gap = 14;
    const y = clamp(b.y, 8, Math.max(8, vh - hgt - 8));
    const x = clamp(b.x, 8, Math.max(8, vw - w - 8));
    const sides = [
      { fits: b.x + b.w + gap + w <= vw - 8, at: { x: b.x + b.w + gap, y }, room: vw - (b.x + b.w) },
      { fits: b.x - gap - w >= 8, at: { x: b.x - gap - w, y }, room: b.x },
      { fits: b.y + b.h + gap + hgt <= vh - 8, at: { x, y: b.y + b.h + gap }, room: vh - (b.y + b.h) },
      { fits: b.y - gap - hgt >= 8, at: { x, y: b.y - gap - hgt }, room: b.y },
    ];
    // no side has room (the selection fills the board): take the side with the most, at the edge
    const side = sides.find((s) => s.fits) || sides.reduce((best, s) => (s.room > best.room ? s : best));
    place(panel, { x: clamp(side.at.x, 8, Math.max(8, vw - w - 8)), y: clamp(side.at.y, 8, Math.max(8, vh - hgt - 8)) });
  }

  // ─── drawing ──────────────────────────────────────────────────────────────

  function unionBox(frame, els) {
    let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
    for (const el of els) {
      const b = board.topBox(frame, board.layerBox(frame, el));
      x0 = Math.min(x0, b.x); y0 = Math.min(y0, b.y); x1 = Math.max(x1, b.x + b.w); y1 = Math.max(y1, b.y + b.h);
    }
    return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
  }

  function drawZone(frame, el, zone, key) {
    const box = board.scaleBox(spaceBox(frame, el, zone));
    place(board.mark(key, frame.clipIn, 'cx-zone'), box);
  }

  function byPointer(pieces) {
    if (!lastLoc) return;
    board.readout('edit-read', { x: lastLoc.ox + 16, y: lastLoc.oy + 20 }, pieces);
  }

  function draw() {
    if (state.mode !== 'edit') return;
    const frame = selFrame();
    const els = selection();
    const g = gesture && gesture.kind !== 'press' && gesture.kind !== 'caret' ? gesture : null;

    if (text && text.el.isConnected) {
      board.outline('edit-text', text.frame.clipIn, board.layerBox(text.frame, text.el), 'typing');
    } else if (frame) {
      const single = els.length === 1 && !g;
      els.forEach((el) => {
        board.outline(`edit-sel:${partId(el)}`, frame.clipIn, board.layerBox(frame, el), '', { corners: true, handles: single && !!partParent(el) });
      });
    }
    if (hover && !g && !text && hover.el.isConnected) {
      board.outline('edit-hover', hover.frame.clipIn, board.layerBox(hover.frame, hover.el), 'hover');
    }
    if (hoverZone && !g && frame && hoverZone.el.isConnected && hoverZone.kind !== 'size') {
      drawZone(frame, hoverZone.el, hoverZone, 'edit-zone');
      byPointer([{ text: SPACE_WORDS_BY_KIND[hoverZone.kind], tone: 'faint' }, { text: 'pull to change', tone: 'faint' }]);
    }

    if (g && g.kind === 'move') {
      const first = g.els[0];
      if (first.isConnected && lastLoc) {
        const b = board.layerBox(g.frame, first);
        const ghost = board.mark('edit-ghost', board.layers.top, 'cx-hl ghost');
        place(ghost, { x: lastLoc.ox - g.grab.x, y: lastLoc.oy - g.grab.y, w: b.w, h: b.h });
      }
      if (g.other) byPointer([{ text: 'Parts stay in their own screen', tone: 'hot' }]);
      else if (g.drop && g.drop.stays) byPointer([{ text: 'Stays where it is', tone: 'faint' }]);
      else if (g.drop) {
        drawDrop(g.drop, 'edit-drop');
        byPointer([{ text: `Moves ${g.drop.words}`, tone: 'live' }, ...(g.drop.guide ? [{ text: g.drop.guide.words, tone: 'faint' }] : [])]);
      } else byPointer([{ text: 'No place to land here', tone: 'faint' }]);
    }
    if (g && g.kind === 'marquee') {
      place(board.mark('edit-marquee', board.layers.top, 'cx-marquee'), {
        x: Math.min(g.x0, g.x1), y: Math.min(g.y0, g.y1), w: Math.abs(g.x1 - g.x0), h: Math.abs(g.y1 - g.y0),
      });
    }
    if (g && g.kind === 'size' && g.el.isConnected) {
      board.outline('edit-size', g.frame.clipIn, board.layerBox(g.frame, g.el), '', { corners: true, handles: true });
      const pieces = [];
      for (const [dim, axis] of Object.entries(g.axes)) {
        if (axis.pick) pieces.push({ text: `${dim === 'width' ? 'Width' : 'Height'} · ${axis.pick.label}`, tone: 'live' });
      }
      pieces.push({ text: 'Alt for free size', tone: 'faint' });
      byPointer(pieces);
    }
    if (g && g.kind === 'space' && g.el.isConnected) {
      board.outline('edit-space', g.frame.clipIn, board.layerBox(g.frame, g.el), '', { corners: true });
      if (g.zone.kind !== 'gap') drawZone(g.frame, g.el, g.zone, 'edit-zone');
      else for (const [i, zone] of gapZones(g.frame, g.el).filter((zn) => zn.axis === g.zone.axis).entries()) drawZone(g.frame, g.el, zone, `edit-zone:${i}`);
      const pieces = [{ text: `${SPACE_WORDS_BY_KIND[g.zone.kind]} · ${g.pick ? g.pick.label : ''}`, tone: 'live' }];
      if (g.every) pieces.push({ text: 'every side', tone: 'faint' });
      byPointer(pieces);
    }

    if (placing) {
      if (placing.drop) {
        drawDrop(placing.drop, 'edit-place');
        byPointer([{ text: `Adds ${placing.name} ${placing.drop.words}`, tone: 'live' }, ...(placing.drop.guide ? [{ text: placing.drop.guide.words, tone: 'faint' }] : [])]);
      } else byPointer([{ text: `Drop ${placing.name} on a screen`, tone: 'faint' }, { text: 'Esc to put it back', tone: 'faint' }]);
    }
    if (fileDrop && fileDrop.frame) {
      lastLoc = fileDrop.loc;
      if (fileDrop.replace && fileDrop.replace.isConnected) {
        board.outline('edit-replace', fileDrop.frame.clipIn, board.layerBox(fileDrop.frame, fileDrop.replace), '', { corners: true });
        byPointer([{ text: 'Replaces this picture', tone: 'live' }]);
      } else if (fileDrop.drop) {
        drawDrop(fileDrop.drop, 'edit-file');
        byPointer([{ text: `Adds the picture ${fileDrop.drop.words}`, tone: 'live' }]);
      }
    }
    if (hint && hint.loc && !g) board.readout('edit-hint', { x: hint.loc.ox + 16, y: hint.loc.oy + 20 }, [{ text: hint.text, tone: 'hot' }]);

    // the box and the breadcrumb follow the selection
    const quiet = !!g || !!text || !frame || !els.length;
    if (panel) panel.hidden = quiet;
    if (crumbs) crumbs.hidden = quiet;
    if (!quiet && panel) {
      const b = unionBox(frame, els);
      placePanel(b);
      if (crumbs) {
        const hgt = crumbs.offsetHeight;
        const above = b.y - hgt - 6;
        place(crumbs, {
          x: clamp(b.x, 4, Math.max(4, board.viewport.clientWidth - crumbs.offsetWidth - 4)),
          y: above >= 4 ? above : Math.min(b.y + b.h + 6, board.viewport.clientHeight - hgt - 4),
        });
      }
    }
  }

  // ─── keeping up with the board ────────────────────────────────────────────

  /** After the page under the selection changed: drop what is gone, redraw what is said about it. */
  function resync(frame) {
    if (frame) frame._steps = null;
    const f = selFrame();
    if (sel.ids.length && f && f.ready && !f.pending) {
      const alive = sel.ids.filter((id) => f.part(id));
      if (alive.length !== sel.ids.length) { sel.ids = alive; if (!alive.length) sel.screenId = null; }
    }
    if (hover && !hover.el.isConnected) hover = null;
    if (text && !text.el.isConnected) cancelText();
    if (gesture && gesture.el && !gesture.el.isConnected) cancelGesture();
    hoverZone = null;
    renderPanel();
    queueSelectionPost();
  }

  board.registerMode('edit', {
    enter() { renderPanel(); queueSelectionPost(); },
    leave() {
      if (text) commitText();
      cancelGesture();
      placing = null;
      fileDrop = null;
      hover = null;
      hoverZone = null;
      hint = null;
      clearSelection();
      renderPanel();
    },
    pointerdown: onPointerDown,
    pointermove: onPointerMove,
    pointerup: onPointerUp,
    pointercancel() { cancelGesture(); board.requestDraw(); },
    pointerleave() { hover = null; hoverZone = null; board.requestDraw(); },
    dblclick: onDoubleClick,
    key: onKey,
    dragover: onDragOver,
    dragleave() { fileDrop = null; board.requestDraw(); },
    drop: onDrop,
  });

  board.addDrawer(draw);
  board.on('tick', () => {
    if (gesture && gesture.kind === 'move' && lastLoc) { autoScroll(gesture.frame, lastLoc); updateMove(lastLoc); }
  });
  board.on('frame-ready', resync);
  board.on('frame-synced', resync);
  board.on('changed', () => { renderPanel(); queueSelectionPost(); });
  board.on('tokens', () => { for (const f of board.frames.values()) f._steps = null; renderPanel(); });
  board.on('mockup', () => { if (sel.screenId && !board.frames.has(sel.screenId)) clearSelection(); });
  board.on('before-history', () => { if (text) commitText(); cancelGesture(); });
  board.on('renamed', (renames) => {
    sel.ids = sel.ids.map((id) => renames.get(id) || id);
    renderPanel();
  });

  board.editor = {
    selection,
    select,
    selectPart,
    clearSelection,
    applyStyle,
    applyProps: applyProps2,
    applyToken,
    movePart,
    stepsFor,
    nameOf,
    describe,
    summarize,
    dropAt,
    insertAt,
    placePart,
    addSection(fn) { sections.push(fn); renderPanel(); },
    refresh: renderPanel,
  };
}
