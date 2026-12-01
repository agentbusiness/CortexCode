/**
 * Live: the project's app, running (the preview plugin keeps it running and owns its browser tab),
 * shown in the Design view at a device's size or fitted to the view, or at three sizes side by side
 * (All sizes). The page is the browser's native view, laid over the box this surface keeps for it
 * (`useBrowserPlacement`); a device's page is drawn at its own size, centred in a light outline,
 * smaller when it does not fit (said in words, never as a number).
 *
 * While the app starts, its progress lines are shown; when it fails, its last lines and Fix this;
 * with no app running, Run the app. In Comment the page's picker is on (held still): a pick is
 * shared as `design.pick`, which the comment rail beside the surface takes.
 *
 * A member's app (`remote`, opened from the mesh): the mesh forwards it to a stable local address
 * (`mesh.preview.open`, an owned tab `preview:<member>/<preview_id>`); the page is laid out, picked
 * and drawn here as any other, and a small badge says how it is reached (Direct, Nearby, Through
 * relay). Comments and hand edits on it go to the member (the rails).
 */

import { useEffect, useLayoutEffect, useMemo, useRef, useState, type PointerEvent as ReactPointerEvent, type ReactNode } from 'react';
import {
  Menu,
  ServiceProblem,
  errorMessage,
  useBrowserPlacement,
  useClient,
  useEvent,
  useHost,
  useQuery,
  useSelection,
  useShared,
  type BrowserDevice,
  type BrowserPicked,
  type BrowserTab,
  type BrowserTabsEvent,
  type MenuItem,
} from '@cortex/sdk';
import { barDevice, deviceSize, fitScale, scaleWords, type BarClass } from './devices';
import { pathWords } from './mesh';
import { say, sessionFor } from './say';
import { fixStart } from './texts';

/** One app the preview plugin runs for the project (`preview.list`). */
export interface Preview {
  preview_id: string;
  name: string;
  url: string;
  status: 'starting' | 'ready' | 'failed' | 'stopped' | string;
  tab_id?: string | null;
  note?: string | null;
}

/** What the Live surface shows now, for the rails beside it (comments, hand edits). */
export interface LiveTarget {
  projectId: string;
  previewId: string;
  previewName: string;
  tabId: string;
  url: string;
  loading: boolean;
  /** The device the page is laid out as (null: Fit), and whether it is on its side. */
  device: string | null;
  landscape: boolean;
  allSizes: boolean;
  /** A member's app, shown here through the mesh: its computer. */
  member?: { node: string; computer: string; role: string } | null;
}

/** A member's app to show (from the mesh). */
export interface RemoteApp {
  member: string;
  computer: string;
  preview_id: string;
  project_id: string;
  name: string;
  role: string;
}

/** Shared state `design.pick`: the last part of the running page the person picked. */
export interface LivePick extends BrowserPicked {
  url: string;
  device: string | null;
  landscape: boolean;
  preview_id: string | null;
  at: number;
}

const STATUS_WORDS: Record<string, string> = { starting: 'starting', ready: 'running', failed: 'did not start', stopped: 'stopped' };
const ALL: BarClass[] = ['phone', 'tablet', 'desktop'];
/** Room kept around a device's outline, so it never touches the surface's edge. */
const MARGIN = 24;

/**
 * One page in one box: at a device's size (scaled down to fit the box's room), or filling the
 * room in Fit, where the frame's edge is dragged to try any width.
 */
