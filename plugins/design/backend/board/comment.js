/*
 * Comments on the board: pins that hold to a part.
 *
 * A comment names its part by id (data-cx). On every draw the pin is placed from that part's box
 * as it is now, so it follows the part when the page changes, scrolls or is zoomed. A comment
 * whose part is no longer in the screen is not drawn: it is reported to the pane (and marked
 * `orphaned` in the service) so the rail can keep it, marked.
 *
 * In Comment mode the part under the pointer is outlined; a click drafts a comment on it. The
 * pane writes the text and creates the comment; a board opened on its own has a small note for it.
 *
 * With the pane: `comment_draft`, `comment_open`, `comment_cancel` (the board dropped the draft)
 * and `comments {pins, orphaned}` go out; `comment_focus {comment_id}` and `comment_cancel` (the
 * pane dropped or saved the draft) come in.
 */

const CLICK_SLOP = 4;           // px a press may wander and still be a click
const PIN_SIZE = 16;
const PIN_STEP = 19;            // pins on one part sit side by side

export function install(board) {
  const { h, place, partId, clamp } = board.util;
  const state = board.state;

  let hover = null;             // {frame, el} under the pointer in Comment mode
  let pointer = null;           // the last located pointer, for the readout
  let press = null;             // where the pointer went down
  let pending = null;           // {screenId, part}: a draft the pane (or the note) is writing
  let active = null;            // the comment that was opened last
  let known = new Set();        // comment ids seen so far, to notice the draft becoming a comment
  let reported = '';            // the last list of pins and orphans sent to the pane
  const marking = new Set();    // comments this board already asked to mark orphaned
  let note = null;              // the standalone note: {node, input}

  // ─── which comments, in which order ───────────────────────────────────────

  /** Open and sent comments in the order they were made; their place in it is their number. */
  function numbered() {
    return state.comments
      .filter((c) => c.state !== 'resolved')
      .sort((a, b) => (a.created_ms || 0) - (b.created_ms || 0))
      .map((c, i) => ({ c, n: i + 1 }));
  }

  /** True when the comment's screen is shown and settled, and its part is not in it. */
  function isOrphan(c) {
    const frame = board.frames.get(c.screen_id);
    if (!frame || !frame.ready || frame.pending || frame.refreshing) return false;
    return !frame.part(c.part);
  }

  function nameOf(el) {
    return board.editor ? board.editor.nameOf(el) : el.localName;
  }

  /** A CSS path to the part, kept with the comment for readers that do not know the ids. */
  function selectorOf(el) {
    const doc = el.ownerDocument;
    const steps = [];
    for (let n = el; n && n.nodeType === 1 && n !== doc.documentElement; n = n.parentElement) {
      if (n === doc.body) { steps.unshift('body'); break; }
      const tag = n.localName;
      if (n.id && /^[A-Za-z][\w-]*$/.test(n.id) && doc.querySelectorAll(`#${n.id}`).length === 1) {
        steps.unshift(`${tag}#${n.id}`);
        break;
      }
      let index = 1;
      let twins = false;
      for (let s = n.previousElementSibling; s; s = s.previousElementSibling) if (s.localName === tag) index++;
      for (let s = n.nextElementSibling; s && !twins; s = s.nextElementSibling) if (s.localName === tag) twins = true;
      steps.unshift(index > 1 || twins ? `${tag}:nth-of-type(${index})` : tag);
    }
    return steps.join(' > ');
  }

  // ─── telling the pane ─────────────────────────────────────────────────────

  /**
   * The pane keeps the rail. It is told which number each pin carries and which comments have
   * lost their part, whenever that changes. A lost comment is also marked in the service, once.
   */
  function report() {
    const list = numbered();
    const orphaned = list.filter(({ c }) => isOrphan(c)).map(({ c }) => c.id);
    const pins = list.map(({ c, n }) => ({ comment_id: c.id, n, screen_id: c.screen_id, part: c.part }));
    const sig = JSON.stringify([pins, orphaned]);
    if (sig !== reported) {
      reported = sig;
      board.post('comments', { pins, orphaned });
    }
    for (const { c } of list) {
      if (c.state === 'orphaned' || marking.has(c.id) || !orphaned.includes(c.id)) continue;
      marking.add(c.id);
      board.call('design.comment.edit', { comment_id: c.id, state: 'orphaned' }).catch(() => marking.delete(c.id));
    }
  }

  function onComments() {
    const fresh = state.comments.filter((c) => !known.has(c.id));
    // The draft became a comment (the pane or the note created it): its pin gives way to the real one.
    if (pending && fresh.some((c) => c.screen_id === pending.screenId && c.part === pending.part)) clearDraft(false);
    known = new Set(state.comments.map((c) => c.id));
    if (active && !known.has(active)) active = null;
    report();
    board.requestDraw();
  }

  // ─── drafting ─────────────────────────────────────────────────────────────

  function draft(frame, el) {
    const part = partId(el);
    pending = { screenId: frame.id, part };
    active = null;
    board.post('comment_draft', {
      screen_id: frame.id,
      part,
      selector: selectorOf(el),
      box: frame.pageBox(el),
    });
    board.say(`Comment on ${nameOf(el)}`);
    if (!board.embedded) openNote(frame, el);
    board.requestDraw();
  }

  /**
   * Drop the draft and its pin. When the board itself dropped it (Escape, a click on nothing,
   * leaving Comment, the part gone) the pane is told with `comment_cancel`, so the field it wrote
   * the comment in closes too; `tell` is false when the pane already knows.
   */
  function clearDraft(tell) {
    const had = pending !== null;
    pending = null;
    if (note) { note.node.remove(); note = null; }
    if (had && tell !== false) board.post('comment_cancel');
    board.requestDraw();
  }

  /** Opened on its own, the board has no pane to write the comment in: a note by the pin does it. */
  function openNote(frame, el) {
    if (note) note.node.remove();
    const input = h('input', {
      class: 'cx-ask', type: 'text', placeholder: 'Write what you think',
      'aria-label': `Comment on ${nameOf(el)}`,
    });
    const save = async () => {
      const text = input.value.trim();
      if (!text || !pending) return;
      const target = frame.part(pending.part);
      try {
        await board.call('design.comment.create', {
          mockup_id: board.mockupId,
          screen_id: pending.screenId,
          part: pending.part,
          selector: target ? selectorOf(target) : '',
          box: target ? frame.pageBox(target) : { x: 0, y: 0, w: 0, h: 0 },
          text,
        });
        clearDraft(false);
      } catch (err) {
        board.notify(String(err.message || err), 'Comment');
      }
    };
    input.addEventListener('keydown', (e) => {
      if (e.key === 'Enter') { e.preventDefault(); save(); }
      if (e.key === 'Escape') { e.preventDefault(); clearDraft(); }
    });
    const node = h('div', { class: 'cx-note', 'data-ui': '', role: 'group', 'aria-label': 'New comment' },
      h('span', { class: 'ap live', text: `Comment · ${nameOf(el)}` }),
      input,
      h('div', { class: 'acts' },
        h('button', { type: 'button', class: 'detent go', onclick: save }, 'Pin it'),
        h('button', { type: 'button', class: 'detent', onclick: () => clearDraft() }, 'Cancel')));
    board.layers.top.appendChild(node);
    note = { node, input };
    input.focus();
  }

  function open(id) {
    active = id;
    board.post('comment_open', { comment_id: id });
    board.requestDraw();
  }

  /**
   * The pane points at a comment (a press on it in the rail): its pin lights up and comes into
   * view, by scrolling its screen to the part and, when the screen itself is off the board,
   * bringing that screen in.
   */
  function focus(id) {
    active = id || null;
    const c = active ? state.comments.find((x) => x.id === active) : null;
    const frame = c ? board.frames.get(c.screen_id) : null;
    const el = frame ? frame.part(c.part) : null;
    if (el) {
      board.setCurrent(frame.id);
      const seen = () => {
        const b = board.topBox(frame, board.layerBox(frame, el));
        const o = board.originOf(frame);
        const inFrame = b.x + b.w > o.x && b.y + b.h > o.y && b.x < o.x + frame.width * state.zoom && b.y < o.y + frame.height * state.zoom;
        const inBoard = b.x + b.w > 0 && b.y + b.h > 0 && b.x < board.viewport.clientWidth && b.y < board.viewport.clientHeight;
        return { inFrame, inBoard };
      };
      if (!seen().inFrame) el.scrollIntoView({ block: 'center', inline: 'nearest' });
      if (!seen().inBoard) board.focusScreen(frame.id);
    }
    board.requestDraw();
  }

  // ─── drawing ──────────────────────────────────────────────────────────────

  function pinPlace(frame, box, index) {
    const z = state.zoom;
    return {
      x: clamp(box.x + box.w - PIN_SIZE / 2, 0, Math.max(0, frame.width * z - PIN_SIZE + 4)) - index * PIN_STEP,
      y: clamp(box.y - PIN_SIZE / 2, -4, Math.max(0, frame.height * z - PIN_SIZE)),
    };
  }

  function draw() {
    const mode = state.mode;
    if (mode !== 'comment' && mode !== 'look') { if (note) note.node.hidden = true; return; }
    const list = numbered();
    const stacked = new Map();
    for (const { c, n } of list) {
      const frame = board.frames.get(c.screen_id);
      const el = frame ? frame.part(c.part) : null;
      if (!el) continue;                       // an orphan lives in the pane's rail, not on the page
      const box = board.layerBox(frame, el);
      const key = `${c.screen_id}\n${c.part}`;
      const index = stacked.get(key) || 0;
      stacked.set(key, index + 1);
      if (c.id === active) board.outline(`pin-part:${c.id}`, frame.clipIn, box, '', { corners: true });
      const pin = board.mark(`pin:${c.id}`, frame.clipIn, `cx-pin${c.id === active ? ' on' : ''}`, 'button', (node) => {
        node.type = 'button';
        node.dataset.ui = '';
        node.addEventListener('click', () => open(node.dataset.comment));
      });
      pin.dataset.comment = c.id;
      const label = `Comment ${n} on ${nameOf(el)}: ${c.text || ''}`;
      if (pin.textContent !== String(n)) pin.textContent = String(n);
      if (pin.getAttribute('aria-label') !== label) pin.setAttribute('aria-label', label);
      place(pin, pinPlace(frame, box, index));
    }
    if (mode !== 'comment') { if (note) note.node.hidden = true; return; }

    if (hover && hover.el.isConnected && !(pending && partId(hover.el) === pending.part && hover.frame.id === pending.screenId)) {
      board.outline('comment-hover', hover.frame.clipIn, board.layerBox(hover.frame, hover.el), 'hover live');
      if (pointer) {
        board.readout('comment-read', { x: pointer.ox + 14, y: pointer.oy + 18 },
          [{ text: `Comment on ${nameOf(hover.el)}`, tone: 'live' }]);
      }
    }
    if (pending) {
      const frame = board.frames.get(pending.screenId);
      const el = frame ? frame.part(pending.part) : null;
      if (!el) { if (frame && frame.ready && !frame.refreshing) clearDraft(); return; }
      const box = board.layerBox(frame, el);
      board.outline('comment-draft', frame.clipIn, box, '', { corners: true });
      const pin = board.mark('comment-draft-pin', frame.clipIn, 'cx-pin on pending');
      const n = String(list.length + 1);
      if (pin.textContent !== n) pin.textContent = n;
      place(pin, pinPlace(frame, box, 0));
      if (note) {
        note.node.hidden = false;
        const at = board.topBox(frame, box);
        const w = note.node.offsetWidth, hgt = note.node.offsetHeight;
        const vw = board.viewport.clientWidth, vh = board.viewport.clientHeight;
        const right = at.x + at.w + 14;
        place(note.node, {
          x: right + w <= vw - 4 ? right : clamp(at.x - w - 14, 4, Math.max(4, vw - w - 4)),
          y: clamp(at.y, 4, Math.max(4, vh - hgt - 4)),
        });
      }
    }
  }

  // ─── the mode ─────────────────────────────────────────────────────────────

  board.registerMode('comment', {
    enter() { board.setCursor('crosshair'); },
    leave() { hover = null; press = null; clearDraft(); },
    pointermove(e, loc) {
      pointer = loc;
      hover = board.pick(loc);
      board.requestDraw();
    },
    pointerleave() { hover = null; pointer = null; board.requestDraw(); },
    pointerdown(e) { press = { x: e.clientX, y: e.clientY }; },
    pointerup(e, loc) {
      const wandered = press ? Math.hypot(e.clientX - press.x, e.clientY - press.y) > CLICK_SLOP : true;
      press = null;
      if (wandered) return;
      const hit = board.pick(loc);
      if (hit) draft(hit.frame, hit.el); else clearDraft();
    },
    pointercancel() { press = null; },
    key(e) {
      if (e.key === 'Escape' && pending) { clearDraft(); return true; }
      return false;
    },
  });

  board.addDrawer(draw);
  board.on('comments', onComments);
  board.on('frame-ready', report);
  board.on('frame-synced', report);
  board.on('post:history', report);              // sent when a screen's edits have all been answered
  board.on('renamed', (renames) => {
    if (pending && renames.has(pending.part)) pending.part = renames.get(pending.part);
  });
  // The pane points at a comment in its rail; the pane created or cancelled the comment being written.
  board.on('message:comment_focus', (m) => focus(typeof m.comment_id === 'string' ? m.comment_id : null));
  board.on('message:comment_cancel', () => clearDraft(false));

  board.comments = { numbered, selectorOf, open, focus, clearDraft };
}
