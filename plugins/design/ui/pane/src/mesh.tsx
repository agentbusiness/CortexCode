/**
 * The Design view on the mesh (`docs/BUILDER-PLAN.md` 10.1-10.3): one click to see what another
 * computer shares, one switch to share, two choices for a guest's link.
 *
 * - **From the mesh** (`FromMeshRail`): the running apps members share with this computer
 *   (`mesh.preview.list`) and their shared boards (`design.boards.list` on each member that shares
 *   the service, through `mesh.service.call`), each with its computer's name. One click opens it:
 *   an app on the Live surface, a board read only (look and comment).
 * - **Share** (`ShareMenu`): "Let my mesh see this" (a board: `mesh.share.set {scope:
 *   "board:<id>", role: "comment"}`; Live: `preview.share.set`), "Copy invite link" for a board,
 *   for a day or for a week (`mesh.guest.invite`, shown once), and who has access now with Remove.
 * - **Together** (`useBoardPresence`, `PresenceChips`): on a member's board this computer follows
 *   the member's board events and presence (`mesh.follow`, again after `mesh.changed`); everyone's
 *   pointers and selections come as `mesh.presence` and are drawn by the board; ours are sent
 *   while the pointer moves (the board sends at most five a second). Follow moves our view with
 *   theirs.
 * - **A member's app, changed from here** (`remoteFile`, `remoteRewrite`, `sendRemoteComments`):
 *   the place a pick names is made project-relative and read once (`preview.remote.file.read`, its
 *   hash), a hand edit is written there by the member's own tools (`preview.remote.rewrite.edit`,
 *   refused with `conflict` when the file changed since), and comments go to the member
 *   (`design.boards.live.comment.send`).
 */

import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { errorMessage, useClient, useEvent, useHost, useQuery, type Client } from '@cortex/sdk';
import type { MemberApp, MemberBoard, Mockup, PeerMark, PointerData, RemoteShown, ToBoard } from './types';

/** How a member's app is reached, in words (`mesh.preview.list`'s `path`). */
export function pathWords(path: string | undefined): string {
  return path === 'lan' ? 'Nearby' : path === 'relay' ? 'Through relay' : path === 'direct' ? 'Direct' : '';
}

const DAY_MS = 86_400_000;

// ─── From the mesh ──────────────────────────────────────────────────────────────────────────────

interface PeerCard {
  member: { node: string; name: string };
  reachable: boolean;
  card?: { name?: string; services?: Array<{ service: string }> } | null;
}

/** Every reachable member's shared boards (each member asked on its own; one that fails is left out). */
async function memberBoards(client: Client): Promise<MemberBoard[]> {
  const peers = (await client.call<{ peers: PeerCard[] }>('mesh.peers', {}))?.peers ?? [];
  const sharing = peers.filter((peer) => peer.reachable && (peer.card?.services ?? []).some((item) => item.service === 'design.boards'));
  const lists = await Promise.all(sharing.map(async (peer) => {
    try {
      const listed = await client.call<{ mockups: Mockup[] }>('mesh.service.call', { node: peer.member.node, method: 'design.boards.list', params: {} });
      return (listed?.mockups ?? []).map((mockup) => ({ member: peer.member.node, computer: peer.member.name || peer.card?.name || 'Another computer', mockup }));
    } catch {
      return [];
    }
  }));
  return lists.flat();
}

