import { createRoot } from 'react-dom/client';
import { createRuntime, installRuntime, openTarget, type BrowserPlacement, type ShellBridge, type StateDocument, type Target } from '@cortex/sdk';
import { Workbench, applyTheme, type ThemePreference } from './workbench/Workbench';
import { PluginRegistry } from './workbench/registry';
import { markStateSettled } from './workbench/boot';
import '@fontsource-variable/archivo';
import '@fontsource-variable/source-serif-4/wght-italic.css';
import './frame.css';
import './splash.css';

/** What the Electron preload exposes (`ui/shell/preload.cjs`). `loadState` reads the slot state an
 * earlier shell kept itself (before the frame kept it), for the one-time move into the frame. */
interface ShellApi extends Omit<ShellBridge, 'windowView'> {
  loadState(): Promise<StateDocument>;
  /** Deletes the earlier shell's file once the frame holds the state (absent in older shells). */
  stateMoved?(): Promise<boolean>;
  onNavigate(listener: (target: Target) => void): void;
}


declare global {
  interface Window {
    cortexShell?: ShellApi;
    __cortexBoot?: { id: string; at: number };
  }
}

// The plate is the default ground: the document says so before the theme plugin's styles arrive.
applyTheme('dark');

const params = new URLSearchParams(location.search);
const token = params.get('token') ?? '';
// A view's own window (`?window=design`, a second monitor) shows that view alone; the main window
// shows the whole workbench.
const windowView = /^[a-z][a-z0-9-]{0,31}$/.test(params.get('window') ?? '') ? params.get('window') : null;
const wsUrl = `${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/ws?token=${encodeURIComponent(token)}`;

const runtime = createRuntime(wsUrl);
installRuntime(runtime);

const shellApi = window.cortexShell ?? null;
/** Changes are kept in step between windows once this window's state is loaded (below). */
let syncing = false;
// The durable slot state lives in the frame (frame.ui_state), so it is the same in every window
// and survives app restarts and swaps of the shell. A document an earlier shell kept on its own is
// moved into the frame once.
void runtime.state.attach({
  load: async () => {
    const stored = await runtime.client.call<{ document: StateDocument | null; rev: number }>('frame.ui_state.get');
    if (stored.rev === 0 && shellApi) {
      const kept = await shellApi.loadState().catch(() => ({}) as StateDocument);
      if (kept && Object.keys(kept).length) {
        await runtime.client.call('frame.ui_state.put', { document: kept });
        // The frame acknowledged it (durable in its store): the old file goes.
        void shellApi.stateMoved?.().catch(() => false);
        return kept;
      }
    } else if (stored.rev > 0) {
      // A file an earlier move left behind: the frame's copy is the state.
      void shellApi?.stateMoved?.().catch(() => false);
    }
    return stored.document ?? {};
  },
  // A view's own window shows the same state and keeps it in step with the main window (below);
  // only the main window saves it, so two windows never write over each other.
  save: (document) => {
    if (windowView) return;
    runtime.client.call('frame.ui_state.put', { document }).catch((error: unknown) => console.error('slot state not saved', error));
  },
}).then(() => {
  const view = runtime.state.get<ThemePreference>('workbench', 'view');
  if (view) applyTheme(view);
  syncing = true;
  if (windowView) {
    markStateSettled();
    return;
  }
  // The app opens on the chat: the right pane starts collapsed (the card opens with it), and the
  // settings window and the overlay never come back from the saved state.
  runtime.state.set('workbench', 'settings.open', null);
  runtime.state.set('workbench', 'overlay.open', false);
  runtime.state.set('workbench', 'layout.paneCollapsed', true);
  // The Stage and full screen are a moment's, not the person's lasting layout.
  runtime.state.set('workbench', 'layout.stage', false);
  runtime.state.set('workbench', 'layout.talk', false);
  runtime.state.set('workbench', 'layout.fullScreen', false);
  runtime.state.set('workbench', 'layout.stageFromFullScreen', false);
  // The layout is the person's own now: the splash may give the window to the workbench.
  markStateSettled();
});

const registry = new PluginRegistry(runtime.client);
registry.start();

// Two windows, one state: what one window changes of the values both show is published on
// `ui.shared`, and the other takes it. Each page load has its own id, so its own echoes are skipped.
const SHARED_KEYS = /^(design\.|projectId$|sessionId$|projectNode$|view$)/;
const bootId = crypto.randomUUID();
let applying = false;
runtime.state.onAny((ns, key) => {
  if (!syncing || applying || ns !== 'workbench' || !SHARED_KEYS.test(key)) return;
  runtime.client.publish('ui.shared', { from: bootId, key, value: runtime.state.get('workbench', key) ?? null });
});
runtime.client.on('ui.shared', (_topic, data) => {
  const change = (data ?? {}) as { from?: string; key?: string; value?: unknown };
  if (change.from === bootId || typeof change.key !== 'string' || !SHARED_KEYS.test(change.key)) return;
  applying = true;
  try {
    runtime.state.set('workbench', change.key, change.value ?? null);
  } finally {
    applying = false;
  }
});

// Targets to show: from a shell module (a notification clicked) or from the frame's event.
shellApi?.onNavigate((target) => void openTarget(target ?? {}));
// Only the main window opens targets: a view's own window shows its view alone.
if (!windowView) runtime.client.on('notify.activate', (_topic, data) => {
  const record = (data ?? {}) as { target?: Target };
  void openTarget(record.target ?? (record as Target));
});

