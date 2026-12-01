/*
 * The Design view's helper inside a running page (Live), run in the page's isolated world
 * `cortex-design` (its own JavaScript globals, the same DOM): `browser.cdp` `Page.createIsolatedWorld`,
 * then `Runtime.evaluate {contextId, awaitPromise, returnByValue}` of `(<this function>)(command)`.
 * The page's own scripts can neither see its state nor call it.
 *
 * What it draws lives in one closed shadow root in the top layer, as the browser's picker does:
 * the comments' pins (numbered, found again by source place, then selector, then the hash of the
 * text), the selection of Edit with its grip, the line saying where a change lands with Keep and
 * Drop, the line where a dragged element would go. A change is tried at once as an inline style
 * (or the element's own text, edited in place), remembered and put back on Drop.
 *
 * Commands (`command.op`): pins, light, select, clear, bar, apply, revert, forget, read,
 * edit_text, watch, record, next, stop. `next` answers the person's next act in the page (a pin
 * pressed, Keep, Drop, a text edited, a drag let go, pins found or lost): the pane waits on it
 * instead of asking again and again.
 *
 * This file is read as text (`?raw`) and must stay one function expression with nothing outside it.
 */
(function cortexDesign(command) {
  const KEY = '__cortexDesign';
  const ACCENT = '#1f6feb';
  const doc = document;
  const rootEl = doc.documentElement;
  if (!rootEl) return { ok: false };

  /** @type {any} */
  let s = globalThis[KEY];
  if (!s || !s.host || !s.host.isConnected) {
    s = make();
    globalThis[KEY] = s;
  }

  function make() {
    const host = doc.createElement('div');
    host.setAttribute('data-cortex-design', '');
    host.style.cssText = 'all:initial!important;position:fixed!important;top:0!important;left:0!important;width:0!important;height:0!important;'
      + 'margin:0!important;padding:0!important;border:0!important;overflow:visible!important;pointer-events:none!important;z-index:2147483646!important;display:block!important;background:transparent!important';
    const shadow = host.attachShadow({ mode: 'closed' });
    const style = doc.createElement('style');
    style.textContent = `
      *{box-sizing:border-box;font:12px/16px system-ui,sans-serif}
      .pin{position:fixed;min-width:20px;height:20px;padding:0 5px;border-radius:10px;background:${ACCENT};color:#fff;font-weight:600;font-size:11px;line-height:20px;text-align:center;
        border:0;cursor:pointer;pointer-events:auto;transform:translate(-6px,-10px);box-shadow:0 0 0 2px #fff}
      .pin.done{background:#6e7781}
      .pin.hot{box-shadow:0 0 0 2px #fff,0 0 0 4px ${ACCENT}}
      .lit{position:fixed;border:2px solid ${ACCENT};pointer-events:none}
      .area{position:fixed;border:1px dashed ${ACCENT};background:rgba(31,111,235,.06);pointer-events:none}
      .sel{position:fixed;border:1px solid ${ACCENT};pointer-events:none}
      .grip{position:fixed;width:14px;height:14px;background:${ACCENT};border:2px solid #fff;cursor:grab;pointer-events:auto;transform:translate(-7px,-7px)}
      .line{position:fixed;background:${ACCENT};pointer-events:none}
      .bar{position:fixed;display:flex;align-items:center;gap:8px;max-width:min(560px,96vw);padding:5px 6px 5px 10px;background:#fff;color:#1f2328;
        border:1px solid ${ACCENT};pointer-events:auto;box-shadow:0 2px 8px rgba(0,0,0,.18)}
      .bar span{flex:1;min-width:0;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
      .bar button{border:1px solid #d0d7de;background:#f6f8fa;color:#1f2328;padding:1px 8px;cursor:pointer;white-space:nowrap}
      .bar button.keep{background:${ACCENT};border-color:${ACCENT};color:#fff}
      [hidden]{display:none!important}`;
    const layer = doc.createElement('div');
    shadow.append(style, layer);
    rootEl.appendChild(host);
    try {
      host.popover = 'manual';
      host.showPopover();
    } catch {
      // The z-index keeps it over ordinary content.
    }
    const state = {
      host, layer,
      pins: [], found: '', hot: '',
      sel: null, selName: '',
      bar: null,
      overrides: new Map(),
      lastText: null,
      moveLine: null,
      editing: null,
      drag: null,
      events: [], waiter: null,
      steps: null,
      quiet: false,
      queued: false,
      watchers: new Set(),
    };
    const redraw = () => {
      if (state.queued) return;
      state.queued = true;
      requestAnimationFrame(() => { state.queued = false; draw(state); });
    };
    state.redraw = redraw;
    state.observer = new MutationObserver((records) => {
      if (state.quiet) return;
      if (records.every((record) => record.target === host)) return;
      redraw();
    });
    state.observer.observe(rootEl, { subtree: true, childList: true, attributes: true, characterData: true });
    state.listeners = [
      ['scroll', redraw, true], ['resize', redraw, false],
      ['keydown', (event) => onKey(state, event), true],
      ['dblclick', (event) => onDouble(state, event), true],
      ['pointermove', (event) => onDragMove(state, event), true],
      ['pointerup', (event) => onDragEnd(state, event), true],
      ['click', (event) => onClickRecord(state, event), true],
    ];
    for (const [type, fn, capture] of state.listeners) window.addEventListener(type, fn, capture);
    return state;
  }

  // ─── finding an element again ───────────────────────────────────────────────────────────────

  function squash(text) {
    return String(text || '').replace(/\s+/g, ' ').trim();
  }
  function textOf(el) {
    if (el.querySelectorAll('*').length <= 40) return squash(typeof el.innerText === 'string' ? el.innerText : el.textContent);
    let own = '';
    for (const kid of el.childNodes) if (kid.nodeType === 3) own += kid.nodeValue || '';
    return squash(own);
  }
  /** FNV-1a, 32 bits, as 8 hex digits (the pane's `textHash`). */
  function hash(text) {
    let h = 0x811c9dc5;
    for (let i = 0; i < text.length; i += 1) {
      h ^= text.charCodeAt(i);
      h = Math.imul(h, 0x01000193) >>> 0;
    }
    return h.toString(16).padStart(8, '0');
  }
  function all(selector) {
    try {
      return [...doc.querySelectorAll(selector)].filter((el) => el !== s.host);
    } catch {
      return [];
    }
  }
  /** `{src, selector, hash, tag}` → `{el, how}`: by source place, then selector, then text. */
  function find(anchor) {
    if (!anchor) return { el: null, how: null };
    if (anchor.src) {
      const stamped = all(`[data-cx-src="${CSS.escape(anchor.src)}"]`);
      if (stamped.length === 1) return { el: stamped[0], how: 'stamped' };
      if (stamped.length > 1) {
        const bySelector = anchor.selector ? all(anchor.selector).find((el) => stamped.includes(el)) : null;
        if (bySelector) return { el: bySelector, how: 'stamped' };
        const byText = anchor.hash ? stamped.find((el) => hash(textOf(el)) === anchor.hash) : null;
        return { el: byText || stamped[0], how: 'stamped' };
      }
    }
    if (anchor.selector) {
      const matched = all(anchor.selector);
      if (matched.length === 1 && (!anchor.tag || matched[0].localName === anchor.tag)) return { el: matched[0], how: 'selector' };
    }
    if (anchor.hash && anchor.hash !== hash('')) {
      const candidates = anchor.tag ? all(anchor.tag) : (doc.body ? [...doc.body.querySelectorAll('*')] : []);
      for (let i = 0; i < candidates.length && i < 20000; i += 1) {
        if (hash(textOf(candidates[i])) === anchor.hash) return { el: candidates[i], how: 'text' };
      }
    }
    return { el: null, how: null };
  }
  function stampOf(el) {
    const value = el && el.getAttribute ? el.getAttribute('data-cx-src') || '' : '';
    return /^.+:\d+:\d+$/.test(value) ? value : '';
  }
  function only(selector, el) {
    try {
      const found = doc.querySelectorAll(selector);
      return found.length === 1 && found[0] === el;
    } catch {
      return false;
    }
  }
  function selectorOf(el) {
    const steps = [];
    for (let node = el; node && node !== rootEl; node = node.parentElement) {
      const id = node.getAttribute('id');
      if (id && !/^[:«]|\d{5,}/.test(id) && only(`#${CSS.escape(id)}`, node)) return [`#${CSS.escape(id)}`, ...steps].join(' > ');
      const parent = node.parentElement;
      let step = CSS.escape(node.localName);
      if (parent) {
        const same = [...parent.children].filter((kid) => kid.localName === node.localName);
        if (same.length > 1) step += `:nth-of-type(${same.indexOf(node) + 1})`;
      }
      steps.unshift(step);
    }
    return ['html', ...steps].join(' > ');
  }
  function half(value) {
    return Math.round(value * 2) / 2;
  }
  function pageBox(el) {
    const rect = el.getBoundingClientRect();
    const origin = rootEl.getBoundingClientRect();
    return { x: half(rect.left - origin.left), y: half(rect.top - origin.top), w: half(rect.width), h: half(rect.height) };
  }

  // ─── drawing ────────────────────────────────────────────────────────────────────────────────

  function box(node, rect) {
    node.style.left = `${rect.left}px`;
    node.style.top = `${rect.top}px`;
    node.style.width = `${rect.width}px`;
    node.style.height = `${rect.height}px`;
  }
  function div(cls) {
    const node = doc.createElement('div');
    node.className = cls;
    return node;
  }
  function push(state, event) {
    if (state.waiter) {
      const resolve = state.waiter;
      state.waiter = null;
      resolve(event);
      return;
    }
    state.events.push(event);
    if (state.events.length > 50) state.events.shift();
  }

  function draw(state) {
    const kids = [];
    const found = [];
    for (const pin of state.pins) {
      const hit = find(pin);
      found.push(`${pin.id}:${hit.how || ''}`);
      if (!hit.el) continue;
      const rect = hit.el.getBoundingClientRect();
      let left = rect.left;
      let top = rect.top;
      if (pin.area && pin.box) {
        // An area keeps its place against the element that holds it.
        const area = { left: rect.left + (pin.area.x - pin.box.x), top: rect.top + (pin.area.y - pin.box.y), width: pin.area.w, height: pin.area.h };
        const outline = div('area');
        box(outline, area);
        kids.push(outline);
        left = area.left;
        top = area.top;
      }
      if (pin.id === state.hot) {
        const lit = div('lit');
        box(lit, rect);
        kids.push(lit);
      }
      const button = doc.createElement('button');
      button.type = 'button';
      button.className = `pin${pin.state === 'open' ? '' : ' done'}${pin.id === state.hot ? ' hot' : ''}`;
      button.textContent = String(pin.n);
      button.title = pin.text || '';
      button.style.left = `${left}px`;
      button.style.top = `${top}px`;
      button.addEventListener('click', (event) => {
        event.preventDefault();
        event.stopPropagation();
        push(state, { type: 'pin', id: pin.id });
      });
      kids.push(button);
    }
    const signature = found.join(',');
    if (state.pins.length && signature !== state.found) {
      state.found = signature;
      push(state, { type: 'pins', found: state.pins.map((pin) => ({ id: pin.id, how: (found.find((item) => item.startsWith(`${pin.id}:`)) || '').split(':')[1] || null })) });
    }
    const sel = state.sel && state.sel.isConnected ? state.sel : null;
    if (sel) {
      const rect = sel.getBoundingClientRect();
      const outline = div('sel');
      box(outline, rect);
      kids.push(outline);
      if (!state.editing && !state.bar) {
        const grip = div('grip');
        grip.title = 'Drag to move it among the parts beside it';
        grip.style.left = `${rect.left}px`;
        grip.style.top = `${rect.top}px`;
        grip.addEventListener('pointerdown', (event) => onDragStart(state, event));
        kids.push(grip);
      }
      if (state.bar) {
        const bar = div('bar');
        const words = doc.createElement('span');
        words.textContent = state.bar.text;
        words.title = state.bar.text;
        bar.append(words);
        if (state.bar.keep) {
          const keep = doc.createElement('button');
          keep.type = 'button';
          keep.className = 'keep';
          keep.textContent = state.bar.keep;
          keep.addEventListener('click', (event) => { event.stopPropagation(); push(state, { type: 'keep' }); });
          bar.append(keep);
        }
        if (state.bar.drop) {
          const drop = doc.createElement('button');
          drop.type = 'button';
          drop.textContent = state.bar.drop;
          drop.addEventListener('click', (event) => { event.stopPropagation(); push(state, { type: 'drop' }); });
          bar.append(drop);
        }
        bar.style.left = `${Math.max(4, Math.min(rect.left, window.innerWidth - 300))}px`;
        const below = rect.bottom + 6;
        bar.style.top = `${below + 34 < window.innerHeight ? below : Math.max(4, rect.top - 36)}px`;
        kids.push(bar);
      }
    }
    const line = state.drag ? state.drag.line : state.moveLine;
    if (line) {
      const node = div('line');
      box(node, line);
      kids.push(node);
    }
    state.layer.replaceChildren(...kids);
  }

  // ─── the person's acts in the page ──────────────────────────────────────────────────────────

  function onKey(state, event) {
    if (state.editing) {
      if (event.key === 'Enter' && !event.shiftKey) {
        event.preventDefault();
        event.stopImmediatePropagation();
        finishText(state, true);
      } else if (event.key === 'Escape') {
        event.preventDefault();
        event.stopImmediatePropagation();
        finishText(state, false);
      }
      return;
    }
    if (state.drag && event.key === 'Escape') {
      event.preventDefault();
      event.stopImmediatePropagation();
      state.drag = null;
      state.redraw();
      push(state, { type: 'move_cancel' });
      return;
    }
    if (!state.bar) return;
    if (event.key === 'Enter' && state.bar.keep) {
      event.preventDefault();
      event.stopImmediatePropagation();
      push(state, { type: 'keep' });
    } else if (event.key === 'Escape') {
      event.preventDefault();
      event.stopImmediatePropagation();
      push(state, { type: 'drop' });
    }
  }

  /** The element's text is one text node (what can be edited in place). */
  function textNodeOf(el) {
    const kids = [...el.childNodes].filter((node) => !(node.nodeType === 3 && !node.nodeValue.trim()));
    return kids.length === 1 && kids[0].nodeType === 3 ? kids[0] : null;
  }

  function startText(state) {
    const el = state.sel;
    if (!el || !el.isConnected || state.editing || state.bar) return false;
    const node = textNodeOf(el);
    if (!node) return false;
    state.quiet = true;
    state.editing = { el, node, before: node.nodeValue, editable: el.getAttribute('contenteditable') };
    el.setAttribute('contenteditable', 'plaintext-only');
    el.focus({ preventScroll: true });
    const range = doc.createRange();
    range.selectNodeContents(node);
    const selection = window.getSelection();
    if (selection) {
      selection.removeAllRanges();
      selection.addRange(range);
    }
    settle(state);
    state.redraw();
    return true;
  }

  function finishText(state, keep) {
    const editing = state.editing;
    if (!editing) return;
    state.editing = null;
    state.quiet = true;
    if (editing.editable == null) editing.el.removeAttribute('contenteditable');
    else editing.el.setAttribute('contenteditable', editing.editable);
    const now = squash(editing.el.textContent);
    if (!keep || now === squash(editing.before)) {
      editing.node.nodeValue = editing.before;
      settle(state);
      state.redraw();
      push(state, { type: 'text_cancel' });
      return;
    }
    settle(state);
    state.redraw();
    // What `apply {text: true}` puts back on Drop (a node cannot travel to the pane).
    state.lastText = { node: editing.node, before: editing.before };
    push(state, { type: 'text', text: now, before: squash(editing.before) });
  }

  function onDouble(state, event) {
    if (!state.sel || !state.sel.contains(event.target)) return;
    if (!startText(state)) {
      push(state, { type: 'text_refused' });
      return;
    }
    event.preventDefault();
    event.stopImmediatePropagation();
    push(state, { type: 'text_start' });
  }

  function upright(parent) {
    const cs = getComputedStyle(parent);
    if (cs.display.includes('flex')) return cs.flexDirection.startsWith('column');
    if (cs.display.includes('grid')) return false;
    return true;
  }

  function onDragStart(state, event) {
    const el = state.sel;
    if (!el || !el.parentElement || event.button !== 0) return;
    event.preventDefault();
    event.stopPropagation();
    state.drag = { el, line: null, target: null, place: null };
  }

  function onDragMove(state, event) {
    const drag = state.drag;
    if (!drag) return;
    event.stopImmediatePropagation();
    const parent = drag.el.parentElement;
    if (!parent) return;
    const column = upright(parent);
    let best = null;
    for (const kid of parent.children) {
      if (kid === drag.el || kid === state.host) continue;
      const rect = kid.getBoundingClientRect();
      if (!rect.width && !rect.height) continue;
      const along = column ? event.clientY : event.clientX;
      const start = column ? rect.top : rect.left;
      const size = column ? rect.height : rect.width;
      const distance = Math.abs(along - (start + size / 2));
      if (!best || distance < best.distance) best = { kid, rect, distance, place: along < start + size / 2 ? 'before' : 'after' };
    }
    if (!best) return;
    drag.target = best.kid;
    drag.place = best.place;
    const r = best.rect;
    drag.line = column
      ? { left: r.left, top: (best.place === 'before' ? r.top : r.bottom) - 1, width: r.width, height: 2 }
      : { left: (best.place === 'before' ? r.left : r.right) - 1, top: r.top, width: 2, height: r.height };
    state.redraw();
  }

  function onDragEnd(state, event) {
    const drag = state.drag;
    if (!drag) return;
    event.stopImmediatePropagation();
    state.drag = null;
    if (!drag.target) {
      state.redraw();
      push(state, { type: 'move_cancel' });
      return;
    }
    // Where it was already is no move.
    const same = (drag.place === 'before' && drag.target.previousElementSibling === drag.el) || (drag.place === 'after' && drag.target.nextElementSibling === drag.el);
    state.moveLine = same ? null : drag.line;
    state.redraw();
    if (same) {
      push(state, { type: 'move_cancel' });
      return;
    }
    push(state, {
      type: 'move', place: drag.place,
      sibling: { src: stampOf(drag.target), selector: selectorOf(drag.target), tag: drag.target.localName, text: textOf(drag.target).slice(0, 80) },
    });
  }

  function onClickRecord(state, event) {
    if (!state.steps || !(event.target instanceof Element) || state.host.contains(event.target)) return;
    const el = event.target;
    const words = textOf(el).slice(0, 40);
    state.steps.push(`click ${words ? `"${words}" ` : ''}(${selectorOf(el)})`);
    if (state.steps.length > 20) state.steps.shift();
  }

  // ─── changes tried in the page ──────────────────────────────────────────────────────────────

  /** Forget the mutations this world made, so the watchers hear only the page's own. */
  function settle(state) {
    for (const watcher of state.watchers) watcher.observer.takeRecords();
    state.observer.takeRecords();
    state.quiet = false;
  }

  function computed(el, props) {
    const cs = getComputedStyle(el);
    const out = {};
    for (const prop of props || []) out[prop] = cs.getPropertyValue(prop).trim();
    return out;
  }

  function apply(state, cmd) {
    const el = state.sel;
    if (!el || !el.isConnected) return { ok: false };
    state.quiet = true;
    const kept = state.overrides.get(cmd.id) || { el, styles: [], text: null };
    for (const [prop, value] of Object.entries(cmd.styles || {})) {
      if (!kept.styles.some((item) => item[0] === prop)) kept.styles.push([prop, el.style.getPropertyValue(prop), el.style.getPropertyPriority(prop)]);
      el.style.setProperty(prop, String(value), 'important');
    }
    if (cmd.text && state.lastText) {
      kept.text = state.lastText;
      state.lastText = null;
    }
    state.overrides.set(cmd.id, kept);
    settle(state);
    state.redraw();
    return { ok: true, computed: computed(el, Object.keys(cmd.styles || {})) };
  }

  function revert(state, id) {
    const kept = state.overrides.get(id);
    state.overrides.delete(id);
    state.moveLine = null;
    if (!kept) return { ok: true };
    state.quiet = true;
    if (kept.el.isConnected) {
      for (const [prop, value, priority] of kept.styles) {
        if (value) kept.el.style.setProperty(prop, value, priority);
        else kept.el.style.removeProperty(prop);
      }
    }
    if (kept.text && kept.text.node && kept.text.node.isConnected) kept.text.node.nodeValue = kept.text.before;
    settle(state);
    state.redraw();
    return { ok: true };
  }

  /** Take the tried styles away but leave the text (the page's own render replaces it). */
  function forget(state, id) {
    const kept = state.overrides.get(id);
    if (kept) {
      kept.text = null;
      revert(state, id);
    }
    state.moveLine = null;
    state.redraw();
    return { ok: true };
  }

  function watch(state, ms) {
    return new Promise((resolve) => {
      let timer = null;
      let settleTimer = null;
      const watcher = {
        observer: new MutationObserver((records) => {
          if (records.every((record) => record.target === state.host)) return;
          // The page's own change: let it finish (a refresh comes in several pieces).
          if (settleTimer) clearTimeout(settleTimer);
          settleTimer = setTimeout(() => done(true), 200);
        }),
      };
      const done = (changed) => {
        clearTimeout(timer);
        if (settleTimer) clearTimeout(settleTimer);
        watcher.observer.disconnect();
        state.watchers.delete(watcher);
        resolve({ changed });
      };
      watcher.observer.observe(rootEl, { subtree: true, childList: true, attributes: true, characterData: true });
      state.watchers.add(watcher);
      timer = setTimeout(() => done(false), Math.max(200, Math.min(Number(ms) || 3000, 15000)));
    });
  }

  function stop(state) {
    for (const id of [...state.overrides.keys()]) revert(state, id);
    if (state.editing) finishText(state, false);
    if (state.waiter) {
      const resolve = state.waiter;
      state.waiter = null;
      resolve({ type: 'stopped' });
    }
    for (const [type, fn, capture] of state.listeners) window.removeEventListener(type, fn, capture);
    state.observer.disconnect();
    state.host.remove();
    delete globalThis[KEY];
    return { ok: true };
  }

  // ─── commands ───────────────────────────────────────────────────────────────────────────────

  const cmd = command || {};
  switch (cmd.op) {
    case 'pins':
      s.pins = Array.isArray(cmd.pins) ? cmd.pins : [];
      s.found = '';
      draw(s);
      return { ok: true, found: s.pins.map((pin) => ({ id: pin.id, how: find(pin).how })) };
    case 'light': {
      s.hot = cmd.id || '';
      const pin = s.pins.find((item) => item.id === s.hot);
      const hit = pin ? find(pin) : { el: null };
      if (hit.el) hit.el.scrollIntoView({ block: 'center', inline: 'nearest' });
      s.redraw();
      return { ok: true, found: Boolean(hit.el) };
    }
    case 'select': {
      const hit = find({ src: cmd.src, selector: cmd.selector, hash: cmd.hash, tag: cmd.tag });
      s.sel = hit.el;
      s.bar = null;
      s.moveLine = null;
      s.redraw();
      return { ok: Boolean(hit.el), box: hit.el ? pageBox(hit.el) : null, editable: Boolean(hit.el && textNodeOf(hit.el)),
        computed: hit.el ? computed(hit.el, cmd.props) : {}, parent: hit.el && hit.el.parentElement ? getComputedStyle(hit.el.parentElement).display : '' };
    }
    case 'clear':
      if (s.editing) finishText(s, false);
      s.sel = null;
      s.bar = null;
      s.moveLine = null;
      s.redraw();
      return { ok: true };
    case 'bar':
      s.bar = cmd.text ? { text: String(cmd.text), keep: cmd.keep || '', drop: cmd.drop || '' } : null;
      s.redraw();
      return { ok: true };
    case 'apply':
      return apply(s, cmd);
    case 'revert':
      return revert(s, cmd.id);
    case 'forget':
      return forget(s, cmd.id);
    case 'read': {
      const el = s.sel && s.sel.isConnected ? s.sel : find({ src: cmd.src, selector: cmd.selector, hash: cmd.hash, tag: cmd.tag }).el;
      if (el && el !== s.sel) s.sel = el;
      s.redraw();
      return el ? { ok: true, computed: computed(el, cmd.props), text: textOf(el), src: stampOf(el), selector: selectorOf(el) } : { ok: false };
    }
    case 'edit_text':
      return { ok: startText(s) };
    case 'watch':
      return watch(s, cmd.ms);
    case 'record':
      if (cmd.on) {
        s.steps = [];
        return { ok: true, steps: [] };
      } else {
        const steps = s.steps || [];
        s.steps = null;
        return { ok: true, steps };
      }
    case 'next':
      if (s.events.length) return s.events.shift();
      if (s.waiter) {
        const older = s.waiter;
        s.waiter = null;
        older({ type: 'replaced' });
      }
      return new Promise((resolve) => { s.waiter = resolve; });
    case 'stop':
      return stop(s);
    default:
      return { ok: false };
  }
})
