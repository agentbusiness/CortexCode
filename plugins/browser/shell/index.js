// @ts-check
/**
 * The browser shell module: `browser@1` served from Electron's main process. The shell loads it
 * through its shell-extension interface (ui/shell/README.md): `load(api)` starts it, and the
 * returned `unload()` stops it, so the module can be rebuilt and swapped while the app runs.
 *
 * It serves the category over its own frame connection (`api.serve`), lays its tabs where the
 * workbench's views report places for them (`cortex:browser-place`, a batch of places from one
 * window; `cortex:browser-bounds`, the Browser view's bounds from older renderers), in whichever
 * workbench window reported, and opens the links the workbench hands it.
 */

import { BrowserService } from './browser-service.js';

const PROVIDES = [
  'browser.open', 'browser.navigate', 'browser.tabs', 'browser.close', 'browser.snapshot',
  'browser.screenshot', 'browser.view', 'browser.console', 'browser.network', 'browser.eval', 'browser.click',
  'browser.type', 'browser.press', 'browser.metrics', 'browser.cdp', 'browser.select',
  'browser.back', 'browser.forward', 'browser.reload',
  'browser.capture', 'browser.measure', 'browser.pick', 'browser.emulate', 'browser.devices',
];
// What a command in the model's shells may call (`cx browser ...`): all but the raw `browser.cdp`
// and the device sizes (the person's, from the Design view). `browser.capture`, `browser.measure`
// and `browser.pick` are among them; like every method that names a tab, they reach only the tabs
// of the command's own session.
const COMMANDS = PROVIDES.filter((method) => method !== 'browser.cdp' && method !== 'browser.emulate' && method !== 'browser.devices');

/**
 * The shell-extension interface this module needs (documented with the shell).
 * @typedef {{
 *   window: import('electron').BrowserWindow,
 *   home: string,
 *   version: string,
 *   log(line: string): void,
 *   serve(hello: Record<string, unknown>, handler: (method: string, params: any) => Promise<unknown>): { publish(topic: string, data: unknown): void, stop(): void },
 *   connect(): { call(method: string, params?: unknown): Promise<unknown>, close(): void },
 *   ipc: { on(channel: string, listener: (payload: unknown, sender?: { window?: import('electron').BrowserWindow }) => void): () => void },
 *   onOpenUrl(listener: (url: string) => void): () => void,
 *   onWindowClosed?(listener: (window: import('electron').BrowserWindow) => void): () => void,
 * }} ShellApi
 */

/** @param {ShellApi} api */
export async function load(api) {
  /** @type {{ publish(topic: string, data: unknown): void, stop(): void } | null} */
  let link = null;
  const store = api.connect();
  const service = new BrowserService({
    window: api.window,
    home: api.home,
    publish: (topic, data) => link?.publish(topic, data),
    log: api.log,
    record: (file) => recordArtifact(store, file),
  });
  link = api.serve(
    { plugin_id: 'cortex-ui-browser', version: api.version, category: 'browser', contract: 'browser@1', provides: PROVIDES, commands: COMMANDS, subscribes: [], swap: 'blue_green' },
    (method, params) => service.handle(method, params),
  );
  // The sender's window: a shell older than the second window passes none (then the main one).
  const offBounds = api.ipc.on('cortex:browser-bounds', (bounds, sender) => service.setPane(/** @type {any} */ (bounds), sender?.window));
  const offPlace = api.ipc.on('cortex:browser-place', (list, sender) => service.place(list, sender?.window));
  const offClosed = api.onWindowClosed?.((window) => service.windowGone(window)) ?? (() => undefined);
  const offUrl = api.onOpenUrl((url) => {
    void service.openTab(url, { sessionId: null, activate: true, internal: false }).catch((error) => api.log(`open ${url}: ${error}`));
  });
  return {
    async unload() {
      offBounds();
      offPlace();
      offClosed();
      offUrl();
      link?.stop();
      store.close();
      service.closeAll();
    },
    async beforeQuit() {
      await service.flush();
    },
  };
}

/** This machine's root node key, asked once. @type {string | null} */
let machineKey = null;

/**
 * A file the browser wrote, as `(:Artifact {key: path, kind, bytes, mime, url, …})` linked to the
 * session whose tab made it, else to this machine (`docs/GRAPH-MODEL.md`).
 * @param {{ call(method: string, params?: unknown): Promise<unknown> }} store
 * @param {{ path: string, kind: string, bytes: number, mime: string, url: string, sessionId: string | null, width?: number, height?: number, captured_ms?: number, target?: string, clip_x?: number, clip_y?: number, clip_width?: number, clip_height?: number }} file
 */
async function recordArtifact(store, file) {
  if (!machineKey) machineKey = String(/** @type {{ key: string }} */ (await store.call('memory.graph.machine', {})).key);
  const props = { path: file.path, kind: file.kind, bytes: file.bytes, mime: file.mime, url: file.url, created_ms: Date.now() };
  if (file.width) Object.assign(props, { width: file.width, height: file.height });
  for (const field of /** @type {const} */ (['captured_ms', 'clip_x', 'clip_y', 'clip_width', 'clip_height'])) {
    if (file[field] !== undefined) Object.assign(props, { [field]: file[field] });
  }
  if (file.target) Object.assign(props, { target: file.target });
  const node = { label: 'Artifact', key: file.path, props };
  const from = { label: 'Artifact', key: file.path };
  const onMachine = { from, rel: 'ON', to: { label: 'Machine', key: machineKey } };
  if (!file.sessionId) {
    await store.call('memory.graph.put', { nodes: [node], edges: [onMachine] });
    return;
  }
  try {
    await store.call('memory.graph.put', { nodes: [node], edges: [{ from, rel: 'FROM', to: { label: 'Session', key: file.sessionId } }] });
  } catch (error) {
    // A session the graph does not keep (deleted, or never written there): the machine holds the
    // file, so nothing is kept unconnected. Any other refusal is the caller's.
    const e = /** @type {{ code?: string, message?: string }} */ (error);
    const unstored = e?.code === 'invalid_params' && String(e.message ?? '').includes(`names Session:${file.sessionId}, which is neither in this batch nor stored`);
    if (!unstored) throw error;
    await store.call('memory.graph.put', { nodes: [node], edges: [onMachine] });
  }
}