// What the person is looking at, published so notifications can stay quiet about it: on every
// change and, as a heartbeat (a listener treats a report older than 30 s as stale), every 10 s.
// `ui.focus` is the workbench's topic; `notify.focus` carries the same record in the notify
// plugin's contract.
const FOCUS_HEARTBEAT_MS = 10_000;
let lastFocus = '';
let lastFocusAt = 0;
const publishFocus = (heartbeat = false) => {
  // A view's own window says nothing: the main window's reports are what notifications go by.
  if (windowView) return;
  const focus = {
    project_id: runtime.state.get<string>('workbench', 'projectId') ?? null,
    session_id: runtime.state.get<string>('workbench', 'sessionId') ?? null,
    window_focused: document.hasFocus(),
    visible: document.visibilityState === 'visible',
  };
  const key = JSON.stringify(focus);
  if (key === lastFocus && !(heartbeat && Date.now() - lastFocusAt >= FOCUS_HEARTBEAT_MS - 50)) return;
  lastFocus = key;
  lastFocusAt = Date.now();
  runtime.client.publish('ui.focus', focus);
  runtime.client.publish('notify.focus', { ...focus, source: 'workbench', at: lastFocusAt });
};
const onFocusChange = () => publishFocus();
runtime.state.subscribe('workbench', 'projectId', onFocusChange);
runtime.state.subscribe('workbench', 'sessionId', onFocusChange);
window.addEventListener('focus', onFocusChange);
window.addEventListener('blur', onFocusChange);
document.addEventListener('visibilitychange', onFocusChange);
setInterval(() => publishFocus(true), FOCUS_HEARTBEAT_MS);
runtime.client.onState((state) => {
  if (state === 'open') {
    lastFocus = '';
    publishFocus();
  }
});

// Identifies this page load (diagnostics: a plugin hot-swap must never reload the page).
window.__cortexBoot = { id: crypto.randomUUID(), at: Date.now() };
// A rebuilt renderer is the one change a hot-swap cannot apply: reload, so the window never shows
// the old layout with new plugin packages (shared state lives in the frame and survives).
runtime.client.on('ui.renderer.', () => window.location.reload());

const shell: ShellBridge | null = shellApi
  ? {
      pickFolder: (title) => shellApi.pickFolder(title),
      pickFile: (title) => shellApi.pickFile(title),
      ...(shellApi.pickPaths ? { pickPaths: (title?: string) => shellApi.pickPaths!(title) } : {}),
      reveal: (file) => shellApi.reveal(file),
      setBrowserBounds: (bounds) => shellApi.setBrowserBounds(bounds),
      pathForFile: (file) => shellApi.pathForFile?.(file) ?? '',
      saveAttachment: (bytes, name) => shellApi.saveAttachment?.(bytes, name) ?? Promise.resolve({ error: 'this shell cannot save attachments' }),
      ...(shellApi.openExternal ? { openExternal: (url: string) => shellApi.openExternal!(url) } : {}),
      ...(shellApi.placeBrowserTabs ? { placeBrowserTabs: (list: BrowserPlacement[]) => shellApi.placeBrowserTabs!(list) } : {}),
      ...(shellApi.setFullScreen ? { setFullScreen: (on: boolean) => shellApi.setFullScreen!(on) } : {}),
      ...(shellApi.onFullScreen ? { onFullScreen: (listener: (on: boolean) => void) => shellApi.onFullScreen!(listener) } : {}),
      ...(shellApi.openWindow ? { openWindow: (view: string) => shellApi.openWindow!(view) } : {}),
      ...(shellApi.closeWindow ? { closeWindow: (view: string) => shellApi.closeWindow!(view) } : {}),
      ...(shellApi.openWindows ? { openWindows: () => shellApi.openWindows!() } : {}),
      ...(shellApi.onWindows ? { onWindows: (listener: (views: string[]) => void) => shellApi.onWindows!(listener) } : {}),
      ...(shellApi.onShortcut ? { onShortcut: (listener: (name: string) => void) => shellApi.onShortcut!(listener) } : {}),
      windowView,
    }
  : null;

// Each window keeps its own word on full screen (`layout.fullScreen` is not kept in step), the
// system's own way out included. The main window also keeps which views are open in their own
// window, leaves the Stage it entered with full screen when full screen ends, and toggles the
// Stage on the key the shell caught while a page had the keyboard.
shell?.onFullScreen?.((on) => runtime.state.set('workbench', 'layout.fullScreen', on));
if (shell && !windowView) {
  shell.onFullScreen?.((on) => {
    if (!on && runtime.state.get<boolean>('workbench', 'layout.stageFromFullScreen')) {
      runtime.state.set('workbench', 'layout.stageFromFullScreen', false);
      runtime.state.set('workbench', 'layout.stage', false);
    }
  });
  shell.onWindows?.((views) => runtime.state.set('workbench', 'layout.windows', views));
  void shell.openWindows?.().then((views) => runtime.state.set('workbench', 'layout.windows', views)).catch(() => undefined);
  shell.onShortcut?.((name) => {
    if (name !== 'stage') return;
    const on = Boolean(runtime.state.get<boolean>('workbench', 'layout.stage'));
    if (on && runtime.state.get<boolean>('workbench', 'layout.fullScreen')) void shell.setFullScreen?.(false).catch(() => false);
    if (on) {
      // Left the way Leave full window leaves it (`leaveStage`): the conversation folded too.
      runtime.state.set('workbench', 'layout.stageFromFullScreen', false);
      runtime.state.set('workbench', 'layout.talk', false);
    }
    runtime.state.set('workbench', 'layout.stage', !on);
  });
}

const root = document.getElementById('root');
if (!root) throw new Error('the workbench root element is missing');
createRoot(root).render(<Workbench registry={registry} shell={shell} windowView={windowView} />);