export function FromMeshRail({ shown, onOpen, onClose }: {
  shown: RemoteShown | null;
  onOpen: (what: RemoteShown) => void;
  onClose: () => void;
}) {
  const apps = useQuery<MemberApp[]>(
    'mesh.preview.list',
    async (c) => (await c.call<{ previews: MemberApp[] }>('mesh.preview.list', {}))?.previews ?? [],
    { topics: ['mesh.changed'] },
  );
  const boards = useQuery<MemberBoard[]>('design.boards.list:mesh', memberBoards, { topics: ['mesh.changed'] });
  const noMesh = (apps.errorCode === 'unavailable' || apps.errorCode === 'unknown_method') && !apps.data;
  const loading = apps.data === undefined && boards.data === undefined && !apps.error;
  const appList = apps.data ?? [];
  const boardList = boards.data ?? [];
  return (
    <aside className="cx-design-rail" data-rail="mesh" aria-label="Shared from your other computers"
      onKeyDown={(event) => { if (event.key === 'Escape') { event.preventDefault(); onClose(); } }}>
      <div className="cx-design-rail-h">
        <span className="ap">From the mesh</span>
        <span className="grow" />
        <button type="button" className="cx-design-act" data-action="refresh-mesh" disabled={apps.loading || boards.loading}
          onClick={() => { void apps.refresh(); void boards.refresh(); }}>{apps.loading || boards.loading ? 'Looking…' : 'Look again'}</button>
      </div>
      {noMesh && <p className="hint">Join your computers in Settings › Mesh to see what they share.</p>}
      {!noMesh && loading && <p className="hint" aria-live="polite">Asking your other computers what they share…</p>}
      {!noMesh && !loading && appList.length === 0 && boardList.length === 0 && (
        <p className="hint">Nothing is shared with this computer yet. On another computer, open Share in the Design view and turn on Let my mesh see this.</p>
      )}
      {appList.length > 0 && (
        <section className="cx-design-set" data-set="apps">
          <span className="ap faint">Running apps</span>
          {appList.map((app) => {
            const on = shown?.kind === 'app' && shown.member === app.member && shown.preview_id === app.preview_id;
            const running = app.status === 'ready';
            return (
              <button key={`${app.member}:${app.preview_id}`} type="button" className={`nota cx-design-nota cx-mesh-item${on ? ' hot' : ''}`} data-app={app.preview_id}
                disabled={!running} title={running ? `Open ${app.name} from ${app.computer} here` : `${app.name} is not running on ${app.computer}`}
                onClick={() => onOpen({ kind: 'app', member: app.member, computer: app.computer, preview_id: app.preview_id, project_id: app.project_id, name: app.name, role: app.role })}>
                <span className="ap lbl">{app.project ? `${app.project} · ` : ''}{app.name}</span>
                <span className="ap faint">{app.computer}{pathWords(app.path) ? ` · ${pathWords(app.path)}` : ''}{running ? '' : ' · not running'}</span>
              </button>
            );
          })}
        </section>
      )}
      {boardList.length > 0 && (
        <section className="cx-design-set" data-set="boards">
          <span className="ap faint">Boards</span>
          {boardList.map((item) => {
            const on = shown?.kind === 'board' && shown.member === item.member && shown.mockup_id === item.mockup.id;
            return (
              <button key={`${item.member}:${item.mockup.id}`} type="button" className={`nota cx-design-nota cx-mesh-item${on ? ' hot' : ''}`} data-board={item.mockup.id}
                title={`Open ${item.mockup.title || 'this board'} from ${item.computer}: look and comment`}
                onClick={() => onOpen({ kind: 'board', member: item.member, computer: item.computer, mockup_id: item.mockup.id, title: item.mockup.title })}>
                <span className="ap lbl">{item.mockup.title || 'Untitled'}</span>
                <span className="ap faint">{item.computer}{item.mockup.status === 'approved' ? ' · approved' : ''}</span>
              </button>
            );
          })}
        </section>
      )}
    </aside>
  );
}

// ─── Share ──────────────────────────────────────────────────────────────────────────────────────

interface ShareInfo { key: string; scope: string; role: string; member: string; name: string; granted_ms: number }
interface GuestInfo { key: string; scope: string; role: string; until_ms: number; created_ms: number }

