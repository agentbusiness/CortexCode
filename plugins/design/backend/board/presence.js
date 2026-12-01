/*
 * Who else is looking at this board, and where (`docs/BUILDER-PLAN.md` 10.2.3). Passed around,
 * never stored.
 *
 * - Ours: while the pointer moves over the board, at most five times a second, its place on the
 *   board (world px, so it lands on the same part at any zoom), the screen and the part selected,
 *   and our view (its centre and zoom, for someone who follows us). Inside the app it goes to the
 *   pane (`pointer`), which passes it to the mesh (`mesh.presence.send`); a guest's page sends it
 *   to the share gateway (`guest.js`).
 * - Theirs: the pane says `presence {people: [{node, name, x, y, screen_id?, part?, tone}]}`; each
 *   is drawn as a small mark with the person's name, and the part they selected outlined.
 * - Follow: the pane says `follow_view {cx, cy, zoom}`; the board moves to show what they see.
 */

const SEND_EVERY_MS = 200;

export function install(board) {
  const { h, place, clamp } = board.util;
  const viewport = board.viewport;
  let people = [];
  let lastSent = 0;
  let queued = null;

  function viewOf() {
    const s = board.state;
    const w = viewport.clientWidth, hgt = viewport.clientHeight;
    return { cx: (w / 2 - s.panX) / s.zoom, cy: (hgt / 2 - s.panY) / s.zoom, zoom: s.zoom };
  }

  function send(data) {
    if (board.guest && typeof board.guest.presence === 'function') board.guest.presence(data);
    else if (board.embedded) board.post('pointer', { data });
  }

  function sendSoon(data) {
    const now = Date.now();
    if (now - lastSent >= SEND_EVERY_MS) {
      lastSent = now;
      send(data);
      return;
    }
    queued = data;
    setTimeout(() => {
      if (!queued) return;
      lastSent = Date.now();
      send(queued);
      queued = null;
    }, SEND_EVERY_MS - (now - lastSent));
  }

  viewport.addEventListener('pointermove', (e) => {
    const s = board.state;
    const r = viewport.getBoundingClientRect();
    const x = (e.clientX - r.left - s.panX) / s.zoom;
    const y = (e.clientY - r.top - s.panY) / s.zoom;
    const selected = board.editor && typeof board.editor.selection === 'function' ? board.editor.selection() : null;
    const first = Array.isArray(selected) && selected[0] ? selected[0] : null;
    const part = first ? board.util.partId(first) : null;
    sendSoon({
      x: Math.round(x), y: Math.round(y),
      screen_id: s.currentScreen || null,
      ...(part ? { part, part_screen: s.currentScreen || null } : {}),
      view: viewOf(),
    });
  }, { passive: true });

  board.on('message:presence', (m) => {
    people = Array.isArray(m.people) ? m.people.filter((p) => p && typeof p.x === 'number' && typeof p.y === 'number') : [];
    board.requestDraw();
  });

  board.on('message:follow_view', (m) => {
    const s = board.state;
    if (typeof m.cx !== 'number' || typeof m.cy !== 'number') return;
    const zoom = clamp(Number(m.zoom) || s.zoom, 0.05, 8);
    s.zoom = zoom;
    s.panX = viewport.clientWidth / 2 - m.cx * zoom;
    s.panY = viewport.clientHeight / 2 - m.cy * zoom;
    board.requestDraw();
  });

  board.addDrawer(() => {
    const s = board.state;
    for (const p of people) {
      const key = String(p.node || p.name || '');
      const tone = `tone-${Math.abs(Number(p.tone) || 0) % 4}`;
      const mark = board.mark(`peer:${key}`, board.layers.top, `cx-peer ${tone}`, 'div', (n) => {
        n.setAttribute('aria-hidden', 'true');
        n.append(h('i'), h('span', { class: 'ap' }));
      });
      const label = mark.querySelector('span');
      if (label && label.textContent !== p.name) label.textContent = p.name || 'Someone';
      place(mark, { x: s.panX + p.x * s.zoom, y: s.panY + p.y * s.zoom });
      const screen = p.part_screen || p.screen_id;
      if (p.part && screen) {
        const frame = board.frames.get(screen);
        const el = frame && frame.ready ? frame.part(p.part) : null;
        if (el) board.outline(`peer-sel:${key}`, board.layers.top, board.topBox(frame, board.layerBox(frame, el)), `peer ${tone}`);
      }
    }
  });
}