function Framed({ place, tabId, device, landscape, shown, label }: {
  place: string;
  tabId: string | null;
  device: BrowserDevice | null;
  landscape: boolean;
  shown: boolean;
  label?: string;
}) {
  const host = useHost();
  const room = useRef<HTMLDivElement>(null);
  const view = useRef<HTMLDivElement>(null);
  const [space, setSpace] = useState({ width: 0, height: 0 });
  const [fitWidth, setFitWidth] = useState<number | null>(null);
  useLayoutEffect(() => {
    const element = room.current;
    if (!element) return undefined;
    const measure = () => {
      const rect = element.getBoundingClientRect();
      setSpace((current) => (current.width === rect.width && current.height === rect.height ? current : { width: rect.width, height: rect.height }));
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  // Another device, or none: the free width starts again from the whole room.
  useEffect(() => setFitWidth(null), [device?.key]);

  const size = device ? deviceSize(device, landscape) : null;
  const scale = size ? fitScale(size, { width: space.width - MARGIN * 2, height: space.height - MARGIN * 2 }) : 1;
  // Fit keeps room for its edge's handle beside the page.
  const widest = Math.max(0, space.width - 16);
  const width = size ? Math.floor(size.width * scale) : Math.min(fitWidth ?? widest, widest);
  const height = size ? Math.floor(size.height * scale) : space.height;
  useBrowserPlacement(host.shell, place, tabId, view, { shown: shown && tabId !== null && width > 0 && height > 0, scale, deps: [width, height] });

  // Fit: the frame is centred, so its edge moves half as far as the width changes.
  const drag = useRef<{ x: number; width: number } | null>(null);
  const onDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    event.preventDefault();
    event.currentTarget.setPointerCapture(event.pointerId);
    drag.current = { x: event.clientX, width };
  };
  const onMove = (event: ReactPointerEvent<HTMLDivElement>) => {
    const start = drag.current;
    if (!start) return;
    setFitWidth(Math.max(240, Math.min(widest, start.width + (event.clientX - start.x) * 2)));
  };
  const onUp = (event: ReactPointerEvent<HTMLDivElement>) => {
    drag.current = null;
    if (event.currentTarget.hasPointerCapture(event.pointerId)) event.currentTarget.releasePointerCapture(event.pointerId);
  };
  const words = size ? scaleWords(scale) : null;
  return (
    <div className="cx-live-room" ref={room}>
      <div className={`cx-live-frame${device ? ' device' : ''}`} style={{ width, height }} data-device={device?.key ?? 'fit'}>
        <div className="cx-live-view" ref={view} />
        {!device && (
          <div className="cx-live-edge" role="separator" aria-orientation="vertical" aria-label="Page width"
            title="Drag to try the page at another width; double-click to fill the view"
            onPointerDown={onDown} onPointerMove={onMove} onPointerUp={onUp} onPointerCancel={onUp} onDoubleClick={() => setFitWidth(null)} />
        )}
      </div>
      {(label || words) && <span className="ap faint cx-live-caption">{[label, words].filter(Boolean).join(' · ')}</span>}
    </div>
  );
}

export function LiveSurface({ projectId, active, devices, device, landscape, allSizes, commenting, editing, paused, onTarget, elsewhere, remote }: {
  projectId: string;
  /** A member's app instead of this project's (opened from the mesh). */
  remote?: RemoteApp | null;
  /** The surface is in view (its pane in front, no menu or floating panel over it). */
  active: boolean;
  devices: readonly BrowserDevice[];
  device: string | null;
  landscape: boolean;
  allSizes: boolean;
  /** Comment is on: the page's picker runs while no pick waits for its comment. */
  commenting: boolean;
  /** Edit is on: the picker runs while nothing is selected (one size at a time). */
  editing: boolean;
  /** The picker waits (the person is opening something to comment on: "Pin after I open it"). */
  paused: boolean;
  /** What is shown now (null: no running page). */
  onTarget: (target: LiveTarget | null) => void;
  /** The Design view shows in its own window: this one steps back (`onBack` brings it here). */
  elsewhere: { onBack: () => void } | null;
}) {
  const client = useClient();
  const selection = useSelection();
  const { sessionId } = selection;
  const [defaultMode] = useShared<'ask' | 'auto'>('agents.defaultMode', 'auto');
  const [chosenId, setChosenId] = useShared<string | null>('design.preview', null);
  const [pick, setPick] = useShared<LivePick | null>('design.pick', null);
  const [, setMode] = useShared<string>('design.mode', 'look');
  const [box, setBox] = useState(false);
  const [hold, setHold] = useState(true);
  const [busy, setBusy] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [lines, setLines] = useState<string[]>([]);

  const previews = useQuery<Preview[]>(
    remote ? null : `preview.list:${projectId}`,
    async (c) => (await c.call<{ previews: Preview[] }>('preview.list', { project_id: projectId }))?.previews ?? [],
    { topics: ['preview.changed'], when: (_topic, data) => !data || typeof data !== 'object' || (data as { project_id?: string }).project_id === projectId },
  );
  const tabs = useQuery<BrowserTabsEvent>('browser.tabs', (c) => c.call<BrowserTabsEvent>('browser.tabs', {}), { topics: ['browser.tabs'] });

  // ─── a member's app: forwarded here by the mesh ───────────────────────────────────────────
  const [opened, setOpened] = useState<{ url: string; tab_id: string | null; path: string } | null>(null);
  const [openProblem, setOpenProblem] = useState<string | null>(null);
  const [openTry, setOpenTry] = useState(0);
  const remoteKey = remote ? `${remote.member}|${remote.preview_id}` : '';
  useEffect(() => {
    setOpened(null);
    setOpenProblem(null);
    if (!remote) return undefined;
    let gone = false;
    const { member, preview_id: previewOf } = remote;
    void client.call<{ url: string; enter_url: string; tab_id?: string; path: string }>('mesh.preview.open', { member, preview_id: previewOf })
      .then((made) => { if (!gone) setOpened({ url: made.url, tab_id: made.tab_id ?? null, path: made.path }); })
      .catch((cause) => { if (!gone) setOpenProblem(errorMessage(cause)); });
    return () => {
      gone = true;
      void client.call('mesh.preview.close', { member, preview_id: previewOf }).catch(() => undefined);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [remoteKey, openTry, client]);

  const list = remote ? [] : previews.data ?? [];
  const preview: Preview | null = remote
    ? { preview_id: remote.preview_id, name: remote.name, url: opened?.url ?? '', status: opened ? 'ready' : openProblem ? 'failed' : 'starting', tab_id: opened?.tab_id ?? null, note: openProblem }
    : list.find((item) => item.preview_id === chosenId) ?? list.find((item) => item.status === 'ready') ?? list[0] ?? null;
  const tabList = useMemo(() => tabs.data?.tabs ?? [], [tabs.data]);
  const owner = preview ? (remote ? `preview:${remote.member}/${preview.preview_id}` : `preview:${preview.preview_id}`) : '';
  const tabId = preview
    ? preview.tab_id ?? tabList.find((tab) => tab.owner === owner)?.tab_id ?? null
    : null;
  const tab: BrowserTab | null = tabList.find((item) => item.tab_id === tabId) ?? null;
  const ready = preview?.status === 'ready';
  const chosen = devices.find((item) => item.key === device) ?? null;
  const shown = active && ready && !elsewhere;

  // ─── the device ────────────────────────────────────────────────────────────────────────────
  // The preview's tab is laid out as the device chosen (or as itself in Fit).
  const wantDevice = allSizes ? null : device;
  const wantLandscape = wantDevice ? landscape : false;
  useEffect(() => {
    if (!tabId || !tab || allSizes) return;
    if ((tab.device ?? null) === wantDevice && (tab.landscape ?? false) === wantLandscape) return;
    void client.call('browser.emulate', { tab_id: tabId, device: wantDevice, landscape: wantLandscape }).catch((cause) => setProblem(errorMessage(cause)));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tabId, tab?.device, tab?.landscape, wantDevice, wantLandscape, allSizes]);

  // ─── All sizes: three tabs of the same page, kept on the same page ─────────────────────────
  const [allTabs, setAllTabs] = useState<Partial<Record<BarClass, string>>>({});
  const startUrl = useRef('');
  startUrl.current = tab?.url || preview?.url || '';
  const previewId = preview?.preview_id ?? null;
  useEffect(() => {
    if (!allSizes || !ready || !previewId || !startUrl.current) return undefined;
    let gone = false;
    const opened: string[] = [];
    void (async () => {
      for (const cls of ALL) {
        const stands = barDevice(devices, cls);
        if (!stands) continue;
        const made = await client.call<BrowserTab>('browser.open', { url: startUrl.current, background: true, owner: `design-all:${previewId}:${cls}` });
        if (gone) {
          void client.call('browser.close', { tab_id: made.tab_id }).catch(() => undefined);
          return;
        }
        opened.push(made.tab_id);
        await client.call('browser.emulate', { tab_id: made.tab_id, device: stands.key, landscape: false });
        if (gone) return;
        setAllTabs((current) => ({ ...current, [cls]: made.tab_id }));
      }
    })().catch((cause) => setProblem(errorMessage(cause)));
    return () => {
      gone = true;
      for (const id of opened) void client.call('browser.close', { tab_id: id }).catch(() => undefined);
      setAllTabs({});
    };
    // `devices` is read when All sizes opens; a change of the list does not reopen the tabs.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [allSizes, ready, previewId, client]);
  // Kept on the same page: a page that goes elsewhere takes the others with it.
  const seen = useRef(new Map<string, string>());
  const group = useMemo(() => (allSizes ? [tabId, ...ALL.map((cls) => allTabs[cls])].filter((id): id is string => Boolean(id)) : []), [allSizes, tabId, allTabs]);
  useEffect(() => {
    if (group.length < 2) {
      seen.current.clear();
      return;
    }
    const members = group.map((id) => tabList.find((item) => item.tab_id === id)).filter((item): item is BrowserTab => Boolean(item) && !item!.loading);
    const moved = members.find((item) => seen.current.has(item.tab_id) && seen.current.get(item.tab_id) !== item.url);
    for (const item of members) if (!seen.current.has(item.tab_id)) seen.current.set(item.tab_id, item.url);
    if (!moved) return;
    for (const item of members) {
      seen.current.set(item.tab_id, moved.url);
      if (item.tab_id !== moved.tab_id && item.url !== moved.url) void client.call('browser.navigate', { tab_id: item.tab_id, url: moved.url }).catch(() => undefined);
    }
  }, [group, tabList, client]);

  // ─── Comment: the page's picker ────────────────────────────────────────────────────────────
  const pickTabs = useMemo(() => (allSizes ? ALL.map((cls) => allTabs[cls]).filter((id): id is string => Boolean(id)) : tabId ? [tabId] : []), [allSizes, allTabs, tabId]);
  const picking = (commenting || (editing && !allSizes)) && shown && pick === null && !paused && pickTabs.length > 0;
  const tabUrl = tab?.url ?? '';
  const tabLoading = tab?.loading ?? false;
  useEffect(() => {
    onTarget(preview && tabId && ready && shown
      ? {
        projectId, previewId: preview.preview_id, previewName: preview.name, tabId, url: tabUrl, loading: tabLoading, device: tab?.device ?? null, landscape: tab?.landscape ?? false, allSizes,
        member: remote ? { node: remote.member, computer: remote.computer, role: remote.role } : null,
      }
      : null);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [projectId, preview?.preview_id, preview?.name, tabId, tabUrl, tabLoading, tab?.device, tab?.landscape, ready, shown, allSizes, remoteKey]);
  useEffect(() => () => onTarget(null), [onTarget]);
  const pickKey = pickTabs.join(',');
  // The picker leaves a page that loads again (a reload, the dev server's own refresh): it is put
  // in again. `rearm` counts those times.
  const [rearm, setRearm] = useState(0);
  const selfOff = useRef(0);
  useEffect(() => {
    if (!picking) return undefined;
    const ids = pickKey.split(',').filter(Boolean);
    for (const id of ids) {
      void client.call('browser.pick', { tab_id: id, on: true, hold, mode: box ? 'box' : 'point', ...(sessionId ? { session_id: sessionId } : {}) })
        .catch((cause) => setProblem(errorMessage(cause)));
    }
    return () => {
      selfOff.current = Date.now();
      for (const id of ids) void client.call('browser.pick', { tab_id: id, on: false }).catch(() => undefined);
    };
  }, [picking, pickKey, hold, box, sessionId, client, rearm]);
  useEvent('browser.picked', (_topic, data) => {
    const part = data as BrowserPicked | null;
    if (!part || typeof part.selector !== 'string' || !pickTabs.includes(part.tab_id)) return;
    const from = tabList.find((item) => item.tab_id === part.tab_id);
    setPick({ ...part, url: from?.url ?? '', device: from?.device ?? null, landscape: from?.landscape ?? false, preview_id: previewId, at: Date.now() });
  });
  // The picker ended with nothing picked. On a page that is loading again it is put back in;
  // otherwise the person pressed Escape in the page and left Comment.
  const wasPicking = useRef(new Map<string, boolean>());
  useEffect(() => {
    for (const id of pickTabs) {
      const item = tabList.find((other) => other.tab_id === id);
      const now = item?.picking ?? false;
      const before = wasPicking.current.get(id) ?? false;
      wasPicking.current.set(id, now);
      if (!before || now || !picking || Date.now() - selfOff.current < 1500) continue;
      // A page loading again is given its picker when it has loaded (below).
      if (!item?.loading) setMode('look');
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tabList]);
  // A page that finished loading while Comment waits for it gets its picker again.
  const loadingNow = pickTabs.some((id) => tabList.find((item) => item.tab_id === id)?.loading);
  const wasLoading = useRef(false);
  useEffect(() => {
    if (wasLoading.current && !loadingNow && picking) setRearm((count) => count + 1);
    wasLoading.current = loadingNow;
  }, [loadingNow, picking]);

  // ─── the app's progress ────────────────────────────────────────────────────────────────────
  const status = preview?.status ?? null;
  useEffect(() => {
    setLines([]);
    if (remote || !previewId || (status !== 'starting' && status !== 'failed')) return undefined;
    let stopped = false;
    let after: unknown;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const read = async () => {
      try {
        const result = await client.call<{ lines: string[]; next: unknown }>('preview.logs.read', { preview_id: previewId, ...(after !== undefined ? { after } : {}) });
        if (stopped) return;
        const fresh = Array.isArray(result?.lines) ? result.lines.filter((line): line is string => typeof line === 'string') : [];
        if (fresh.length > 0) setLines((current) => [...current, ...fresh].slice(-400));
        after = result?.next;
      } catch {
        // The lines come back with the next read, or with the app's next state.
      }
      if (!stopped && status === 'starting') timer = setTimeout(() => void read(), 1000);
    };
    void read();
    return () => {
      stopped = true;
      if (timer) clearTimeout(timer);
    };
  }, [previewId, status, client]);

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
  const runApp = () => void act('run', async () => {
    await client.call('preview.start.run', { project_id: projectId });
    await previews.refresh();
  });
  const fix = () => void act('fix', async () => {
    if (!preview) return;
    const session = await sessionFor(client, selection);
    await say(client, session, fixStart({ name: preview.name, lines: lines.slice(-40) }), defaultMode);
  });
  const openHere = () => void act('open', async () => {
    if (!preview) return;
    if (remote) {
      setOpenTry((count) => count + 1);
      return;
    }
    await client.call('browser.open', { url: preview.url, owner: `preview:${preview.preview_id}` });
    await tabs.refresh();
  });
  const reload = () => void act('reload', async () => {
    for (const id of allSizes ? pickTabs : tabId ? [tabId] : []) await client.call('browser.reload', { tab_id: id });
  });

  const previewItems: MenuItem[] = list.map((item) => ({
    key: item.preview_id,
    label: item.name,
    note: STATUS_WORDS[item.status] ?? item.status,
    selected: item.preview_id === preview?.preview_id,
    onSelect: () => setChosenId(item.preview_id),
  }));

  // ─── what is shown ─────────────────────────────────────────────────────────────────────────
  let body: ReactNode;
  if (elsewhere) {
    body = (
      <div className="cx-live-empty">
        <p className="empty-line">The Design view is open in its own window.</p>
        <button type="button" className="detent send" data-action="bring-back" onClick={elsewhere.onBack}>Bring it back here</button>
      </div>
    );
  } else if (remote && openProblem) {
    body = (
      <div className="cx-live-empty" role="alert">
        <p className="empty-line">{remote.name} from {remote.computer} could not be opened here: {openProblem}</p>
        <button type="button" className="detent send" data-action="open-again" onClick={() => setOpenTry((count) => count + 1)}>Try again</button>
      </div>
    );
  } else if (remote && !opened) {
    body = <p className="empty-line" role="status" aria-live="polite">Opening {remote.name} from {remote.computer}…</p>;
  } else if (!remote && previews.error && !previews.data) {
    body = <ServiceProblem service="preview" state={previews} className="empty-line" />;
  } else if (!remote && !previews.data) {
    body = <p className="empty-line">Looking for the project’s app…</p>;
  } else if (!preview || status === 'stopped') {
    body = (
      <div className="cx-live-empty">
        <p className="empty-line">{preview ? `${preview.name} is stopped.` : 'The app is not running.'}</p>
        <button type="button" className="detent send" data-action="run-app" disabled={busy !== null} onClick={runApp}>{busy === 'run' ? 'Starting…' : 'Run the app'}</button>
      </div>
    );
  } else if (status === 'starting') {
    body = (
      <div className="cx-live-progress" role="status" aria-live="polite">
        <span className="ap live">Starting {preview.name}…</span>
        <pre className="cx-live-lines">{lines.length > 0 ? lines.slice(-30).join('\n') : 'Waiting for the first words from the app…'}</pre>
      </div>
    );
  } else if (status === 'failed') {
    body = (
      <div className="notice contradiction cx-live-failed" role="alert">
        <span className="kindmark" />
        <span className="ap lbl">{preview.name} did not start</span>
        {preview.note && <p>{preview.note}</p>}
        <pre className="cx-live-lines">{lines.length > 0 ? lines.slice(-14).join('\n') : 'The app said nothing before it stopped.'}</pre>
        <div className="cx-design-acts">
          <button type="button" className="detent send" data-action="fix" disabled={busy !== null} onClick={fix}>{busy === 'fix' ? 'Sending…' : 'Fix this'}</button>
        </div>
      </div>
    );
  } else if (!tabId) {
    body = (
      <div className="cx-live-empty">
        <p className="empty-line">{preview.name} is running{preview.url ? ` at ${preview.url}` : ''}.</p>
        <button type="button" className="detent send" data-action="open-here" disabled={busy !== null || !preview.url} onClick={openHere}>{busy === 'open' ? 'Opening…' : 'Show it here'}</button>
      </div>
    );
  } else if (allSizes) {
    body = (
      <div className="cx-live-all">
        {ALL.map((cls) => {
          const stands = barDevice(devices, cls);
          return (
            <Framed key={cls} place={`design.all.${cls}`} tabId={allTabs[cls] ?? null} device={stands ?? null} landscape={false} shown={shown}
              label={stands ? `${stands.label}${allTabs[cls] ? '' : ' · opening…'}` : undefined} />
          );
        })}
      </div>
    );
  } else {
    body = <Framed place="design.live" tabId={tabId} device={chosen} landscape={landscape} shown={shown} label={chosen ? `${chosen.label}${landscape ? ' on its side' : ''}` : undefined} />;
  }

  return (
    <div className="cx-live" data-status={status ?? 'none'} data-all={allSizes ? 'true' : 'false'} data-picking={picking ? 'true' : 'false'}>
      <div className="cx-live-surface">{body}</div>
      {problem && <p className="inline-error" role="alert">{problem}</p>}
      {preview && !elsewhere && (
        <div className="cx-design-tray" data-tray="live">
          {list.length > 1
            ? <Menu label="App" value={preview.name} items={previewItems} className="cx-design-pick" />
            : <span className="ap">{preview.name}</span>}
          {remote && <span className="ap faint">from {remote.computer}</span>}
          {remote && opened && pathWords(opened.path) && (
            <span className="cx-badge ap" data-path={opened.path} title={opened.path === 'relay' ? 'Each request goes through a relay: the first load can be slow' : 'Reached straight across the network'}>{pathWords(opened.path)}</span>
          )}
          <span className={`ap ${ready ? 'origin' : status === 'failed' ? 'live' : 'faint'}`}>{STATUS_WORDS[status ?? ''] ?? status}</span>
          {tab?.load_error && <span className="ap faint" title={tab.load_error}>waiting for the app to answer…</span>}
          <span className="grow" />
          {editing && ready && (
            <span className="ap faint">{allSizes ? 'Edit works on one size at a time: pick a size above' : pick ? 'Double-click its text to rewrite it · drag the corner mark to move it' : 'Click a part to change it'}</span>
          )}
          {commenting && ready && (
            <>
              <span className="ap faint">{paused ? 'Open what you want to comment on, then press Pin it' : box ? 'Drag a box over an area' : 'Click a part · Shift adds · arrows step out and in'}</span>
              <div className="seg-set" role="group" aria-label="What to pick">
                <button type="button" aria-pressed={!box} title="Click one part of the page" onClick={() => setBox(false)}>Point</button>
                <button type="button" aria-pressed={box} title="Drag a box over an area of the page" onClick={() => setBox(true)}>Draw a box</button>
              </div>
              <button type="button" className="detent" data-action="hold" aria-pressed={hold} title={hold ? 'Let the page move again while you pick' : 'Hold moving things still while you pick'} onClick={() => setHold(!hold)}>Hold still</button>
            </>
          )}
          <button type="button" className="detent" data-action="reload" disabled={!ready || !tabId || busy !== null} title="Load the page again" onClick={reload}>Reload</button>
        </div>
      )}
    </div>
  );
}
