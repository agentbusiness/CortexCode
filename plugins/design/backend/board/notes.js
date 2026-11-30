/*
 * Sticky notes: words left on the board's surface, beside the screens (never inside one).
 *
 * A note is a record of the design service, not part of any screen:
 *
 *   design.note.create {mockup_id, x, y, w, h, text, tone} → {note}
 *   design.note.edit   {note_id, x?, y?, w?, h?, text?, tone?} → {note}
 *   design.note.delete {note_id} → {}
 *   design.mockup.get  → {…, notes: [{id, mockup_id, x, y, w, h, text, tone, created_ms, updated_ms}]}
 *
 * x, y, w and h are px of the board's surface (the space the screens are laid out in), so a note
 * stays beside its screen at any zoom. `tone` is "plain", "accent", "warn" or "good".
 *
 * A service that answers a mockup without `notes`, or "unknown method" to one of the calls, does
 * not keep notes: the feature is then hidden and nothing more is asked of it.
 *
 * Add a note by double-clicking empty surface in Look mode, or with the Note action. Drag it to
 * move it, pull its corner to size it, double-click to write, pick one of four quiet tones.
 */

const TONES = [['plain', 'Plain'], ['accent', 'Accent'], ['warn', 'Warning'], ['good', 'Good']];
const NEW_W = 208;
const NEW_H = 132;
const LEAST_W = 96;
const LEAST_H = 56;
const SLOP = 3;                 // px a press may wander and still be a click

