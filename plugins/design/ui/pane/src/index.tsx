/**
 * pane.design@1 — the Design view: one mockup of the project on its board, with Look, Comment and
 * Edit. The board is the design backend's own page (`<base_url>/board/<mockup_id>`), embedded in a
 * frame; so are the compare page and present mode. The pane and these pages talk through
 * `window.postMessage`, every message marked `cx: "design"` and taken only from the page server's
 * own origin and from the frame this pane holds. Around the board the pane draws what is the
 * app's: the bar (mode, mockups, screen, Options, From a page, Export, Approve), the comment rail,
 * the layers of the open screen, the tray of the project's parts, the project's styles, options,
 * versions, the project's mockups, and the compare with the built page. Which mockup is shown is
 * shared state (`design.mockup`), set by the conversation's Mockup entry, by Make a mockup in the
 * Browser view and by this pane's own list.
 *
 * Two surfaces share the bar (`design.surface`): the Board (the mockups, compare, present) and
 * Live (the project's app running, through the preview plugin, in a browser tab the browser lays
 * over the surface). The device bar sizes both: on Live the page is laid out as the device; on
 * the Board it picks which width of a screen is in view and offers that width when a screen lacks
 * it. Full window puts the view on the Stage (`layout.stage`, the workbench's); Own window opens it
 * in a window of its own for a second screen.
 *
 * The mesh (`mesh.tsx`): From the mesh lists what the person's other computers share (their
 * running apps and boards) and opens one with a click (shared state `design.remote`): a member's
 * app on the Live surface, a member's board read only (look and comment), with the others'
 * pointers and Follow. Share (in the bar) is one switch, "Let my mesh see this", and a guest's
 * link for a board, for a day or a week.
 */

import { useCallback, useEffect, useMemo, useRef, useState, type DragEvent } from 'react';
import {
  Menu,
  ServiceProblem,
  definePlugin,
  errorMessage,
  setShared,
  showPane,
  useClient,
  useEvent,
  useGround,
  useHost,
  useQuery,
  useSelection,
  useShared,
  type BrowserDevice,
  type BrowserTabsEvent,
  type MenuItem,
} from '@cortex/sdk';
import { DeviceBar } from './device-bar';
import { BAR, barDevice, classOf, sameScreen, screenClass, splitName, type BarClass } from './devices';
import { LiveSurface, type LivePick, type LiveTarget } from './live';
import { FromMeshRail, PresenceChips, ShareMenu, useBoardPresence } from './mesh';
import { LiveEdit } from './live-edit';
import { LiveRail } from './live-rail';
import { StyleStrip } from './StyleStrip';
import { CommentRail, CompareRail, HistoryRail, LayersRail, MockupsRail, StylesRail, type Draft } from './rails';
import { noteEdits, say, sessionFor, type HandEdit } from './say';
import { adaptScreen, handoffLine, reachLine, repeatedLine } from './texts';
import {
  fromBoard,
  fromCompare,
  isPresentEnd,
  localOrigin,
  type Artifact,
  type Changed,
  type CompareResult,
  type CompareTarget,
  type CompareView,
  type DesignComment,
  type FromBoard,
  type FromCompare,
  type LiveEditResult,
  type Mockup,
  type MockupDetail,
  type Mode,
  type OutlineNode,
  type Part,
  type RemoteShown,
  type Screen,
  type Styles,
  type ToBoard,
  type ToCompare,
  type Token,
} from './types';
import './design.css';

const MODES: ReadonlyArray<{ mode: Mode; label: string; title: string }> = [
  { mode: 'look', label: 'Look', title: 'See the screens' },
  { mode: 'comment', label: 'Comment', title: 'Click a part and say what you think' },
  { mode: 'edit', label: 'Edit', title: 'Move, resize and rewrite with the mouse' },
];

/** Hand edits are told to the conversation in runs: one note for what was done in this long. */
const NOTE_AFTER_MS = 4000;

const VIEWS: ReadonlyArray<{ view: CompareView; label: string; title: string }> = [
  { view: 'side', label: 'Side by side', title: 'The approved screen beside the built page' },
  { view: 'overlay', label: 'Overlay', title: 'The built page laid over the approved screen' },
  { view: 'swipe', label: 'Swipe', title: 'A divider to drag between the two' },
];

/** What a mockup is exported as (`design.export.run`); every screen goes into the files. */
const EXPORTS: ReadonlyArray<{ format: string; label: string; note: string }> = [
  { format: 'html', label: 'HTML', note: 'each screen as a page with its styles' },
  { format: 'png', label: 'PNG', note: 'a picture of each screen' },
  { format: 'pdf', label: 'PDF', note: 'the screens as pages of one document' },
  { format: 'svg', label: 'SVG', note: 'each screen as a drawing' },
  { format: 'tokens', label: 'Tokens', note: 'the colours, sizes and spaces as design tokens' },
  { format: 'design-md', label: 'DESIGN.md', note: 'the look described in words' },
  { format: 'project', label: 'Save into the project', note: 'a copy inside the repository' },
];

/** The names of options made as plain copies, for the person to change by hand. */
const COPY_NAMES = ['A', 'B', 'C'];

type Side = 'auto' | 'styles' | 'history' | 'layers' | 'mockups' | 'mesh' | null;

/** Which surface the view shows: the mockups' board, or the app running. */
type Surface = 'board' | 'live';

/** An option's short name for its button: `A` of `A · cards`. */
function optionName(name: string): string {
  const short = name.split(/\s+[·:–-]\s+/)[0]?.trim();
  return short || name;
}