/** The Share button and its small menu: one switch, a guest's link for a board, who has access. */
export function ShareMenu({ boardId, previewId, disabled }: {
  /** The board in view (this computer's), or null. */
  boardId: string | null;
  /** The running app in view (Live, this computer's), or null. */
  previewId: string | null;
  disabled?: boolean;
}) {
  const client = useClient();
  const host = useHost();
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [link, setLink] = useState<{ link: string; until_ms: number } | null>(null);
  const box = useRef<HTMLDivElement>(null);
  const scope = previewId ? `preview:${previewId}` : boardId ? `board:${boardId}` : null;

  const shares = useQuery<ShareInfo[]>(
    open && scope ? `mesh.share.list:${scope}` : null,
    async (c) => (await c.call<{ shares: ShareInfo[] }>('mesh.share.list', { scope }))?.shares ?? [],
    { topics: ['mesh.changed'] },
  );
  const guests = useQuery<GuestInfo[]>(
    open && scope && boardId && !previewId ? `mesh.guest.list:${scope}` : null,
    async (c) => (await c.call<{ guests: GuestInfo[] }>('mesh.guest.list', { scope }))?.guests ?? [],
    { topics: ['mesh.changed'] },
  );
  const everyone = (shares.data ?? []).some((share) => !share.member);
  const noMesh = shares.errorCode === 'unavailable' || shares.errorCode === 'unknown_method';

  // A new thing in view: the link shown once is gone, the menu closes.
  useEffect(() => {
    setOpen(false);
    setLink(null);
    setProblem(null);
  }, [scope]);
  // Esc and a click elsewhere close the menu.
  useEffect(() => {
    if (!open) return undefined;
    const onKey = (event: KeyboardEvent) => { if (event.key === 'Escape') { event.preventDefault(); setOpen(false); } };
    const onDown = (event: MouseEvent) => { if (box.current && !box.current.contains(event.target as Node)) setOpen(false); };
    window.addEventListener('keydown', onKey);
    window.addEventListener('mousedown', onDown);
    return () => {
      window.removeEventListener('keydown', onKey);
      window.removeEventListener('mousedown', onDown);
    };
  }, [open]);

  const act = async (name: string, run: () => Promise<unknown>) => {
    setBusy(name);
    setProblem(null);
    try {
      await run();
    } catch (cause) {
      setProblem(errorMessage(cause));
    } finally {
      setBusy(null);
    }
  };
  const toggleMesh = () => void act('mesh', async () => {
    if (!scope) return;
    if (previewId) await client.call('preview.share.set', { preview_id: previewId, mesh: !everyone });
    else if (everyone) await client.call('mesh.share.revoke', { scope, member: '' });
    else await client.call('mesh.share.set', { scope, role: 'comment', member: '' });
    await shares.refresh();
    host.notify(everyone ? 'Your other computers no longer see this.' : 'Your other computers can see this now.');
  });
  const invite = (days: number) => void act(`invite:${days}`, async () => {
    if (!scope || !boardId) return;
    const made = await client.call<{ key: string; link: string; until_ms: number }>('mesh.guest.invite', {
      scope, role: 'comment', until_ms: Date.now() + days * DAY_MS, page: 'design.boards.page.read',
    });
    setLink({ link: made.link, until_ms: made.until_ms });
    try {
      await navigator.clipboard?.writeText(made.link);
      host.notify('The link is copied.');
    } catch {
      host.notify('Copy the link below; it is shown only now.');
    }
    await guests.refresh();
  });
  const removeShare = (share: ShareInfo) => void act(`share:${share.key}`, async () => {
    if (previewId && !share.member) await client.call('preview.share.set', { preview_id: previewId, mesh: false });
    else await client.call('mesh.share.revoke', { scope: share.scope, member: share.member });
    await shares.refresh();
  });
  const removeGuest = (guest: GuestInfo) => void act(`guest:${guest.key}`, async () => {
    await client.call('mesh.guest.revoke', { key: guest.key });
    await guests.refresh();
  });

  return (
    <div className="cx-share" ref={box}>
      <button type="button" className="detent" data-action="share" aria-expanded={open} aria-haspopup="dialog" disabled={disabled || !scope}
        title={scope ? 'Show this to your other computers, or to someone with a link' : 'Open a board or the running app to share it'}
        onClick={() => setOpen(!open)}>Share</button>
      {open && scope && (
        <div className="cx-share-menu" role="dialog" aria-label="Share">
          {noMesh ? (
            <p className="hint">Join your computers in Settings › Mesh first; then this is one switch.</p>
          ) : (
            <>
              <button type="button" className="cx-share-switch" role="switch" aria-checked={everyone} data-action="share-mesh" disabled={busy !== null || shares.data === undefined} onClick={toggleMesh}>
                <span className="cx-share-knob" aria-hidden />
                <span className="ap">Let my mesh see this</span>
              </button>
              <p className="hint">{previewId
                ? 'Your other computers open the running app and can comment and change it by hand; the changes are made here.'
                : 'Your other computers open this board, look at it and comment.'}</p>
              {boardId && !previewId ? (
                <div className="cx-share-invite">
                  <span className="ap faint">Copy invite link</span>
                  <div className="seg-set" role="group" aria-label="How long the link works">
                    <button type="button" data-action="invite-day" disabled={busy !== null} onClick={() => invite(1)}>{busy === 'invite:1' ? 'Making…' : 'For a day'}</button>
                    <button type="button" data-action="invite-week" disabled={busy !== null} onClick={() => invite(7)}>{busy === 'invite:7' ? 'Making…' : 'For a week'}</button>
                  </div>
                  {link && (
                    <div className="cx-share-link">
                      <span className="cx-mono" title={link.link}>{link.link}</span>
                      <button type="button" className="cx-design-act" onClick={() => void navigator.clipboard?.writeText(link.link).then(() => host.notify('Copied.')).catch(() => undefined)}>Copy</button>
                      <p className="hint">It opens in any browser, until {new Date(link.until_ms).toLocaleDateString()}. Whoever has it can look at the board and comment. It is shown only now.</p>
                    </div>
                  )}
                </div>
              ) : (
                <p className="hint">A guest’s link shows a board. To give someone outside your mesh the app itself, use Publish.</p>
              )}
              {((shares.data ?? []).length > 0 || (guests.data ?? []).length > 0) && (
                <section className="cx-share-who" aria-label="Who has access">
                  <span className="ap faint">Who has access</span>
                  {(shares.data ?? []).map((share) => (
                    <div key={share.key} className="cx-share-row">
                      <span className="ap">{share.member ? share.name : 'Your other computers'}</span>
                      <span className="ap faint">{share.role === 'edit' ? 'can change it' : share.role === 'comment' ? 'can comment' : 'can look'}</span>
                      <span className="grow" />
                      <button type="button" className="cx-design-act warn" disabled={busy !== null} onClick={() => removeShare(share)}>Remove</button>
                    </div>
                  ))}
                  {(guests.data ?? []).map((guest) => (
                    <div key={guest.key} className="cx-share-row">
                      <span className="ap">A guest’s link</span>
                      <span className="ap faint">until {new Date(guest.until_ms).toLocaleDateString()}</span>
                      <span className="grow" />
                      <button type="button" className="cx-design-act warn" disabled={busy !== null} onClick={() => removeGuest(guest)}>Remove</button>
                    </div>
                  ))}
                </section>
              )}
            </>
          )}
          {problem && <p className="inline-error" role="alert">{problem}</p>}
        </div>
      )}
    </div>
  );
}