const STYLE_ID = 'cx-notes-style';
const CSS = `
.cx-actions{position:absolute;right:12px;top:12px;display:flex;gap:6px;}
.cx-actions .detent{background:var(--ground);}
.cx-stickies{position:absolute;left:0;top:0;width:0;height:0;}
.cx-sticky{position:absolute;left:0;top:0;transform-origin:0 0;border:calc(1px / var(--nz,1)) solid var(--rule-2);background:var(--ground);color:var(--ink);
  padding:9px 10px 18px;font:400 14px/1.4 var(--font-reading);overflow:hidden;cursor:grab;touch-action:none;user-select:none;-webkit-user-select:none;}
.cx-sticky[data-tone="accent"]{background:color-mix(in srgb,var(--rubric-lift) 12%,var(--ground));border-color:color-mix(in srgb,var(--rubric-lift) 42%,var(--ground));}
.cx-sticky[data-tone="warn"]{background:color-mix(in srgb,var(--rubric) 16%,var(--ground));border-color:color-mix(in srgb,var(--rubric) 55%,var(--ground));}
.cx-sticky[data-tone="good"]{background:color-mix(in srgb,var(--counter) 12%,var(--ground));border-color:color-mix(in srgb,var(--counter) 42%,var(--ground));}
.cx-sticky:focus,.cx-sticky:focus-within,.cx-sticky.held{border-color:var(--rubric);outline:0;}
.cx-sticky.held{cursor:grabbing;}
.cx-sticky .body{height:100%;overflow:hidden;white-space:pre-wrap;overflow-wrap:anywhere;outline:0;}
.cx-sticky .body:empty::before{content:"Write a note";color:var(--unwritten);}
.cx-sticky.writing{cursor:text;}
.cx-sticky.writing .body{user-select:text;-webkit-user-select:text;cursor:text;overflow:auto;}
.cx-sticky .tools{position:absolute;left:8px;right:16px;bottom:4px;display:none;align-items:center;gap:5px;}
.cx-sticky:hover .tools,.cx-sticky:focus-within .tools,.cx-sticky:focus .tools{display:flex;}
.cx-sticky .tone{width:9px;height:9px;padding:0;border:1px solid var(--rule-2);cursor:pointer;}
.cx-sticky .tone[data-tone="plain"]{background:var(--ground);}
.cx-sticky .tone[data-tone="accent"]{background:color-mix(in srgb,var(--rubric-lift) 45%,var(--ground));}
.cx-sticky .tone[data-tone="warn"]{background:color-mix(in srgb,var(--rubric) 60%,var(--ground));}
.cx-sticky .tone[data-tone="good"]{background:color-mix(in srgb,var(--counter) 45%,var(--ground));}
.cx-sticky .tone[aria-pressed="true"]{outline:1px solid var(--rubric);outline-offset:1px;}
.cx-sticky .gone{margin-left:auto;height:12px;padding:0;border:0;background:transparent;cursor:pointer;color:var(--ink-3);
  font-family:var(--font-apparatus);font-size:8.5px;font-weight:600;letter-spacing:.15em;text-transform:uppercase;line-height:1;}
.cx-sticky .gone:hover{color:var(--rubric);}
.cx-sticky .grip{position:absolute;right:0;bottom:0;width:13px;height:13px;cursor:nwse-resize;touch-action:none;}
.cx-sticky .grip::after{content:"";position:absolute;right:3px;bottom:3px;width:5px;height:5px;box-shadow:inset 0 0 0 1px var(--ink-3);}
.cx-sticky .grip:hover::after{background:var(--rubric);box-shadow:none;}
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

const isUnknown = (err) => /unknown method/i.test(String((err && err.message) || err || ''));
const toneOf = (tone) => (TONES.some(([name]) => name === tone) ? tone : 'plain');

export function install(board) {
  const { h } = board.util;
  const state = board.state;
  addStyles();

  let supported = null;           // null until the service has shown whether it keeps notes
  let notes = [];                 // [{id, x, y, w, h, text, tone}]
  const shown = new Map();        // note id → {node, body}
  const held = new Set();         // notes in the person's hands: the service's copy waits
  let writing = null;             // {id, before}: the note whose text is being written
  let asking = false;
  let askAgain = false;

  const layer = h('div', { class: 'cx-stickies' });
  board.layers.top.prepend(layer);

  const button = h('button', { type: 'button', class: 'detent', 'data-act': 'note', title: 'Leave a note on the board', onclick: () => addAtCentre() }, 'Note');
  button.hidden = true;
  actionBar(board).appendChild(button);

  const find = (id) => notes.find((n) => n.id === id) || null;

  function reflect() {
    button.hidden = supported !== true || state.mode === 'draw';
    layer.hidden = supported !== true;
  }

  /** The service does not keep notes: put the feature away and say so once. */
  function giveUp(err) {
    if (!isUnknown(err)) return false;
    const first = supported !== false;
    supported = false;
    notes = [];
    render();
    reflect();
    if (first) board.notify('This version of the design service does not keep notes.', 'Notes');
    return true;
  }

  // ─── the service's notes ──────────────────────────────────────────────────

  function clean(n) {
    return {
      id: String(n.id),
      x: Number(n.x) || 0, y: Number(n.y) || 0,
      w: Math.max(LEAST_W, Number(n.w) || NEW_W), h: Math.max(LEAST_H, Number(n.h) || NEW_H),
      text: String(n.text == null ? '' : n.text), tone: toneOf(n.tone),
    };
  }

  /** Take the service's list; a note in the person's hands keeps what they are doing to it. */
  function adopt(list) {
    const next = [];
    for (const raw of list) {
      if (!raw || raw.id == null) continue;
      const mine = find(String(raw.id));
      next.push(mine && held.has(mine.id) ? mine : clean(raw));
    }
    for (const n of notes) if (held.has(n.id) && !next.includes(n)) next.push(n);
    notes = next;
    render();
  }

  /** Read the notes: from the board when it keeps them (state.notes), else from the mockup itself. */
  function read() {
    if (supported === false || !state.mockup) return;
    if (Array.isArray(state.notes)) { supported = true; adopt(state.notes); reflect(); return; }
    if (asking) { askAgain = true; return; }
    asking = true;
    board.call('design.mockup.get', { mockup_id: board.mockupId }).then((res) => {
      if (Array.isArray(res.notes)) { supported = true; adopt(res.notes); }
      else if (supported !== true) supported = false;
    }, () => { /* the board itself reports a mockup that cannot be read */ }).then(() => {
      asking = false;
      reflect();
      if (askAgain) { askAgain = false; read(); }
    });
  }

  function save(id, change, sentence) {
    return board.call('design.note.edit', { note_id: id, ...change }).then(() => { board.say(sentence); }, (err) => {
      if (!giveUp(err)) board.notify(`${String((err && err.message) || err)} The note is shown as it was last saved.`, 'Notes');
      read();
    });
  }

  // ─── drawing the notes ────────────────────────────────────────────────────

  function build(note) {
    const body = h('div', { class: 'body', spellcheck: 'false' });
    const tools = h('div', { class: 'tools' },
      TONES.map(([tone, label]) => h('button', {
        type: 'button', class: 'tone', 'data-tone': tone, title: label, 'aria-label': `${label} tone`,
        onclick: () => setTone(note.id, tone),
      })),
      h('button', { type: 'button', class: 'gone', 'aria-label': 'Delete this note', onclick: () => remove(note.id) }, 'Delete'));
    const grip = h('i', { class: 'grip', title: 'Pull to size the note' });
    const node = h('div', { class: 'cx-sticky', 'data-ui': '', tabindex: '0', role: 'note' }, body, tools, grip);
    node.addEventListener('pointerdown', (e) => press(e, note.id, e.target === grip ? 'size' : 'move'));
    node.addEventListener('dblclick', (e) => { if (!e.target.closest('.tools, .grip')) write(note.id); });
    node.addEventListener('keydown', (e) => onKey(e, note.id));
    body.addEventListener('blur', () => { if (writing && writing.id === note.id) finishWriting(true); });
    body.addEventListener('paste', (e) => {
      // pasted text arrives as words only, whatever it was copied from
      e.preventDefault();
      const text = e.clipboardData ? e.clipboardData.getData('text/plain') : '';
      document.execCommand('insertText', false, text);
    });
    layer.appendChild(node);
    return { node, body };
  }

  function render() {
    const alive = new Set(notes.map((n) => n.id));
    for (const [id, view] of shown) {
      if (alive.has(id)) continue;
      if (writing && writing.id === id) writing = null;
      view.node.remove();
      shown.delete(id);
    }
    for (const note of notes) {
      let view = shown.get(note.id);
      if (!view) { view = build(note); shown.set(note.id, view); }
      const { node, body } = view;
      node.dataset.tone = note.tone;
      node.style.width = `${note.w}px`;
      node.style.height = `${note.h}px`;
      if (!(writing && writing.id === note.id) && body.textContent !== note.text) body.textContent = note.text;
      const label = note.text.trim() ? `Note: ${note.text.trim()}` : 'An empty note';
      if (node.getAttribute('aria-label') !== label) node.setAttribute('aria-label', `${label}. Enter to write, Delete to remove.`);
      for (const b of node.querySelectorAll('.tone')) b.setAttribute('aria-pressed', b.dataset.tone === note.tone ? 'true' : 'false');
    }
    board.requestDraw();
  }

  /** Notes ride on the surface: placed by its pan and scaled by its zoom on every draw. */
  function draw() {
    if (supported !== true) return;
    const z = state.zoom;
    layer.style.setProperty('--nz', String(z));
    for (const note of notes) {
      const view = shown.get(note.id);
      if (!view) continue;
      view.node.style.transform = `translate(${state.panX + note.x * z}px, ${state.panY + note.y * z}px) scale(${z})`;
    }
  }

  // ─── adding, moving, sizing, writing, removing ────────────────────────────

  function add(x, y) {
    if (supported !== true || !state.mockup) return;
    const params = { mockup_id: board.mockupId, x: Math.round(x), y: Math.round(y), w: NEW_W, h: NEW_H, text: '', tone: 'plain' };
    board.call('design.note.create', params).then((res) => {
      const note = res && res.note && res.note.id != null ? clean(res.note) : null;
      if (!note) { read(); return; }
      if (!find(note.id)) notes.push(note);
      render();
      board.say('Added a note');
      write(note.id);
    }, (err) => {
      if (!giveUp(err)) board.notify(String((err && err.message) || err), 'Notes');
    });
  }

  function addAtCentre() {
    const z = state.zoom;
    const cx = (board.viewport.clientWidth / 2 - state.panX) / z, cy = (board.viewport.clientHeight / 2 - state.panY) / z;
    // each note added this way lands a little below the last, so they do not hide one another
    const step = (notes.length % 6) * 18;
    add(cx - NEW_W / 2 + step, cy - NEW_H / 2 + step);
  }

  function press(e, id, kind) {
    if (e.button !== 0) return;
    const note = find(id);
    const view = shown.get(id);
    if (!note || !view) return;
    if (e.target.closest('.tools')) return;
    if (writing && writing.id === id && kind === 'move') return;         // a press in the text places the caret
    if (writing) finishWriting(true);
    e.preventDefault();
    e.stopPropagation();
    view.node.focus({ preventScroll: true });
    const from = { x: note.x, y: note.y, w: note.w, h: note.h, cx: e.clientX, cy: e.clientY };
    const node = view.node;
    let moved = false, done = false;
    const onMove = (ev) => {
      if (done) return;
      const dx = ev.clientX - from.cx, dy = ev.clientY - from.cy;
      if (!moved && Math.hypot(dx, dy) < SLOP) return;
      if (!moved) { moved = true; held.add(id); node.classList.add('held'); }
      const z = state.zoom;
      if (kind === 'move') { note.x = Math.round(from.x + dx / z); note.y = Math.round(from.y + dy / z); }
      else { note.w = Math.max(LEAST_W, Math.round(from.w + dx / z)); note.h = Math.max(LEAST_H, Math.round(from.h + dy / z)); }
      render();
    };
    const finish = (ev) => {
      if (done) return;
      done = true;
      node.removeEventListener('pointermove', onMove);
      for (const type of ['pointerup', 'pointercancel', 'lostpointercapture']) node.removeEventListener(type, finish);
      node.classList.remove('held');
      if (!moved) return;
      if (ev.type === 'pointercancel') {
        Object.assign(note, { x: from.x, y: from.y, w: from.w, h: from.h });
        held.delete(id);
        render();
        return;
      }
      const change = kind === 'move' ? { x: note.x, y: note.y } : { w: note.w, h: note.h };
      save(id, change, kind === 'move' ? 'Moved a note' : 'Sized a note').then(() => { held.delete(id); });
    };
    node.addEventListener('pointermove', onMove);
    for (const type of ['pointerup', 'pointercancel', 'lostpointercapture']) node.addEventListener(type, finish);
    try { node.setPointerCapture(e.pointerId); } catch { /* the pointer is already gone */ }
  }

  function write(id) {
    const note = find(id);
    const view = shown.get(id);
    if (!note || !view || (writing && writing.id === id)) return;
    if (writing) finishWriting(true);
    writing = { id, before: note.text };
    held.add(id);
    const { node, body } = view;
    node.classList.add('writing');
    body.setAttribute('contenteditable', 'plaintext-only');
    if (body.contentEditable !== 'plaintext-only') body.setAttribute('contenteditable', 'true');
    body.focus({ preventScroll: true });
    const range = document.createRange();
    range.selectNodeContents(body);
    range.collapse(false);
    const sel = window.getSelection();
    sel.removeAllRanges();
    sel.addRange(range);
  }

  function finishWriting(keep) {
    const w = writing;
    if (!w) return;
    writing = null;
    const note = find(w.id);
    const view = shown.get(w.id);
    if (view) {
      view.node.classList.remove('writing');
      view.body.removeAttribute('contenteditable');
    }
    if (!note || !view) { held.delete(w.id); return; }
    const now = keep
      ? String(view.body.innerText == null ? view.body.textContent : view.body.innerText).replace(/ /g, ' ').replace(/\s+$/, '')
      : w.before;
    note.text = now;
    render();
    if (now === w.before) { held.delete(w.id); return; }
    save(w.id, { text: now }, 'Rewrote a note').then(() => { held.delete(w.id); });
  }

  function setTone(id, tone) {
    const note = find(id);
    if (!note || note.tone === tone) return;
    note.tone = tone;
    held.add(id);
    render();
    save(id, { tone }, 'Changed the tone of a note').then(() => { held.delete(id); });
  }

  function remove(id) {
    const note = find(id);
    if (!note) return;
    if (writing && writing.id === id) { writing = null; }
    notes = notes.filter((n) => n !== note);
    held.delete(id);
    render();
    board.viewport.focus({ preventScroll: true });
    board.call('design.note.delete', { note_id: id }).then(() => { board.say('Removed a note'); }, (err) => {
      if (!giveUp(err)) board.notify(`${String((err && err.message) || err)} The note is still there.`, 'Notes');
      read();
    });
  }

  function onKey(e, id) {
    const view = shown.get(id);
    if (!view) return;
    if (writing && writing.id === id) {
      // while a note is written its keys are its own; the board's shortcuts stay out of it
      e.stopPropagation();
      if (e.key === 'Escape') { e.preventDefault(); finishWriting(false); view.node.focus({ preventScroll: true }); }
      else if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) { e.preventDefault(); finishWriting(true); view.node.focus({ preventScroll: true }); }
      return;
    }
    if (e.target !== view.node) return;
    if (e.key === 'Enter') { e.preventDefault(); e.stopPropagation(); write(id); }
    else if (e.key === 'Delete' || e.key === 'Backspace') { e.preventDefault(); e.stopPropagation(); remove(id); }
    else if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); board.viewport.focus({ preventScroll: true }); }
    else if (e.key.startsWith('Arrow')) {
      const note = find(id);
      if (!note) return;
      e.preventDefault();
      e.stopPropagation();
      const step = e.shiftKey ? 40 : 8;
      const by = { ArrowLeft: [-step, 0], ArrowRight: [step, 0], ArrowUp: [0, -step], ArrowDown: [0, step] }[e.key];
      note.x += by[0];
      note.y += by[1];
      held.add(id);
      render();
      save(id, { x: note.x, y: note.y }, 'Moved a note').then(() => { held.delete(id); });
    }
  }

  // ─── keeping up with the board ────────────────────────────────────────────

  board.viewport.addEventListener('dblclick', (e) => {
    if (supported !== true || state.mode !== 'look') return;
    if (e.target.closest && e.target.closest('[data-ui]')) return;
    const loc = board.locate(e);
    if (loc.frame) return;
    const z = state.zoom;
    add((loc.ox - state.panX) / z - 12, (loc.oy - state.panY) / z - 12);
  });

  board.addDrawer(draw);
  board.on('mockup', (mockup) => {
    if (!mockup) { notes = []; held.clear(); writing = null; render(); return; }
    read();
  });
  board.on('notes', (list) => { if (Array.isArray(list)) { supported = true; adopt(list); reflect(); } });
  board.on('mode', reflect);
  board.on('message:note', () => addAtCentre());

  reflect();

  board.notes = { add, list: () => notes.map((n) => ({ ...n })) };
}