function DesignPane({ active }: { active?: boolean }) {
  const client = useClient();
  const host = useHost();
  const selection = useSelection();
  const { projectId, sessionId, project, node } = selection;
  const ground = useGround();
  const [wanted, setWanted] = useShared<string | null>('design.mockup', null);
  const [mode, setMode] = useShared<Mode>('design.mode', 'look');
  const [compare, setCompare] = useShared<CompareTarget | null>('design.compare', null);
  const [defaultMode] = useShared<'ask' | 'auto'>('agents.defaultMode', 'auto');
  const [surfaceState, setSurface] = useShared<Surface>('design.surface', 'board');
  const [device, setDevice] = useShared<string | null>('design.device', null);
  const [landscape, setLandscape] = useShared<boolean>('design.landscape', false);
  const [allSizes, setAllSizes] = useShared<boolean>('design.allSizes', false);
  const [livePick, setLivePick] = useShared<LivePick | null>('design.pick', null);
  const [pickPaused] = useShared<boolean>('design.pickPaused', false);
  const [liveTarget, setLiveTarget] = useState<LiveTarget | null>(null);
  // What is shown from another computer: a member's board, or a member's running app.
  const [remote, setRemote] = useShared<RemoteShown | null>('design.remote', null);
  const remoteBoard = remote?.kind === 'board' ? remote : null;
  const remoteApp = remote?.kind === 'app' ? remote : null;
  const readOnly = remoteBoard !== null;
  const [stage] = useShared<boolean>('layout.stage', false);
  const [fullScreen] = useShared<boolean>('layout.fullScreen', false);
  const [windows] = useShared<string[]>('layout.windows', []);
  const [overlay] = useShared<boolean>('overlay.open', false);
  const [menuOpen, setMenuOpen] = useState(false);
  // This view in a window of its own (a second screen), or the main window's while one is open.
  const ownWindow = host.shell?.windowView === 'design';
  const openElsewhere = !ownWindow && Array.isArray(windows) && windows.includes('design');

  const [screenId, setScreenId] = useState<string | null>(null);
  const [ready, setReady] = useState(false);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [hot, setHot] = useState<string | null>(null);
  const [undo, setUndo] = useState({ can_undo: false, can_redo: false });
  const [side, setSide] = useState<Side>('auto');
  const [optionsOpen, setOptionsOpen] = useState<boolean | null>(null);
  const [checked, setChecked] = useState<CompareResult | null>(null);
  const [checking, setChecking] = useState(false);
  const [checkProblem, setCheckProblem] = useState<string | null>(null);
  const [difference, setDifference] = useState(-1);
  const [view, setView] = useState<CompareView>('side');
  // What the board reports about itself: the number on each pin and the comments that lost their
  // part, the open screen's outline, and the parts selected in Edit.
  const [pins, setPins] = useState<{ numbers: Map<string, number>; orphaned: Set<string> } | null>(null);
  const [outline, setOutline] = useState<{ screen_id: string; nodes: OutlineNode[] } | null>(null);
  const [selected, setSelected] = useState<string[]>([]);
  const [presenting, setPresenting] = useState<string | null>(null);
  const [exported, setExported] = useState<string[]>([]);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  // ─── what is shown ─────────────────────────────────────────────────────────────────────────
  const list = useQuery<Mockup[]>(
    projectId ? `design.mockup.list:${projectId}` : null,
    async (c) => (await c.call<{ mockups: Mockup[] }>('design.mockup.list', { project_id: projectId }))?.mockups ?? [],
    { topics: ['design.changed'] },
  );
  const mockups = useMemo(() => [...(list.data ?? [])].sort((a, b) => b.updated_ms - a.updated_ms), [list.data]);
  const newest = mockups[0]?.id ?? null;
  const shownId = projectId ? wanted ?? newest : null;
  const detail = useQuery<MockupDetail>(
    shownId ? `design.mockup.get:${shownId}` : null,
    (c) => c.call<MockupDetail>('design.mockup.get', { mockup_id: shownId }),
    { topics: ['design.changed'], when: (_topic, data) => (data as Changed | null)?.mockup_id === shownId },
  );
  const styles = useQuery<Styles>(
    projectId ? `design.styles.read:${projectId}` : null,
    (c) => c.call<Styles>('design.styles.read', { project_id: projectId }),
  );
  const tabs = useQuery<BrowserTabsEvent>('browser.tabs', (c) => c.call<BrowserTabsEvent>('browser.tabs', {}), { topics: ['browser.tabs'] });
  // The project's running apps: Publish is the primary act once it has one.
  const previewList = useQuery<Array<{ preview_id: string }>>(
    projectId && !node ? `preview.list:${projectId}` : null,
    async (c) => (await c.call<{ previews: Array<{ preview_id: string }> }>('preview.list', { project_id: projectId }))?.previews ?? [],
    { topics: ['preview.changed'], when: (_topic, data) => !data || typeof data !== 'object' || (data as { project_id?: string }).project_id === projectId },
  );
  const hasPreview = (previewList.data?.length ?? 0) > 0;
  const deviceList = useQuery<BrowserDevice[]>('browser.devices', async (c) => (await c.call<{ devices: BrowserDevice[] }>('browser.devices', {}))?.devices ?? []);
  const devices = useMemo(() => deviceList.data ?? [], [deviceList.data]);
  const chosenDevice = devices.find((item) => item.key === device) ?? null;
  // Live needs a project on this computer (its app runs here), or a member's app from the mesh;
  // elsewhere the board is all there is.
  const surface: Surface = surfaceState === 'live' && (remoteApp !== null || (Boolean(projectId) && !node)) ? 'live' : 'board';
  const live = surface === 'live';

  // A mockup of another project (the selection moved on) or one that is gone: back to this
  // project's newest. The list is the project's own, so a mockup in it is never put aside.
  const listed = Boolean(list.data?.some((item) => item.id === wanted));
  const foreign = Boolean(wanted) && Boolean(projectId) && list.data !== undefined && !listed && !detail.loading
    && (detail.data ? detail.data.mockup.project_id !== projectId : Boolean(detail.error) && detail.errorCode !== 'unavailable');
  useEffect(() => {
    if (!foreign) return;
    if (compare && compare.mockup_id === wanted) setCompare(null);
    setWanted(newest);
    // The setters are the store's own and stable.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [foreign, newest, wanted]);
  useEvent('design.changed', (_topic, data) => {
    const change = data as Changed | null;
    if (change?.kind === 'deleted' && !change.screen_id && change.mockup_id === wanted) setWanted(null);
  });
  // A compare was asked for (a plan's screen check): its mockup is the one shown.
  // The compare page measures as soon as it opens, and says so (`comparing`, then `compared`).
  useEffect(() => {
    if (compare && compare.mockup_id !== wanted) setWanted(compare.mockup_id);
    if (compare) setPresenting(null);
    // A compare is shown on the board.
    if (compare) setSurface('board');
    setChecked(null);
    setChecking(false);
    setCheckProblem(null);
    setDifference(-1);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [compare?.mockup_id, compare?.screen_id, compare?.url]);

  // A member's board: its mockup through the mesh (`design.boards.get` there), its pages through
  // this computer's own page server (`design.server`), which proxies them.
  const server = useQuery<{ base_url: string }>(remoteBoard ? 'design.server' : null, (c) => c.call<{ base_url: string }>('design.server', {}));
  const remoteDetail = useQuery<MockupDetail>(
    remoteBoard ? `design.boards.get:${remoteBoard.member}:${remoteBoard.mockup_id}` : null,
    (c) => c.call<MockupDetail>('mesh.service.call', { node: remoteBoard!.member, method: 'design.boards.get', params: { mockup_id: remoteBoard!.mockup_id } }),
    { topics: ['design.boards.changed'], when: (_topic, data) => (data as Changed | null)?.mockup_id === remoteBoard?.mockup_id },
  );
  const data = remoteBoard
    ? (remoteDetail.data && remoteDetail.data.mockup.id === remoteBoard.mockup_id ? remoteDetail.data : undefined)
    : detail.data && detail.data.mockup.id === shownId ? detail.data : undefined;
  const mockup = data?.mockup;
  const screens = useMemo(() => [...(data?.screens ?? [])].sort((a, b) => a.order - b.order), [data?.screens]);
  const versions = useMemo(() => [...(data?.versions ?? [])].sort((a, b) => b.n - a.n), [data?.versions]);
  const comments = useMemo(() => [...(data?.comments ?? [])].sort((a, b) => a.created_ms - b.created_ms), [data?.comments]);
  const baseUrl = remoteBoard
    ? (typeof server.data?.base_url === 'string' ? server.data.base_url.replace(/\/+$/, '') : undefined)
    : typeof data?.base_url === 'string' ? data.base_url.replace(/\/+$/, '') : undefined;
  const origin = useMemo(() => localOrigin(baseUrl), [baseUrl]);
  const screen: Screen | undefined = screens.find((item) => item.id === screenId) ?? screens[0];
  const frozen = mockup !== undefined && mockup.status === 'approved' && (mockup.approved_version == null || mockup.approved_version === mockup.version);
  const theme = ground === 'page' ? 'light' : 'dark';
  const boardSrc = remoteBoard
    ? (mockup && baseUrl && origin ? `${baseUrl}/board/${encodeURIComponent(mockup.id)}?member=${encodeURIComponent(remoteBoard.member)}&theme=${theme}` : null)
    : mockup && baseUrl && origin && !node ? `${baseUrl}/board/${encodeURIComponent(mockup.id)}?theme=${theme}` : null;
  // The compare in view: the one asked for, once its mockup is the one shown.
  const target: CompareTarget | null = compare !== null && mockup !== undefined && compare.mockup_id === mockup.id && boardSrc !== null ? compare : null;
  const comparing = target !== null;
  // `session` names the conversation whose browser tabs the comparison opens (an opaque local id).
  const compareSrc = target && baseUrl
    ? `${baseUrl}/compare/${encodeURIComponent(target.mockup_id)}/${encodeURIComponent(target.screen_id)}?url=${encodeURIComponent(target.url)}&theme=${theme}${sessionId ? `&session=${encodeURIComponent(sessionId)}` : ''}`
    : null;
  const compared = target ? screens.find((item) => item.id === target.screen_id) : undefined;
  // Present mode: the mockup's screens one after another, in the design backend's own page.
  const presentSrc = presenting !== null && mockup !== undefined && presenting === mockup.id && boardSrc !== null && baseUrl && !comparing
    ? `${baseUrl}/present/${encodeURIComponent(mockup.id)}?theme=${theme}`
    : null;
  const showing = presentSrc !== null;

  // Another mockup: nothing of the last one's stays (its draft, its selection, its trays).
  useEffect(() => {
    setScreenId(null);
    setDraft(null);
    setHot(null);
    setSide((current) => (current === 'mockups' ? current : 'auto'));
    setOptionsOpen(null);
    setExported([]);
    setError(null);
    setPresenting((current) => (current === shownId ? current : null));
  }, [shownId]);
  // Another thing from the mesh: nothing of the last one's stays either.
  const remoteKey = remote ? `${remote.kind}:${remote.member}:${remote.kind === 'board' ? remote.mockup_id : remote.preview_id}` : '';
  useEffect(() => {
    setScreenId(null);
    setDraft(null);
    setHot(null);
    setError(null);
    if (remote?.kind === 'board' && mode === 'edit') setMode('look');
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [remoteKey]);

  // ─── the board ─────────────────────────────────────────────────────────────────────────────
  const frame = useRef<HTMLIFrameElement>(null);
  const post = useCallback((message: ToBoard) => {
    const board = frame.current?.contentWindow;
    if (board && origin) board.postMessage({ cx: 'design', ...message }, origin);
  }, [origin]);
  const compareFrame = useRef<HTMLIFrameElement>(null);
  const presentFrame = useRef<HTMLIFrameElement>(null);
  const postCompare = useCallback((message: ToCompare) => {
    const page = compareFrame.current?.contentWindow;
    if (page && origin) page.postMessage({ cx: 'design', ...message }, origin);
  }, [origin]);
  // A board that loads again (another mockup, the other ground) says `ready` again, and reports
  // its pins, its outline and its selection again.
  useEffect(() => {
    setReady(false);
    setUndo({ can_undo: false, can_redo: false });
    setPins(null);
    setOutline(null);
    setSelected([]);
  }, [boardSrc]);
  useEffect(() => {
    if (ready) post({ type: 'mode', mode });
  }, [ready, mode, post]);
  // Outside Edit nothing is selected on the board.
  useEffect(() => {
    if (mode !== 'edit') setSelected([]);
  }, [mode]);
  useEffect(() => {
    postCompare({ type: 'view', view });
  }, [view, postCompare, compareSrc]);

  const act = async (name: string, run: () => Promise<unknown>) => {
    setBusy(name);
    setError(null);
    try {
      await run();
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(null);
    }
  };
  /** After a change made here: the board draws it, and the pane reads the mockup again. */
  const changed = async () => {
    post({ type: 'refresh' });
    await Promise.all(remoteBoard ? [remoteDetail.refresh()] : [detail.refresh(), list.refresh()]);
  };

  // Together on the board in view: the others' pointers, ours sent, Follow; a member's board is
  // followed (its events and presence) and drawn again when it changes there.
  const presence = useBoardPresence({
    mockupId: boardSrc && mockup ? mockup.id : null,
    member: remoteBoard?.member ?? '',
    post,
    onChanged: () => {
      post({ type: 'refresh' });
      void remoteDetail.refresh();
    },
  });

  // Hand edits, told to the conversation in runs. Each is kept with the mockup it was made on, so
  // a run is written whole even when the view has moved on.
  const edits = useRef<HandEdit[]>([]);
  const editTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const tell = useRef({ client, host });
  tell.current = { client, host };
  const flushEdits = useCallback(() => {
    if (editTimer.current) clearTimeout(editTimer.current);
    editTimer.current = null;
    const run = edits.current;
    edits.current = [];
    const first = run[0];
    if (!first) return;
    // One note per mockup and conversation (a run is nearly always one of each).
    const same = run.filter((edit) => edit.mockupId === first.mockupId && edit.sessionId === first.sessionId);
    const rest = run.filter((edit) => !same.includes(edit));
    void noteEdits(tell.current.client, same).catch((cause) => tell.current.host.notify(`The conversation was not told about your edits: ${errorMessage(cause)}`));
    if (rest.length > 0) {
      edits.current = rest;
      flushEdits();
    }
  }, []);
  useEffect(() => flushEdits, [flushEdits]);

  const ask = async (message: Extract<FromBoard, { type: 'ask' }>) => {
    if (!mockup) return;
    flushEdits();
    const session = await sessionFor(client, selection);
    const on = screens.find((item) => item.id === message.screen_id);
    const where = message.part
      ? `About part ${message.part} of the screen "${on?.name ?? message.screen_id}" (screen:${mockup.id}/${message.screen_id}) in the mockup "${mockup.title}":`
      : `About the screen "${on?.name ?? message.screen_id}" (screen:${mockup.id}/${message.screen_id}) in the mockup "${mockup.title}":`;
    await say(client, session, `${where}\n${message.text}`, defaultMode);
  };

  // The newest closure handles the board's messages; the listener itself stays for the origin.
  const handle = useRef<(message: FromBoard) => void>(() => undefined);
  handle.current = (message) => {
    switch (message.type) {
      case 'ready':
        if (!message.mockup_id || message.mockup_id === mockup?.id) setReady(true);
        break;
      case 'selection':
        if (message.screen_id) setScreenId(message.screen_id);
        setSelected(message.parts.map((part) => part.part));
        break;
      case 'comment_cancel':
        setDraft(null);
        break;
      case 'comments':
        setPins({ numbers: new Map(message.pins.map((pin) => [pin.comment_id, pin.n])), orphaned: new Set(message.orphaned) });
        break;
      case 'outline':
        setOutline({ screen_id: message.screen_id, nodes: message.nodes });
        break;
      case 'comment_draft':
        setDraft({ screen_id: message.screen_id, part: message.part, selector: message.selector, box: message.box });
        setHot(null);
        setSide('auto');
        if (mode !== 'comment') setMode('comment');
        break;
      case 'comment_open':
        setHot(message.comment_id);
        setSide('auto');
        if (mode !== 'comment') setMode('comment');
        break;
      case 'edited': {
        const to = sessionId ?? mockup?.session_id ?? null;
        if (mockup && to && message.summary) {
          edits.current.push({
            sessionId: to,
            mockupId: mockup.id,
            title: mockup.title,
            screenId: message.screen_id,
            screen: screens.find((item) => item.id === message.screen_id)?.name ?? message.screen_id,
            version: message.version || mockup.version,
            summary: message.summary,
          });
          if (!editTimer.current) editTimer.current = setTimeout(flushEdits, NOTE_AFTER_MS);
        }
        void detail.refresh();
        break;
      }
      case 'ask':
        void act('ask', () => ask(message));
        break;
      case 'history':
        setUndo({ can_undo: message.can_undo, can_redo: message.can_redo });
        break;
      case 'pointer':
        presence.send(message.data);
        break;
    }
  };
  const handleCompare = useRef<(message: FromCompare) => void>(() => undefined);
  handleCompare.current = (message) => {
    switch (message.type) {
      case 'comparing':
        setChecking(true);
        setCheckProblem(null);
        // A page that just loaded shows the two side by side: it is told the view in use.
        postCompare({ type: 'view', view });
        break;
      case 'compared':
        setChecking(false);
        setCheckProblem(null);
        setChecked(message.result);
        setDifference(-1);
        break;
      case 'compare_failed':
        setChecking(false);
        setCheckProblem(message.text || 'The built page could not be compared.');
        break;
      case 'difference':
        setDifference(message.index);
        break;
    }
  };
  useEffect(() => {
    if (!origin) return undefined;
    const onMessage = (event: MessageEvent) => {
      // Only the pages this pane embeds, from the design backend's own origin; each frame's
      // messages are read as that page's and as nothing else.
      const source = event.source;
      if (event.origin !== origin || !source) return;
      if (source === frame.current?.contentWindow) {
        const message = fromBoard(event.data);
        if (message) handle.current(message);
      } else if (source === compareFrame.current?.contentWindow) {
        const message = fromCompare(event.data);
        if (message) handleCompare.current(message);
      } else if (source === presentFrame.current?.contentWindow) {
        if (isPresentEnd(event.data)) setPresenting(null);
      }
    };
    window.addEventListener('message', onMessage);
    return () => window.removeEventListener('message', onMessage);
  }, [origin]);

  // ─── what the person does ──────────────────────────────────────────────────────────────────
  const pickMode = (next: Mode) => {
    setMode(next);
    setSide('auto');
    if (next !== 'comment') setDraft(null);
  };
  const focusScreen = (id: string) => {
    setScreenId(id);
    post({ type: 'focus', screen_id: id });
  };
  // The device bar on the board: the board hears the width, and the open screen's version at the
  // device's width comes into view. Only a change of device moves it (a screen picked by hand stays).
  const screenNow = useRef<{ screen: Screen | undefined; screens: Screen[] }>({ screen: undefined, screens: [] });
  screenNow.current = { screen, screens };
  useEffect(() => {
    if (live || !ready) return;
    post({ type: 'width', width: chosenDevice ? (landscape ? chosenDevice.height : chosenDevice.width) : null });
    const open = screenNow.current.screen;
    if (!chosenDevice || !open) return;
    const cls = classOf(chosenDevice);
    const match = sameScreen(screenNow.current.screens, open).find((item) => screenClass(item) === cls);
    if (match && match.id !== open.id) focusScreen(match.id);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [device, landscape, live, ready]);
  // A screen that has no version for the device's kind is offered one.
  const wantClass: BarClass | null = !live && chosenDevice ? classOf(chosenDevice) : null;
  const lacking: BarClass | null = wantClass && screen && !screen.option_of && !sameScreen(screens, screen).some((item) => screenClass(item) === wantClass) ? wantClass : null;
  const addVersion = (cls: BarClass) => void act(`add:${cls}`, async () => {
    if (!mockup || !screen) return;
    flushEdits();
    const stands = chosenDevice && classOf(chosenDevice) === cls ? chosenDevice : barDevice(devices, cls);
    const kind = BAR.find((item) => item.cls === cls)?.label.toLowerCase() ?? cls;
    if (!stands) throw new Error(`No ${kind} size is known to the browser.`);
    const read = await client.call<{ html: string; css: string }>('design.screen.read', { mockup_id: mockup.id, screen_id: screen.id });
    const name = `${splitName(screen.name).base} · ${stands.width}`;
    const made = await client.call<{ screen: Screen }>('design.screen.write', {
      mockup_id: mockup.id, name, html: read.html, css: read.css, width: stands.width, height: stands.height, by: 'user', note: `A ${kind} version of ${screen.name}`,
    });
    await changed();
    focusScreen(made.screen.id);
    const session = await sessionFor(client, selection);
    await say(client, session, adaptScreen({ screen: name, mockupId: mockup.id, screenId: made.screen.id, mockup: mockup.title, device: kind, width: stands.width }), defaultMode);
  });
  const approve = () => void act('approve', async () => {
    if (!mockup) return;
    flushEdits();
    await client.call('design.approve', { mockup_id: mockup.id });
    await changed();
  });
  const capture = (tabId: string) => void act('capture', async () => {
    if (!projectId) throw new Error('Open a project first.');
    const made = await client.call<{ mockup: Mockup; screen: Screen }>('design.capture.run', { project_id: projectId, tab_id: tabId, ...(sessionId ? { session_id: sessionId } : {}) });
    setCompare(null);
    setMode('look');
    setWanted(made.mockup.id);
    await list.refresh();
  });
  const keepOption = (option: Screen) => void act(`use:${option.id}`, async () => {
    if (!mockup) return;
    await client.call('design.option.use', { mockup_id: mockup.id, screen_id: option.id });
    setOptionsOpen(null);
    await changed();
  });
  const askOptions = () => void act('options', async () => {
    if (!mockup || !screen) return;
    flushEdits();
    const session = await sessionFor(client, selection);
    await say(client, session, `Show me three options for the screen "${screen.name}" (screen:${mockup.id}/${screen.id}) of the mockup "${mockup.title}".`, defaultMode);
  });
  const place = (part: Part) => {
    if (part.html) post({ type: 'insert_part', name: part.name, html: part.html });
  };
  const restore = (n: number) => void act(`restore:${n}`, async () => {
    if (!mockup) return;
    await client.call('design.version.restore', { mockup_id: mockup.id, n });
    await changed();
  });
  // The compare page runs the comparison (`design.compare.run`) and reports it; here it is asked to.
  // `checking` follows the page's own word (`comparing`), so a page that is still loading and did
  // not hear the request leaves the button live.
  const checkAgain = () => {
    if (!target || checking) return;
    setCheckProblem(null);
    postCompare({ type: 'check', ...(sessionId ? { session_id: sessionId } : {}) });
  };
  const showDifference = (index: number) => {
    setDifference(index);
    postCompare({ type: 'show_difference', index });
  };
  const copyOptions = () => void act('copies', async () => {
    if (!mockup || !screen) return;
    flushEdits();
    await client.call('design.option.create', { mockup_id: mockup.id, screen_id: screen.id, names: COPY_NAMES });
    setOptionsOpen(null);
    await changed();
  });
  const applyToken = (token: Token) => post({ type: 'apply_style', kind: token.kind, name: token.name, value: token.value });

  // The project's mockups: open, present, delete, import, export.
  const openMockup = (item: Mockup) => {
    setCompare(null);
    setPresenting(null);
    setRemote(null);
    setWanted(item.id);
  };
  // One click from the mesh: a member's app on Live, a member's board on the Board.
  const openRemote = (what: RemoteShown) => {
    flushEdits();
    setCompare(null);
    setPresenting(null);
    setRemote(what);
    setSurface(what.kind === 'app' ? 'live' : 'board');
    if (what.kind === 'board' && mode === 'edit') setMode('look');
  };
  const present = (item: Mockup) => {
    flushEdits();
    setSurface('board');
    setCompare(null);
    setWanted(item.id);
    setPresenting(item.id);
  };
  const deleteMockup = (item: Mockup) => void act(`delete:${item.id}`, async () => {
    await client.call('design.mockup.delete', { mockup_id: item.id });
    if (compare && compare.mockup_id === item.id) setCompare(null);
    await list.refresh();
    if (wanted === item.id || shownId === item.id) setWanted(null);
  });
  const importFile = (path: string) => void act('import', async () => {
    if (!projectId) throw new Error('Open a project first.');
    // A design file makes a mockup; a token file (`tokens`, `DESIGN.md`) sets the project's tokens.
    const made = await client.call<{ mockup?: Mockup; tokens?: number; parts?: number; notes?: string[] }>('design.import.run', { project_id: projectId, path });
    if (!made?.mockup) {
      const tokens = made?.tokens ?? 0;
      host.notify(`Read ${tokens} token${tokens === 1 ? '' : 's'} into the project's styles.`);
      await styles.refresh();
      return;
    }
    setCompare(null);
    setMode('look');
    setSide('auto');
    setWanted(made.mockup.id);
    await list.refresh();
  });
  const shell = host.shell;
  const pickImport = shell
    ? () => void shell.pickFile('Import a design file as a mockup').then((path) => { if (path) importFile(path); })
    : null;
  const exportAs = (format: string) => void act(`export:${format}`, async () => {
    if (!mockup) return;
    flushEdits();
    const result = await client.call<{ paths: string[] }>('design.export.run', { mockup_id: mockup.id, format });
    const paths = Array.isArray(result?.paths) ? result.paths : [];
    setExported(paths);
    setSide('history');
    const files = `${paths.length} file${paths.length === 1 ? '' : 's'}`;
    host.notify(format === 'project' ? `Saved into the project: ${files}.` : `Exported ${files}.`);
  });

  // Comments.
  const saveDraft = (text: string) => void act('comment', async () => {
    if (!mockup || !draft) return;
    const comment = { mockup_id: mockup.id, screen_id: draft.screen_id, part: draft.part, selector: draft.selector, box: draft.box, text };
    if (remoteBoard) await client.call('mesh.service.call', { node: remoteBoard.member, method: 'design.boards.comment.send', params: comment });
    else await client.call('design.comment.create', comment);
    // The board's pending pin gives way to the comment's own when the board reads it (`refresh`).
    setDraft(null);
    await changed();
  });
  const cancelDraft = () => {
    setDraft(null);
    post({ type: 'comment_cancel' });
  };
  const editComment = (comment: DesignComment, change: { text?: string; state?: string }) => void act(`comment:${comment.id}`, async () => {
    await client.call('design.comment.edit', { comment_id: comment.id, ...change });
    await changed();
  });
  const deleteComment = (comment: DesignComment) => void act(`comment:${comment.id}`, async () => {
    await client.call('design.comment.delete', { comment_id: comment.id });
    if (hot === comment.id) setHot(null);
    await changed();
  });
  // A press on a comment in the rail lights its pin up on the board and brings it into view.
  const showComment = (comment: DesignComment) => {
    setHot(comment.id);
    setScreenId(comment.screen_id);
    post({ type: 'comment_focus', comment_id: comment.id });
  };
  const sendComments = () => void act('send', async () => {
    if (!mockup) return;
    flushEdits();
    const session = await sessionFor(client, selection);
    const result = await client.call<{ sent: number }>('design.comment.send', { mockup_id: mockup.id, session_id: session.id, mode: defaultMode });
    host.notify(result.sent === 1 ? 'Sent 1 comment to Cortex.' : `Sent ${result.sent} comments to Cortex.`);
    await changed();
  });

  // ─── options, rails and trays ──────────────────────────────────────────────────────────────
  // Options of one screen are the screens made as its options; the group in view is the open screen's.
  const options = useMemo(() => {
    const of = screens.filter((item) => item.option_of);
    if (of.length === 0) return [];
    const group = screen?.option_of ?? of.find((item) => item.option_of === screen?.id)?.option_of ?? of[0]!.option_of;
    return of.filter((item) => item.option_of === group);
  }, [screens, screen]);
  const fromPage = versions.some((version) => version.by === 'capture');
  const local = Boolean(projectId) && !node;
  const rail: 'compare' | 'comments' | 'styles' | 'history' | 'layers' | 'mockups' | 'mesh' | null = showing ? null
    : side === 'mesh' ? 'mesh'
      : live ? null
    : readOnly ? (mockup && boardSrc !== null && mode === 'comment' ? 'comments' : null)
    : comparing ? 'compare'
      : side === 'mockups' ? (local ? 'mockups' : null)
        : !mockup || boardSrc === null ? null
          : side === 'styles' || side === 'history' ? side
            : side === 'layers' && mode === 'edit' ? 'layers'
              : mode === 'comment' ? 'comments'
                : side !== null && fromPage ? 'styles' : null;
  // The numbers on the rail are the numbers on the pins: the board's own, and until it has
  // reported them, the same count (comments not resolved, in the order they were made).
  const numbers = useMemo(() => {
    if (pins) return pins.numbers;
    return new Map(comments.filter((comment) => comment.state !== 'resolved').map((comment, index) => [comment.id, index + 1]));
  }, [pins, comments]);
  const orphaned = useMemo(() => pins?.orphaned ?? new Set<string>(), [pins]);
  const tray: 'compare' | 'options' | 'parts' | 'state' | 'remote' = readOnly ? 'remote'
    : comparing ? 'compare'
    : optionsOpen === true ? 'options'
      : mode === 'edit' ? 'parts'
        : optionsOpen === null && options.length > 0 ? 'options' : 'state';
  const artifacts = useQuery<Artifact[]>(
    rail === 'history' ? `tools.artifact.list:${sessionId ?? ''}` : null,
    async (c) => (await c.call<{ artifacts: Artifact[] }>('tools.artifact.list', sessionId ? { session_id: sessionId } : {}))?.artifacts ?? [],
  );
  const readStyles = () => void act('styles', async () => {
    if (!projectId) return;
    await client.call('design.styles.read', { project_id: projectId, refresh: true });
    await styles.refresh();
  });

  const openComments = comments.filter((comment) => comment.state === 'open').length;
  const exportItems: MenuItem[] = EXPORTS.map((item) => ({
    key: item.format,
    label: item.label,
    note: item.note,
    disabled: busy !== null,
    onSelect: () => exportAs(item.format),
  }));
  const screenItems: MenuItem[] = screens.map((item) => ({
    key: item.id,
    label: item.name,
    ...(item.option_of ? { note: 'an option' } : {}),
    selected: item.id === screen?.id,
    onSelect: () => focusScreen(item.id),
  }));
  const pages = tabs.data?.tabs ?? [];
  const pageItems: MenuItem[] = pages.length > 0
    ? pages.map((tab) => ({ key: tab.tab_id, label: tab.title || tab.url || 'New tab', note: tab.url, disabled: busy === 'capture', onSelect: () => capture(tab.tab_id) }))
    : [{ key: 'browser', label: 'Open a page in Browser', note: 'Then make a mockup of it from here or from its bar.', onSelect: () => showPane('browser') }];

  const partList = styles.data?.parts ?? [];
  const usable = mockup !== undefined && boardSrc !== null && !showing && !live;
  // A design file let go on the view (not on the board, which takes pictures itself) is imported.
  const droppedFile = (event: DragEvent<HTMLDivElement>) => local && Boolean(shell?.pathForFile) && [...event.dataTransfer.types].includes('Files');
  // Zoom has three detents and no number: nearer, farther, everything in view.
  const zoom = (
    <div className="cx-design-zoom" role="group" aria-label="Zoom">
      <button type="button" className="detent" data-action="zoom-out" disabled={!ready} title="Step back: see more of the board" onClick={() => post({ type: 'zoom', to: 'out' })}>Out</button>
      <button type="button" className="detent" data-action="zoom-in" disabled={!ready} title="Step closer" onClick={() => post({ type: 'zoom', to: 'in' })}>In</button>
      <button type="button" className="detent" data-action="fit" disabled={!ready} title="Bring every screen into view" onClick={() => post({ type: 'zoom', to: 'fit' })}>Fit</button>
    </div>
  );

  // ─── the surface, the device and the room ──────────────────────────────────────────────────
  const pickSurface = (next: Surface) => {
    setSurface(next);
    // The other surface is this computer's own again.
    if ((next === 'live' && remoteBoard) || (next === 'board' && remoteApp)) setRemote(null);
    if (next === 'live') {
      setPresenting(null);
      setCompare(null);
    }
    if (next === 'board') setAllSizes(false);
  };
  const chooseDevice = (key: string | null) => {
    setDevice(key);
    setAllSizes(false);
    if (!key) setLandscape(false);
  };
  const toggleStage = () => {
    if (stage) {
      if (fullScreen) void host.shell?.setFullScreen?.(false).catch(() => false);
      setShared('layout.stageFromFullScreen', false);
      setShared('layout.talk', false);
      setShared('layout.stage', false);
      return;
    }
    showPane('design');
    setShared('layout.stage', true);
  };
  const surfaceSwitch = (
    <div className="seg-set" role="group" aria-label="What to show">
      <button type="button" aria-pressed={!live} data-surface="board" title="The mockups" onClick={() => pickSurface('board')}>Board</button>
      <button type="button" aria-pressed={live} data-surface="live" disabled={(!projectId || Boolean(node)) && !remoteApp} title="The app itself, running" onClick={() => pickSurface('live')}>Live</button>
    </div>
  );
  const deviceBar = (
    <DeviceBar devices={devices} device={device} landscape={landscape} allSizes={live ? allSizes : undefined}
      disabled={live ? false : !usable} onDevice={chooseDevice} onRotate={() => setLandscape(!landscape)}
      onAllSizes={live ? () => setAllSizes(!allSizes) : undefined} onMenuOpen={setMenuOpen} />
  );
  const room = ownWindow ? (
    <>
      {shell?.setFullScreen && (
        <button type="button" className="detent" data-action="full-screen" aria-pressed={fullScreen} title={fullScreen ? 'Leave the system’s full screen' : 'Use the whole screen'}
          onClick={() => void shell.setFullScreen!(!fullScreen).then((on) => setShared('layout.fullScreen', on)).catch(() => undefined)}>{fullScreen ? 'Leave full screen' : 'Full screen'}</button>
      )}
      <button type="button" className="detent" data-action="close-window" title="Close this window; the Design view is in the main window again"
        onClick={() => void shell?.closeWindow?.('design')}>Back to one window</button>
    </>
  ) : (
    <>
      <button type="button" className="detent" data-action="stage" aria-pressed={stage}
        title={stage ? 'Back to the conversation and the sidebar (Esc)' : 'Use the whole window for this view (Cmd+\\)'} onClick={toggleStage}>{stage ? 'Leave full window' : 'Full window'}</button>
      {shell?.openWindow && (
        <button type="button" className="detent" data-action="own-window" aria-pressed={openElsewhere} title="Open the Design view in a window of its own, for a second screen"
          onClick={() => void shell.openWindow!('design').then((problem) => { if (problem) host.notify(problem); })}>Own window</button>
      )}
    </>
  );
  // Publish: the publish plugin's own card opens on this workbench state.
  const publish = () => {
    if (projectId) setShared('publish.open', { project_id: projectId });
  };
  const shareButton = projectId && !node && !remote ? (
    <ShareMenu boardId={!live && mockup && boardSrc ? mockup.id : null} previewId={live ? liveTarget?.previewId ?? null : null} />
  ) : null;
  const meshButton = (
    <button type="button" className="detent" data-action="from-mesh" aria-pressed={rail === 'mesh'} title="What your other computers share: their running apps and boards"
      onClick={() => setSide(rail === 'mesh' ? 'auto' : 'mesh')}>From the mesh</button>
  );
  const remoteBar = remote ? (
    <>
      <span className="ap faint">From {remote.computer}</span>
      <button type="button" className="detent" data-action="back-home" title="Back to this computer’s own" onClick={() => setRemote(null)}>Back to mine</button>
    </>
  ) : null;
  const publishButton = projectId && !node ? (
    <button type="button" className={`detent${hasPreview ? ' send' : ''}`} data-action="publish" title="Put the app on the web, or on your phone"
      onClick={publish}>Publish</button>
  ) : null;

  // A difference of the compare fixed by hand: the approved value written into the code at the
  // place the built page stamps, kept like a hand edit on Live.
  const [fix, setFix] = useState<{ index: number; line: string; keep: string | null; result: LiveEditResult } | null>(null);
  useEffect(() => setFix(null), [checked]);
  const fixDifference = (index: number) => void act('fix', async () => {
    const difference = checked?.differences[index];
    const at = difference?.source ? /^(.+):(\d+):(\d+)$/.exec(difference.source) : null;
    if (!difference || !at || !projectId) return;
    const op = difference.property === 'text' ? { op: 'set_text', text: difference.expected } : { op: 'set_style', prop: difference.property, value: difference.expected };
    const result = await client.call<LiveEditResult>('design.live.edit', { project_id: projectId, source: { file: at[1], line: Number(at[2]), col: Number(at[3]), tier: 'stamped' }, op });
    if (result.applied && result.content != null) setFix({ index, line: reachLine({ reach: result.reach, path: result.path, places: result.places, note: result.note }), keep: 'Keep', result });
    else if (result.reason === 'repeated' && result.content != null) setFix({ index, line: repeatedLine({ count: result.places?.length ?? 0, name: 'part' }), keep: 'Change them all', result });
    else setFix({ index, line: `${handoffLine(result.note)}: ask it in the conversation.`, keep: null, result });
  });
  const keepFix = () => void act('fix', async () => {
    if (!fix || !projectId) return;
    await client.call('design.live.keep', {
      project_id: projectId, files: [{ path: fix.result.path, content: fix.result.content ?? '', before_sha256: fix.result.before_sha256 }],
      detail: `Approved value: ${checked?.differences[fix.index]?.text ?? 'a difference'}`, op: 'compare', ...(fix.result.reach ? { reach: fix.result.reach } : {}),
    });
    setFix(null);
    checkAgain();
  });
  const liveActive = Boolean(active || ownWindow) && !overlay && !menuOpen;

  return (
    <div className="cx-design" data-build={__CORTEX_BUILD__} data-surface={surface} data-window={ownWindow ? 'own' : 'main'} data-mode={mode} data-mockup={mockup?.id ?? ''} data-ready={ready ? 'true' : 'false'} data-comparing={comparing ? 'true' : 'false'} data-presenting={showing ? 'true' : 'false'}
      onDragOver={(event) => {
        if (!droppedFile(event)) return;
        event.preventDefault();
        event.dataTransfer.dropEffect = busy === null ? 'copy' : 'none';
      }}
      onDrop={(event) => {
        if (!droppedFile(event)) return;
        event.preventDefault();
        const file = event.dataTransfer.files[0];
        const path = file ? shell?.pathForFile?.(file) ?? '' : '';
        if (busy !== null) return;
        if (path) importFile(path);
        else setError('That file is not on this computer’s disk, so it cannot be imported. Save it first, then import it.');
      }}>
      {showing && mockup ? (
        <div className="bar cx-design-bar">
          <span className="ap faint">Presenting</span>
          <span className="ap">{mockup.title || 'Untitled'}</span>
          <span className="grow" />
          <button type="button" className="detent" data-action="leave-present" onClick={() => setPresenting(null)}>Back to the mockup</button>
          {room}
        </div>
      ) : target ? (
        <div className="bar cx-design-bar">
          <span className="ap faint">Comparing</span>
          <span className="ap">{compared?.name ?? target.screen_id}</span>
          <span className="ap faint cx-design-url" title={target.url}>{target.url}</span>
          <span className="grow" />
          <button type="button" className="detent send" data-action="check" disabled={checking} title="Load the built page as it is now and measure it again" onClick={checkAgain}>{checking ? 'Checking…' : 'Check again'}</button>
          <button type="button" className="detent" data-action="board" onClick={() => setCompare(null)}>Back to the mockup</button>
          {room}
        </div>
      ) : (
        <div className="bar cx-design-bar">
          {surfaceSwitch}
          <div className="seg-set" role="group" aria-label="Mode">
            {MODES.map((item) => (
              <button key={item.mode} type="button" aria-pressed={mode === item.mode} data-mode={item.mode}
                title={live && item.mode === 'comment' ? 'Click a part of the running app and say what should change'
                  : live && item.mode === 'edit' ? 'Change the running app by hand; it is written into its code' : item.title}
                disabled={live ? openElsewhere : !usable || (readOnly && item.mode === 'edit')} onClick={() => pickMode(item.mode)}>{item.label}</button>
            ))}
          </div>
          {deviceBar}
          {meshButton}
          {remoteBar}
          {!live && <button type="button" className="detent" data-action="mockups" aria-pressed={rail === 'mockups'} disabled={!local}
            title="The project’s mockups: open, present or delete one, or import a design file" onClick={() => setSide(rail === 'mockups' ? 'auto' : 'mockups')}>Mockups</button>}
          {!live && <Menu label="Screen" value={screen?.name ?? 'none'} items={screenItems} disabled={screens.length === 0} className="cx-design-pick" />}
          <span className="grow" />
          {!live && !readOnly && (<>
          <button type="button" className="detent" data-action="options" aria-pressed={tray === 'options'} disabled={!usable}
            title="Several ways to lay out one screen, side by side" onClick={() => setOptionsOpen(tray !== 'options')}>Options</button>
          <Menu label={busy === 'capture' ? 'Copying the page…' : 'From a page'} items={pageItems} variant="detent" disabled={!projectId || busy === 'capture'}
            title="Make a mockup of a page that is open in Browser" />
          <Menu label={busy?.startsWith('export:') ? 'Exporting…' : 'Export'} items={exportItems} variant="detent" disabled={!usable || busy !== null}
            title="Write the mockup as files, or save a copy into the project" />
          {frozen && mockup
            ? <button type="button" className="detent" data-action="approved" aria-pressed="true" title={`Version ${mockup.approved_version ?? mockup.version} is approved; a change makes a new version`} onClick={() => setSide(side === 'history' ? 'auto' : 'history')}>Approved</button>
            : <button type="button" className="detent send" data-action="approve" disabled={!usable || busy !== null} title="Freeze this version; what is built is checked against it" onClick={approve}>{busy === 'approve' ? 'Approving…' : 'Approve'}</button>}
          </>)}
          {room}
          {shareButton}
          {publishButton}
        </div>
      )}
      {error && <p className="inline-error" role="alert">{error}</p>}
      <div className="cx-design-region">
        <div className="cx-design-stage">
          {live && remoteApp && (
            <LiveSurface key={`remote:${remoteApp.member}:${remoteApp.preview_id}`} projectId={remoteApp.project_id} remote={remoteApp} active={liveActive} devices={devices} device={device} landscape={landscape} allSizes={allSizes}
              commenting={mode === 'comment'} editing={mode === 'edit'} paused={pickPaused} onTarget={setLiveTarget}
              elsewhere={openElsewhere ? { onBack: () => void shell?.closeWindow?.('design') } : null} />
          )}
          {live && !remoteApp && projectId && (
            <LiveSurface key="local" projectId={projectId} active={liveActive} devices={devices} device={device} landscape={landscape} allSizes={allSizes}
              commenting={mode === 'comment'} editing={mode === 'edit'} paused={pickPaused} onTarget={setLiveTarget}
              elsewhere={openElsewhere ? { onBack: () => void shell?.closeWindow?.('design') } : null} />
          )}
          {!live && remoteBoard && !data && (remoteDetail.error
            ? (
              <div className="cx-live-empty" role="alert">
                <p className="empty-line">{remoteBoard.title || 'The board'} from {remoteBoard.computer} could not be opened: {remoteDetail.error}</p>
                <button type="button" className="detent send" data-action="open-again" onClick={() => void remoteDetail.refresh()}>Try again</button>
              </div>
            )
            : <p className="empty-line" role="status" aria-live="polite">Opening {remoteBoard.title || 'the board'} from {remoteBoard.computer}…</p>)}
          {!live && !remoteBoard && <>
          {!projectId && <p className="empty-line">Open a project to design in.</p>}
          {projectId && node && <p className="empty-line">This project is on another computer. Its mockups open in CortexCode there.</p>}
          {projectId && !node && !shownId && (list.error && !list.data
            ? <ServiceProblem service="design" state={list} className="empty-line" />
            : list.data !== undefined
              ? <p className="empty-line">No mockups yet. Ask Cortex for one, or make one from a page in Browser.</p>
              : <p className="empty-line">Looking for the project’s mockups…</p>)}
          {projectId && !node && shownId && !data && (detail.error
            ? <ServiceProblem service="design" state={detail} className="empty-line" />
            : <p className="empty-line">Opening the mockup…</p>)}
          {data && !node && !origin && <p className="empty-line">The design service gave an address that is not on this computer, so the mockup is not shown.</p>}
          </>}
          {boardSrc && (
            <iframe
              ref={frame}
              key={remoteBoard ? `${remoteBoard.member}:${mockup?.id}` : mockup?.id}
              className="cx-design-board"
              src={boardSrc}
              title={`Mockup ${mockup?.title ?? ''}`}
              hidden={comparing || showing || live}
              sandbox="allow-scripts allow-same-origin allow-forms allow-downloads allow-modals allow-popups allow-pointer-lock"
              allow="clipboard-read; clipboard-write; fullscreen"
              referrerPolicy="no-referrer"
            />
          )}
          {presentSrc && (
            <iframe
              ref={presentFrame}
              key={presentSrc}
              className="cx-design-board"
              src={presentSrc}
              title={`Presenting ${mockup?.title ?? ''}`}
              sandbox="allow-scripts allow-same-origin allow-pointer-lock"
              allow="fullscreen"
              referrerPolicy="no-referrer"
              onLoad={(event) => event.currentTarget.focus()}
            />
          )}
          {compareSrc && (
            <iframe
              ref={compareFrame}
              key={compareSrc}
              className="cx-design-board"
              src={compareSrc}
              title={`Compare ${compared?.name ?? ''} with the built page`}
              sandbox="allow-scripts allow-same-origin allow-forms allow-modals allow-pointer-lock"
              referrerPolicy="no-referrer"
            />
          )}
          {usable && !comparing && !readOnly && (
            <StyleStrip mockupId={mockup?.id ?? null} post={post} dark={theme === 'dark'} onError={setError} />
          )}
          {usable && lacking && !comparing && !readOnly && (
            <div className="cx-design-tray" data-tray="width">
              <span className="ap faint">{screen?.name ?? 'This screen'} has no {BAR.find((item) => item.cls === lacking)?.label.toLowerCase()} version yet</span>
              <span className="grow" />
              <button type="button" className="detent send" data-action="add-version" disabled={busy !== null}
                title={`Copy this screen at ${BAR.find((item) => item.cls === lacking)?.label.toLowerCase()} width and ask Cortex to adapt it`}
                onClick={() => addVersion(lacking)}>{busy === `add:${lacking}` ? 'Adding…' : `Add ${BAR.find((item) => item.cls === lacking)?.label.toLowerCase()} version`}</button>
            </div>
          )}
          {usable && tray === 'compare' && (
            <div className="cx-design-tray" data-tray="compare">
              {checking
                ? <span className="ap faint">Opening both at the same size…</span>
                : checked
                  ? <>
                    <span className={`ap ${checked.differences.length > 0 ? 'live' : 'origin'}`}>{checked.differences.length === 0 ? 'No differences' : `${checked.differences.length} difference${checked.differences.length === 1 ? '' : 's'}`}</span>
                    <span className="ap faint">{checked.matched} part{checked.matched === 1 ? '' : 's'} match</span>
                  </>
                  : <span className="ap faint">{checkProblem ? 'Not compared' : 'Opening the built page…'}</span>}
              <span className="grow" />
              <div className="seg-set" role="group" aria-label="How the two are shown">
                {VIEWS.map((item) => (
                  <button key={item.view} type="button" aria-pressed={view === item.view} data-view={item.view} title={item.title} onClick={() => setView(item.view)}>{item.label}</button>
                ))}
              </div>
            </div>
          )}
          {usable && tray === 'options' && (
            <div className="cx-design-tray" data-tray="options">
              {options.length > 0
                ? <>
                  <span className="ap faint">{options.length} option{options.length === 1 ? '' : 's'}</span>
                  <span className="grow" />
                  {options.map((option) => (
                    <button key={option.id} type="button" className={`detent${option.id === screen?.id ? ' send' : ''}`} data-action="use" disabled={busy !== null}
                      title={`Keep “${option.name}” and drop the other options`} onMouseEnter={() => post({ type: 'focus', screen_id: option.id })} onClick={() => keepOption(option)}>
                      {busy === `use:${option.id}` ? 'Keeping…' : `Use ${optionName(option.name)}`}
                    </button>
                  ))}
                </>
                : <>
                  <span className="ap faint">No options yet{screen ? ` for ${screen.name}` : ''}</span>
                  <span className="grow" />
                  <button type="button" className="detent" data-action="copy-options" disabled={busy !== null || !screen}
                    title="Three copies of this screen, side by side, for you to change in Edit" onClick={copyOptions}>{busy === 'copies' ? 'Copying…' : 'Three copies to change by hand'}</button>
                  <button type="button" className="detent send" data-action="ask-options" disabled={busy !== null || !screen} onClick={askOptions}>{busy === 'options' ? 'Asking…' : 'Ask Cortex for three'}</button>
                </>}
              {zoom}
            </div>
          )}
          {usable && tray === 'parts' && (
            <div className="cx-design-tray" data-tray="parts">
              <span className="ap faint">{project?.name ? `${project.name}’s parts` : 'The project’s parts'} · drag in</span>
              {partList.map((part) => (
                <button key={`${part.name}:${part.source}`} type="button" className="cx-design-part" data-part={part.name} draggable={Boolean(part.html)} disabled={!part.html || !ready}
                  title={part.html ? `${part.source}: drag onto the screen, or press and then click where it goes` : `${part.source}: no markup was read for this part`}
                  onDragStart={(event) => {
                    event.dataTransfer.effectAllowed = 'copy';
                    event.dataTransfer.setData('text/html', part.html ?? '');
                    event.dataTransfer.setData('text/plain', part.name);
                    place(part);
                  }}
                  onClick={() => place(part)}>{part.name}</button>
              ))}
              {partList.length === 0 && <span className="ap faint">{styles.loading ? 'reading the project…' : 'none found in the project'}</span>}
              <span className="grow" />
              <button type="button" className="detent" data-action="undo" disabled={!undo.can_undo} onClick={() => post({ type: 'undo' })}>Undo</button>
              <button type="button" className="detent" data-action="redo" disabled={!undo.can_redo} onClick={() => post({ type: 'redo' })}>Redo</button>
              <button type="button" className="detent" data-action="layers" aria-pressed={rail === 'layers'} title="The open screen’s parts as an outline" onClick={() => setSide(rail === 'layers' ? null : 'layers')}>Layers</button>
              <button type="button" className="detent" data-action="styles" aria-pressed={rail === 'styles'} title="The project’s colours and steps, to set on what is selected" onClick={() => setSide(rail === 'styles' ? null : 'styles')}>From the project</button>
              {zoom}
            </div>
          )}
          {usable && tray === 'remote' && mockup && remoteBoard && (
            <div className="cx-design-tray" data-tray="remote">
              <span className="ap">{mockup.title || 'Untitled'}</span>
              <span className="ap faint">{remoteBoard.computer}’s board · look, and comment in Comment</span>
              <span className="grow" />
              <PresenceChips people={presence.people} following={presence.following} onFollow={presence.setFollowing} />
              {zoom}
            </div>
          )}
          {usable && tray === 'state' && mockup && (
            <div className="cx-design-tray" data-tray="state">
              <span className={`cx-pip${frozen ? ' cx-pip-done' : ''}`} aria-hidden />
              <span className="ap">{frozen ? `Approved · version ${mockup.approved_version ?? mockup.version}` : `Version ${mockup.version}`}</span>
              <span className="ap faint">
                {frozen ? `frozen · a change makes version ${mockup.version + 1}`
                  : mockup.approved_version != null ? `changed since version ${mockup.approved_version} was approved` : 'draft'}
              </span>
              <span className="grow" />
              <PresenceChips people={presence.people} following={presence.following} onFollow={presence.setFollowing} />
              <button type="button" className="detent" data-action="present" title="Show the screens one after another, full size" onClick={() => present(mockup)}>Present</button>
              <button type="button" className="detent" data-action="styles" aria-pressed={rail === 'styles'} onClick={() => setSide(rail === 'styles' ? null : 'styles')}>From the project</button>
              <button type="button" className="detent" data-action="history" aria-pressed={rail === 'history'} onClick={() => setSide(rail === 'history' ? null : 'history')}>History</button>
              {zoom}
            </div>
          )}
        </div>
        {rail === 'comments' && (
          <CommentRail
            comments={comments}
            screens={screens}
            numbers={numbers}
            orphaned={orphaned}
            draft={draft}
            hot={hot}
            busy={busy}
            open={openComments}
            onSaveDraft={saveDraft}
            onCancelDraft={cancelDraft}
            onShow={showComment}
            onEdit={editComment}
            onDelete={deleteComment}
            onSend={sendComments}
            {...(remoteBoard ? { from: remoteBoard.computer } : {})}
          />
        )}
        {rail === 'styles' && <StylesRail styles={styles} busy={busy === 'styles'} selected={selected.length} onApply={mode === 'edit' && ready ? applyToken : null} onRead={readStyles} />}
        {rail === 'layers' && (
          <LayersRail
            outline={outline}
            screenName={screens.find((item) => item.id === outline?.screen_id)?.name}
            selected={selected}
            onSelect={(part) => post({ type: 'select', part, ...(outline?.screen_id ? { screen_id: outline.screen_id } : {}) })}
            onMove={(part, into, before) => post({ type: 'move_part', part, into, ...(before ? { before } : {}), ...(outline?.screen_id ? { screen_id: outline.screen_id } : {}) })}
            onClose={() => setSide(null)}
          />
        )}
        {rail === 'mockups' && (
          <MockupsRail
            mockups={mockups}
            loaded={list.data !== undefined}
            shown={shownId}
            busy={busy}
            onOpen={openMockup}
            onPresent={present}
            onDelete={deleteMockup}
            onImport={pickImport}
            onClose={() => setSide('auto')}
          />
        )}
        {rail === 'history' && mockup && (
          <HistoryRail
            mockup={mockup}
            versions={versions}
            artifacts={artifacts}
            exported={exported}
            busy={busy}
            onRestore={restore}
            onReveal={shell ? (path) => void shell.reveal(path).then((problem) => { if (problem) host.notify(problem); }) : null}
            onClose={() => setSide(null)}
          />
        )}
        {rail === 'mesh' && <FromMeshRail shown={remote} onOpen={openRemote} onClose={() => setSide('auto')} />}
        {live && mode === 'comment' && !openElsewhere && rail !== 'mesh' && (
          <LiveRail target={liveTarget} pick={livePick} devices={devices} onPickDone={() => setLivePick(null)} />
        )}
        {live && mode === 'edit' && !openElsewhere && rail !== 'mesh' && (
          <LiveEdit target={liveTarget} pick={livePick} tokens={styles.data?.tokens ?? []} devices={devices} onPickDone={() => setLivePick(null)} />
        )}
        {rail === 'compare' && (
          <CompareRail result={checked} running={checking} problem={checkProblem} active={difference} onShow={showDifference}
            fix={fix} busy={busy === 'fix'} onFix={projectId && !node ? fixDifference : undefined} onKeep={keepFix} onDrop={() => setFix(null)} />
        )}
      </div>
    </div>
  );
}

export default definePlugin({ slot: 'pane.design@1', component: DesignPane });