// ─── Together on a board ─────────────────────────────────────────────────────────────────────────

interface PresenceEvent { scope: string; node: string; name: string; data: PointerData | null; at_ms: number }
interface Person { node: string; name: string; data: PointerData; seen: number; tone: number }

/** A person not heard from for this long has left. */
const GONE_MS = 15_000;

/**
 * Who else looks at the board in view, and where; ours sent while the pointer moves. On a member's
 * board this computer follows the member (board events and presence), again after the mesh
 * changes (a reconnect); `onChanged` hears the member's board change.
 */
export function useBoardPresence({ mockupId, member, post, onChanged }: {
  mockupId: string | null;
  /** The member whose board it is; empty: this computer's own. */
  member: string;
  post: (message: ToBoard) => void;
  onChanged: () => void;
}) {
  const client = useClient();
  const scope = mockupId ? `board:${mockupId}` : null;
  const [people, setPeople] = useState<Person[]>([]);
  const [following, setFollowing] = useState<string | null>(null);
  const me = useQuery<string>('mesh.status:node', async (c) => (await c.call<{ node: string }>('mesh.status', {}))?.node ?? '');
  const tones = useRef(new Map<string, number>());

  // Follow the member's board and presence; again when the mesh changes (it reconnected).
  const followMember = useCallback(() => {
    if (!member || !scope) return;
    void client.call('mesh.follow', { member, topics: ['design.boards.', 'mesh.presence'] }).catch(() => undefined);
  }, [client, member, scope]);
  useEffect(() => {
    followMember();
    return () => {
      if (member) void client.call('mesh.unfollow', { member, topics: ['design.boards.', 'mesh.presence'] }).catch(() => undefined);
    };
  }, [followMember, client, member]);
  useEvent(member ? 'mesh.changed' : null, () => followMember());
  useEvent(member && mockupId ? 'design.boards.changed' : null, (_topic, data) => {
    if ((data as { mockup_id?: string } | null)?.mockup_id === mockupId) onChanged();
  });

  // Theirs.
  useEvent(scope ? 'mesh.presence' : null, (_topic, data) => {
    const event = data as PresenceEvent | null;
    if (!event || event.scope !== scope || !event.data || event.node === me.data) return;
    if (!tones.current.has(event.node)) tones.current.set(event.node, tones.current.size % 4);
    const person: Person = { node: event.node, name: event.name || 'Someone', data: event.data, seen: Date.now(), tone: tones.current.get(event.node) ?? 0 };
    setPeople((current) => [...current.filter((item) => item.node !== person.node), person]);
    if (following === person.node && person.data.view) post({ type: 'follow_view', ...person.data.view });
  });
  // People who left go; the board is told who is here.
  useEffect(() => {
    if (people.length === 0) return undefined;
    const timer = setInterval(() => setPeople((current) => current.filter((item) => Date.now() - item.seen < GONE_MS)), 5000);
    return () => clearInterval(timer);
  }, [people.length]);
  useEffect(() => {
    const marks: PeerMark[] = people.map((item) => ({ node: item.node, name: item.name, x: item.data.x, y: item.data.y, screen_id: item.data.screen_id ?? null, part: item.data.part ?? null, part_screen: item.data.part_screen ?? null, tone: item.tone }));
    post({ type: 'presence', people: marks });
  }, [people, post]);
  useEffect(() => {
    setPeople([]);
    setFollowing(null);
  }, [scope]);
  useEffect(() => {
    if (following && !people.some((item) => item.node === following)) setFollowing(null);
  }, [people, following]);

  // Ours (the board already sends at most five a second, and only while the pointer moves).
  const send = useCallback((data: PointerData) => {
    if (!scope) return;
    void client.call('mesh.presence.send', { scope, owner: member, data }).catch(() => undefined);
  }, [client, scope, member]);

  const list = useMemo(() => people.map((item) => ({ node: item.node, name: item.name })), [people]);
  return { people: list, following, setFollowing, send };
}

