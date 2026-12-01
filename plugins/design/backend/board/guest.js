/*
 * The board for a guest: a person outside the mesh who opened a link the board's owner made
 * (`mesh.guest.invite`), in any browser, through the share gateway.
 *
 * The page is served by `design.boards.page.read`; it named its mockup in `window.__CX_GUEST__`
 * before this script. Here the board's calls are carried to the gateway (`POST /__cx/call`
 * `{method, params}`), which passes them to the owner's computer as the guest's: only the board's
 * own `read` methods and a comment (`design.boards.comment.send`), and only for this board. The
 * owner's computer says who wrote the comment ("Guest: …"); a name typed here goes before the words.
 *
 * Nothing is kept in this browser but the name typed (this tab only).
 */
(() => {
  const guest = window.__CX_GUEST__ || {};
  window.__CX_GUEST__ = guest;

  /** What the board asks, as the shared service calls it. */
  const SHARED = {
    'design.mockup.get': 'design.boards.get',
    'design.screen.read': 'design.boards.screen.read',
    'design.comment.list': 'design.boards.comment.list',
    'design.comment.create': 'design.boards.comment.send',
  };

  let name = '';
  try { name = sessionStorage.getItem('cx-guest-name') || ''; } catch { name = ''; }
  guest.name = () => name.trim();

  guest.call = async (method, params = {}) => {
    if (method === 'design.styles.read') return { tokens: [], parts: [] };
    const shared = SHARED[method];
    if (!shared) throw new Error('With this link you can look at the board and comment on it.');
    const sent = { ...params, mockup_id: guest.mockup_id };
    if (shared === 'design.boards.comment.send' && guest.name() && typeof sent.text === 'string') sent.text = `${guest.name()} — ${sent.text}`;
    let res;
    try {
      res = await fetch('/__cx/call', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ method: shared, params: sent }),
      });
    } catch {
      throw new Error('The board did not answer. Check your connection, then try again.');
    }
    const text = await res.text();
    if (!res.ok) throw new Error(text.trim() || `The board answered ${res.status}.`);
    try { return JSON.parse(text) || {}; } catch { return {}; }
  };

  /** Where the guest's pointer is, for the people looking at the board (presence.js sends it). */
  guest.presence = (data) => {
    void fetch('/__cx/presence', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ name: guest.name() || 'Guest', data }),
    }).catch(() => undefined);
  };

  // The guest's name, beside the board's title: one field, kept for this tab.
  const addName = () => {
    const bar = document.getElementById('toolbar');
    if (!bar || document.getElementById('cx-guest-name')) return;
    const label = document.createElement('label');
    label.className = 'cx-guest-name ap faint';
    label.textContent = 'Your name ';
    const input = document.createElement('input');
    input.id = 'cx-guest-name';
    input.type = 'text';
    input.placeholder = 'so they know who wrote it';
    input.autocomplete = 'name';
    input.value = name;
    input.addEventListener('input', () => {
      name = input.value;
      try { sessionStorage.setItem('cx-guest-name', name); } catch { /* kept for this page only */ }
    });
    label.append(input);
    const grow = bar.querySelector('.grow');
    if (grow) bar.insertBefore(label, grow); else bar.append(label);
    const note = document.createElement('span');
    note.className = 'ap faint';
    note.textContent = 'Pick Comment, then click a part to say something about it.';
    if (grow) bar.insertBefore(note, grow); else bar.append(note);
  };
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', addName);
  else addName();
})();