/** The people on the board, with Follow. */
export function PresenceChips({ people, following, onFollow }: {
  people: Array<{ node: string; name: string }>;
  following: string | null;
  onFollow: (node: string | null) => void;
}) {
  if (people.length === 0) return null;
  const led = people.find((item) => item.node === following);
  return (
    <div className="cx-presence" role="group" aria-label="Also looking">
      {led ? (
        <>
          <span className="ap live">Following {led.name}</span>
          <button type="button" className="cx-design-act" data-action="stop-follow" onClick={() => onFollow(null)}>Stop</button>
        </>
      ) : people.slice(0, 4).map((item) => (
        <button key={item.node} type="button" className="cx-design-act" data-action="follow" title={`Move your view with ${item.name}’s`} onClick={() => onFollow(item.node)}>Follow {item.name}</button>
      ))}
      {!led && people.length > 4 && <span className="ap faint">and {people.length - 4} more</span>}
    </div>
  );
}

// ─── A member's app, changed from here ──────────────────────────────────────────────────────────

/** A place the page named, as a file of the member's project: its path and its hash now. */
export interface RemotePlace { path: string; hash: string }

/**
 * The project-relative file a pick names on a member's app, read there once for its hash. A
 * stamped place is relative already; a path the framework gave (absolute on the member, or the
 * dev server's `/src/…`) is tried from its longest tail to its shortest, and the first that is a
 * file of the project wins. None when no tail is.
 */
export async function remoteFile(client: Client, member: string, previewId: string, file: string): Promise<RemotePlace | null> {
  const clean = file.replace(/^file:\/\//, '').replace(/\\/g, '/');
  const parts = clean.split('/').filter((part) => part && part !== '.');
  if (parts.length === 0 || parts.includes('..')) return null;
  const tries = clean.startsWith('/') ? parts.map((_, index) => parts.slice(index).join('/')) : [parts.join('/')];
  for (const path of tries.slice(0, 12)) {
    try {
      const read = await client.call<{ path: string; hash: string }>('mesh.service.call', { node: member, method: 'preview.remote.file.read', params: { preview_id: previewId, path } });
      if (read?.hash) return { path: read.path || path, hash: read.hash };
    } catch {
      // Not this tail: the next, shorter one.
    }
  }
  return null;
}

/** What the member's computer did with a hand edit. */
export interface RemoteRewrite {
  rewrite?: { applied: boolean; path: string; reach?: string | null; places?: Array<{ path: string; line: number }>; reason?: string | null; note?: string | null };
  saved?: unknown;
}

/** A hand edit written on the member's computer by its own tools; `conflict` when the file changed. */
export function remoteRewrite(client: Client, member: string, previewId: string, place: RemotePlace, at: { line: number; col: number } | null, op: Record<string, unknown>): Promise<RemoteRewrite> {
  return client.call<RemoteRewrite>('mesh.service.call', {
    node: member,
    method: 'preview.remote.rewrite.edit',
    params: { preview_id: previewId, path: place.path, ...(at ? { at } : {}), op, hash: place.hash },
  });
}

/** Whether a call failed because the file changed since it was picked. */
export function isConflict(cause: unknown): boolean {
  const code = (cause as { code?: string } | null)?.code;
  return code === 'conflict' || /changed since the change was picked/.test(errorMessage(cause));
}

/** One comment on a member's app, as it goes to the member. */
export interface RemoteComment {
  route: string;
  device: string | null;
  landscape: boolean;
  selector: string;
  text_hash: string;
  tag: string;
  source?: { file: string; line: number; col: number; tier?: string } | null;
  box: { x: number; y: number; w: number; h: number };
  area?: { x: number; y: number; w: number; h: number } | null;
  text: string;
  steps?: string[];
  crop?: string | null;
}

export function sendRemoteComments(client: Client, member: string, previewId: string, comments: RemoteComment[]): Promise<{ sent: number; kept: number }> {
  return client.call<{ sent: number; kept: number }>('mesh.service.call', { node: member, method: 'design.boards.live.comment.send', params: { preview_id: previewId, comments } });
}

/** A JPEG of an element of the page in a tab (its box in page CSS pixels), base64; null without one. */
export async function cropOf(client: Client, tabId: string, box: { x: number; y: number; w: number; h: number }): Promise<string | null> {
  if (!(box.w > 0 && box.h > 0)) return null;
  const pad = 12;
  const width = box.w + pad * 2;
  const height = box.h + pad * 2;
  const scale = Math.min(1, 1200 / Math.max(width, height));
  try {
    const shot = await client.call<{ data?: string }>('browser.cdp', {
      tab_id: tabId,
      method: 'Page.captureScreenshot',
      params: { format: 'jpeg', quality: 80, fromSurface: true, captureBeyondViewport: false, clip: { x: Math.max(0, box.x - pad), y: Math.max(0, box.y - pad), width, height, scale } },
    });
    return typeof shot?.data === 'string' && shot.data ? shot.data : null;
  } catch {
    return null;
  }
}
