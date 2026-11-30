// @ts-check
/**
 * `browser@1`, served by the shell: Chromium tabs as Electron `WebContentsView`s, each driven
 * through `webContents.debugger` (the full Chrome DevTools Protocol). The views are shown in the
 * renderer's browser pane, whose bounds the renderer reports; the profile lives in a persistent
 * session partition so cookies and storage survive restarts.
 */

import { WebContentsView, session, nativeImage } from 'electron';
import { randomUUID } from 'node:crypto';
import fs from 'node:fs/promises';
import path from 'node:path';
import { formatAxTree, parseTarget } from './ax-snapshot.js';
import { keyEvents } from './keys.js';
import { capturePage, componentAt, componentOf, measurePage, pagePicker } from './page-scripts.js';
import { pngSize } from './png.js';
import { normalizeUrl } from './url.js';

/** A protocol error with a CPP/1 code (the shell's frame link sends `code` with the response). */
export class RpcError extends Error {
  /**
   * @param {string} code
   * @param {string} message
   */
  constructor(code, message) {
    super(message);
    this.code = code;
  }
}

export const PARTITION = 'persist:cortex-browser';

// Inline worker evidence stays below the tool clients' image budgets. Artifact files use the
// same bytes the worker actually received, not an unrelated full-resolution screenshot.
const VIEW_MAX_SIDE = 1536;
const VIEW_MAX_BYTES = 2 * 1024 * 1024;

/** Size a tab lays out at before the pane has ever been shown. */
const HISTORY_LIMIT = 1000;
const FIELD_LIMIT = 4096;

const DEFAULT_BOUNDS = { x: 0, y: 0, width: 1280, height: 800 };

// `browser.capture` returns a page whole or, past these sizes, folded by depth (page-scripts.js
// says how). The second is counted in characters and keeps the answer under the frame's message size.
const CAPTURE_LIMITS = { maxNodes: 20000, maxChars: 16 * 1024 * 1024 };

// The picker's isolated world in a page, and the function in it that reports a pick. The binding
// is given to that world only, so the page's own scripts cannot report one.
const PICK_WORLD = 'cortex-picker';
const PICK_BINDING = 'cortexPicked';

/**
 * A function from page-scripts.js as an expression that calls it in the page. Plain arguments
 * travel as JSON; a function argument travels as its source.
 * @param {Function} fn
 * @param {...unknown} args
 */
function pageCall(fn, ...args) {
  return `(${fn})(${args.map((arg) => (typeof arg === 'function' ? `(${arg})` : JSON.stringify(arg))).join(', ')})`;
}

/**
 * @typedef {{ level: string, text: string, ts_ms: number, source?: string | null }} ConsoleMessage
 * @typedef {{ url: string, method: string, status?: number | null, mime?: string | null,
 *   duration_ms?: number | null, failed?: string | null, started?: number, ts_ms: number }} NetworkEntry
 */

class Tab {
  /**
   * @param {string} id
   * @param {WebContentsView} view
   * @param {{ sessionId: string | null, internal: boolean }} options
   */
  constructor(id, view, options) {
    this.id = id;
    this.view = view;
    this.wc = view.webContents;
    this.sessionId = options.sessionId;
    this.internal = options.internal;
    /** @type {ConsoleMessage[]} */
    this.console = [];
    /** @type {Map<string, NetworkEntry>} */
    this.requests = new Map();
    /** @type {NetworkEntry[]} */
    this.network = [];
    this.consoleOmitted = 0;
    this.consoleClipped = 0;
    this.networkOmitted = 0;
    this.networkClipped = 0;
    /** @type {Map<number, number>} */
    this.refs = new Map();
    this.loadError = /** @type {string | null} */ (null);
    this.createdMs = Date.now();
    /** Set while the picker is on: its world in the page and the session that asked for it. */
    this.pick = /** @type {{ contextId: number, sessionId: string | null } | null} */ (null);
    /** Told what the picker reported (the service publishes it). */
    this.onPick = /** @type {((pick: { contextId: number, sessionId: string | null }, payload: string) => void) | null} */ (null);
  }

  /**
   * @param {string} method
   * @param {Record<string, unknown>} [params]
   */
  cdp(method, params = {}) {
    return this.wc.debugger.sendCommand(method, params);
  }

  info() {
    return {
      tab_id: this.id,
      url: this.wc.getURL(),
      title: this.wc.getTitle(),
      loading: this.wc.isLoading(),
      session_id: this.sessionId,
      load_error: this.loadError,
      picking: this.pick !== null,
    };
  }

  /** Bound page-controlled strings before retaining them in the main process. */
  field(/** @type {unknown} */ value, /** @type {'console' | 'network'} */ kind) {
    const text = String(value ?? '');
    if (text.length <= FIELD_LIMIT) return text;
    if (kind === 'console') this.consoleClipped += 1;
    else this.networkClipped += 1;
    return text.slice(0, FIELD_LIMIT) + '… [clipped]';
  }

  appendConsole(/** @type {ConsoleMessage} */ entry) {
    entry.text = this.field(entry.text, 'console');
    entry.level = this.field(entry.level, 'console');
    if (entry.source) entry.source = this.field(entry.source, 'console');
    this.console.push(entry);
    if (this.console.length > HISTORY_LIMIT) {
      this.console.shift();
      this.consoleOmitted += 1;
    }
  }

  /**
   * One CDP event.
   * @param {string} method
   * @param {any} params
   */
  onEvent(method, params) {
    switch (method) {
      case 'Page.frameNavigated':
        if (!params.frame?.parentId) {
          this.refs.clear();
          // A new document has no picker in it.
          this.pick = null;
        }
        return;
      case 'DOM.documentUpdated':
        this.refs.clear();
        return;
      case 'Runtime.executionContextDestroyed':
        if (this.pick && params.executionContextId === this.pick.contextId) this.pick = null;
        return;
      case 'Runtime.executionContextsCleared':
        this.pick = null;
        return;
      case 'Runtime.bindingCalled': {
        // Only the picker's own world is heard, and only while picking is on.
        const pick = this.pick;
        if (params.name !== PICK_BINDING || !pick || params.executionContextId !== pick.contextId) return;
        this.pick = null;
        this.onPick?.(pick, String(params.payload ?? ''));
        return;
      }
      case 'Runtime.consoleAPICalled': {
        const args = params.args ?? [];
        if (args.length > 64) this.consoleClipped += 1;
        const text = args.slice(0, 64).map((arg) => this.field(remoteText(arg), 'console')).join(' ');
        this.appendConsole({ level: consoleLevel(params.type), text, ts_ms: Date.now(), source: 'console-api' });
        return;
      }
      case 'Runtime.exceptionThrown': {
        const details = params.exceptionDetails ?? {};
        const text = details.exception?.description ?? details.text ?? 'uncaught exception';
        this.appendConsole({ level: 'error', text, ts_ms: Date.now(), source: 'exception' });
        return;
      }
      case 'Log.entryAdded': {
        const entry = params.entry ?? {};
        this.appendConsole({ level: entry.level ?? 'info', text: entry.text ?? '', ts_ms: Date.now(), source: entry.source ?? 'log' });
        return;
      }
      case 'Network.requestWillBeSent': {
        const previous = this.requests.get(params.requestId);
        if (previous && params.redirectResponse) {
          // A redirect ends the previous hop under the same request id.
          previous.status = params.redirectResponse.status;
          previous.mime = this.field(params.redirectResponse.mimeType ?? '', 'network');
          previous.duration_ms = previous.started !== undefined ? round((params.timestamp - previous.started) * 1000) : null;
        }
        /** @type {NetworkEntry} */
        const entry = { url: this.field(params.request?.url ?? '', 'network'), method: this.field(params.request?.method ?? 'GET', 'network'), status: null, mime: null, duration_ms: null, failed: null, started: params.timestamp, ts_ms: Date.now() };
        this.requests.set(params.requestId, entry);
        if (this.requests.size > HISTORY_LIMIT) this.requests.delete(this.requests.keys().next().value);
        this.network.push(entry);
        if (this.network.length > HISTORY_LIMIT) {
          this.network.shift();
          this.networkOmitted += 1;
        }
        return;
      }
      case 'Network.responseReceived': {
        const entry = this.requests.get(params.requestId);
        if (!entry) return;
        entry.status = params.response?.status ?? null;
        entry.mime = this.field(params.response?.mimeType ?? '', 'network');
        return;
      }
      case 'Network.loadingFinished': {
        const entry = this.requests.get(params.requestId);
        this.requests.delete(params.requestId);
        if (entry && entry.started !== undefined) entry.duration_ms = round((params.timestamp - entry.started) * 1000);
        return;
      }
      case 'Network.loadingFailed': {
        const entry = this.requests.get(params.requestId);
        this.requests.delete(params.requestId);
        if (!entry) return;
        entry.failed = this.field(params.errorText ?? 'failed', 'network');
        if (entry.started !== undefined) entry.duration_ms = round((params.timestamp - entry.started) * 1000);
        return;
      }
      default:
        return;
    }
  }
}

/** @param {number} value */
function round(value) {
  return Math.round(value * 100) / 100;
}

/** @param {string} type */
function consoleLevel(type) {
  if (type === 'warning') return 'warn';
  if (type === 'error' || type === 'assert') return 'error';
  if (type === 'debug') return 'debug';
  return type === 'log' ? 'log' : 'info';
}

/** @param {any} arg */
function remoteText(arg) {
  if (arg.type === 'string') return arg.value;
  if ('value' in arg) return typeof arg.value === 'object' ? JSON.stringify(arg.value) : String(arg.value);
  if (arg.unserializableValue) return arg.unserializableValue;
  return arg.description ?? arg.type ?? '';
}

export class BrowserService {
  /**
   * @param {{ window: import('electron').BrowserWindow, home: string,
   *   publish: (topic: string, data: unknown) => void, log: (line: string) => void,
   *   record?: (file: { path: string, kind: string, bytes: number, mime: string, url: string, sessionId: string | null, width?: number, height?: number, captured_ms?: number, target?: string, clip_x?: number, clip_y?: number, clip_width?: number, clip_height?: number }) => Promise<void> }} options
   */
  constructor(options) {
    this.window = options.window;
    this.home = options.home;
    this.publish = options.publish;
    this.log = options.log;
    /** Records a file the browser wrote as an `Artifact` node in the graph (the bytes stay a file). */
    this.record = options.record ?? (async () => {});
    /** @type {Map<string, Tab>} */
    this.tabs = new Map();
    /** @type {string | null} */
    this.activeId = null;
    this.bounds = { ...DEFAULT_BOUNDS };
    this.visible = false;
    /** @type {ReturnType<typeof setTimeout> | null} */
    this.publishTimer = null;
    const profile = session.fromPartition(PARTITION);
    // Pages the agent visits ask for nothing on this machine's behalf.
    profile.setPermissionRequestHandler((_wc, _permission, callback) => callback(false));
    profile.on('will-download', (_event, item) => {
      const file = path.join(this.home, 'artifacts', 'browser', 'downloads', `${Date.now()}-${item.getFilename()}`);
      item.setSavePath(file);
      item.once('done', (_done, state) => {
        if (state === 'completed') void this.record({ path: file, kind: 'download', bytes: item.getReceivedBytes(), mime: item.getMimeType(), url: item.getURL(), sessionId: null }).catch((error) => this.log(`download artifact not recorded: ${error}`));
      });
    });
  }

  /** The renderer's browser pane moved, resized, appeared or went away. */
  setPane(/** @type {{ x: number, y: number, width: number, height: number, visible: boolean }} */ pane) {
    const width = Math.max(0, Math.round(pane.width));
    const height = Math.max(0, Math.round(pane.height));
    if (width > 0 && height > 0) this.bounds = { x: Math.round(pane.x), y: Math.round(pane.y), width, height };
    this.visible = Boolean(pane.visible) && width > 0 && height > 0;
    this.layout();
  }

  layout() {
    for (const tab of this.tabs.values()) {
      tab.view.setBounds(this.bounds);
      tab.view.setVisible(this.visible && tab.id === this.activeId && !tab.internal);
    }
  }

  /** Close every tab (the module is being unloaded or swapped). */
  closeAll() {
    for (const tab of [...this.tabs.values()]) this.closeTab(tab);
  }

  /** Flush cookies and storage to disk (before quitting). */
  async flush() {
    const profile = session.fromPartition(PARTITION);
    await profile.cookies.flushStore();
    await profile.flushStorageData?.();
  }

  /**
   * Serve one browser.* request.
   * @param {string} method
   * @param {any} params
   */
  async handle(method, params) {
    switch (method) {
      case 'plugin.probe':
        return this.probe();
      case 'plugin.shutdown':
        for (const tab of [...this.tabs.values()]) this.closeTab(tab);
        return null;
      case 'browser.open': {
        // A background tab (research reading a search page) is neither shown nor listed.
        const background = params.background === true;
        const size = openSize(params, background);
        // A command's tab belongs to the command's session (`_command_session`, set by the frame).
        const tab = await this.openTab(requireUrl(params), { sessionId: params._command_session ?? params.session_id ?? null, activate: !background, internal: background, size });
        return tab.info();
      }
      case 'browser.navigate': {
        const tab = this.tab(params);
        await this.load(tab, requireUrl(params));
        return tab.info();
      }
      case 'browser.tabs':
        return { tabs: this.visibleTabs().filter((tab) => !params._command_session || tab.sessionId === params._command_session).map((tab) => tab.info()),
          active: params._command_session && this.tabs.get(this.activeId ?? '')?.sessionId !== params._command_session ? null : this.activeId };
      case 'browser.select': {
        const tab = this.tab(params);
        this.activeId = tab.id;
        this.layout();
        this.changed();
        return tab.info();
      }
      case 'browser.close': {
        this.closeTab(this.tab(params));
        return null;
      }
      case 'browser.back':
      case 'browser.forward':
      case 'browser.reload': {
        const tab = this.tab(params);
        const history = tab.wc.navigationHistory;
        if (method === 'browser.back' && history.canGoBack()) history.goBack();
        else if (method === 'browser.forward' && history.canGoForward()) history.goForward();
        else if (method === 'browser.reload') tab.wc.reload();
        await waitForLoad(tab.wc);
        return tab.info();
      }
      case 'browser.snapshot': {
        const tab = this.tab(params);
        await tab.cdp('Accessibility.enable');
        const { nodes } = /** @type {{ nodes: any[] }} */ (await tab.cdp('Accessibility.getFullAXTree'));
        const { tree, refs } = formatAxTree(nodes);
        tab.refs = refs;
        return { url: tab.wc.getURL(), title: tab.wc.getTitle(), tree };
      }
      case 'browser.screenshot': {
        const tab = this.tab(params);
        const { data } = /** @type {{ data: string }} */ (await tab.cdp('Page.captureScreenshot', { format: 'png', fromSurface: true }));
        const bytes = Buffer.from(data, 'base64');
        const { width, height } = pngSize(bytes);
        const dir = path.join(this.home, 'artifacts', 'browser');
        await fs.mkdir(dir, { recursive: true });
        const file = path.join(dir, `${tab.id}-${Date.now()}.png`);
        await fs.writeFile(file, bytes);
        await this.record({ path: file, kind: 'screenshot', bytes: bytes.length, mime: 'image/png', url: tab.wc.getURL(), sessionId: tab.sessionId, width, height });
        return { path: file, width, height };
      }
      case 'browser.view':
        return this.view(params);
      case 'browser.capture': {
        const tab = this.tab(params);
        const page = /** @type {any} */ (await this.inPage(tab, pageCall(capturePage, CAPTURE_LIMITS, componentOf)));
        if (!page || !Array.isArray(page.nodes)) throw new RpcError('unavailable', 'This tab shows no document to capture. Open a web page in it, then capture again.');
        return page;
      }
      case 'browser.measure': {
        const tab = this.tab(params);
        const attr = params.attr ?? 'data-cx';
        if (typeof attr !== 'string' || !/^[A-Za-z_][\w.:-]*$/.test(attr)) throw new RpcError('invalid_params', '`attr` must be an attribute name such as data-cx');
        const page = /** @type {any} */ (await this.inPage(tab, pageCall(measurePage, attr)));
        if (!page || !Array.isArray(page.parts)) throw new RpcError('unavailable', 'This tab shows no document to measure. Open a web page in it, then measure again.');
        return page;
      }
      case 'browser.pick': {
        const tab = this.tab(params);
        if (typeof params.on !== 'boolean') throw new RpcError('invalid_params', '`on` must be true to start picking or false to stop');
        if (params.on) await this.startPick(tab, params._command_session ?? params.session_id ?? tab.sessionId ?? null);
        else await this.stopPick(tab);
        return {};
      }
      case 'browser.console': {
        const tab = this.tab(params);
        const since = typeof params.since_ms === 'number' ? params.since_ms : 0;
        return { messages: tab.console.filter((message) => message.ts_ms >= since), omitted: tab.consoleOmitted, clipped: tab.consoleClipped };
      }
      case 'browser.network': {
        const tab = this.tab(params);
        return {
          omitted: tab.networkOmitted, clipped: tab.networkClipped,
          entries: tab.network.map((entry) => ({
            url: entry.url, method: entry.method, status: entry.status ?? null, mime: entry.mime ?? null,
            duration_ms: entry.duration_ms ?? null, failed: entry.failed ?? null,
          })),
        };
      }
      case 'browser.eval': {
        const tab = this.tab(params);
        return this.evaluate(tab, requireString(params, 'expression'));
      }
      case 'browser.click': {
        const tab = this.tab(params);
        await this.click(tab, requireString(params, 'target'));
        return { ok: true };
      }
      case 'browser.type': {
        const tab = this.tab(params);
        const text = requireString(params, 'text');
        const node = await this.resolve(tab, requireString(params, 'target'));
        await tab.cdp('DOM.focus', { backendNodeId: node });
        await tab.cdp('Input.insertText', { text });
        return { ok: true };
      }
      case 'browser.press': {
        const tab = this.tab(params);
        let events;
        try {
          events = keyEvents(requireString(params, 'key'));
        } catch (error) {
          throw new RpcError('invalid_params', error instanceof Error ? error.message : String(error));
        }
        await tab.cdp('Input.dispatchKeyEvent', events.down);
        await tab.cdp('Input.dispatchKeyEvent', events.up);
        return { ok: true };
      }
      case 'browser.metrics': {
        const tab = this.tab(params);
        await tab.cdp('Performance.enable');
        const { metrics } = /** @type {{ metrics: Array<{ name: string, value: number }> }} */ (await tab.cdp('Performance.getMetrics'));
        /** @type {Record<string, number>} */
        const out = {};
        for (const metric of metrics) out[metric.name] = metric.value;
        return { metrics: out };
      }
      case 'browser.cdp': {
        const tab = this.tab(params);
        return tab.cdp(requireString(params, 'method'), params.params && typeof params.params === 'object' ? params.params : {});
      }
      default:
        throw new RpcError('unknown_method', `unknown method \`${method}\``);
    }
  }

  /**
   * @param {string} url
   * @param {{ sessionId: string | null, activate: boolean, internal: boolean, size?: { width: number, height: number } | null }} options
   */
  async openTab(url, options) {
    const view = new WebContentsView({
      webPreferences: { partition: PARTITION, sandbox: true, contextIsolation: true, nodeIntegration: false, backgroundThrottling: false },
    });
    view.setBackgroundColor('#FFFFFF');
    const id = randomUUID().slice(0, 8);
    const tab = new Tab(id, view, { sessionId: options.sessionId, internal: options.internal });
    this.tabs.set(id, tab);
    this.window.contentView.addChildView(view);
    view.setBounds(this.bounds);
    view.setVisible(false);
    const wc = tab.wc;
    // A fresh view has no renderer until something loads; DevTools commands sent before that
    // wait forever. An empty page first gives the debugger a target from the very first request.
    await wc.loadURL('about:blank');
    wc.debugger.attach('1.3');
    wc.debugger.on('message', (_event, method, params) => tab.onEvent(method, params));
    tab.onPick = (pick, payload) => void this.picked(tab, pick, payload).catch((error) => this.log(`browser tab ${id} pick not published: ${error}`));
    wc.debugger.on('detach', (_event, reason) => this.log(`browser tab ${id} debugger detached: ${reason}`));
    await tab.cdp('Runtime.enable');
    await tab.cdp('Log.enable');
    await tab.cdp('Network.enable');
    await tab.cdp('Page.enable');
    if (options.size) {
      // Set before the page loads, so its first layout is already at this size. A background tab
      // is never shown, so the size of the pane does not matter to it.
      try {
        await tab.cdp('Emulation.setDeviceMetricsOverride', { width: options.size.width, height: options.size.height, deviceScaleFactor: 1, mobile: false });
      } catch (error) {
        this.closeTab(tab);
        throw new RpcError('invalid_params', `The browser refused a page of ${options.size.width} by ${options.size.height}: ${error instanceof Error ? error.message : String(error)}. Open it with a smaller width and height.`);
      }
    }
    for (const event of ['page-title-updated', 'did-start-loading', 'did-stop-loading', 'did-navigate', 'did-navigate-in-page']) {
      wc.on(/** @type {any} */ (event), () => this.changed());
    }
    // A page that opens a window gets a new tab instead.
    wc.setWindowOpenHandler(({ url: next }) => {
      void this.openTab(next, { sessionId: tab.sessionId, activate: true, internal: false }).catch((error) => this.log(`popup failed: ${error}`));
      return { action: 'deny' };
    });
    wc.on('destroyed', () => {
      if (this.tabs.get(id) === tab) this.forget(tab);
    });
    if (options.activate) this.activeId = id;
    this.layout();
    this.changed();
    await this.load(tab, url);
    return tab;
  }

  /**
   * @param {Tab} tab
   * @param {string} url
   */
  async load(tab, url) {
    tab.loadError = null;
    tab.refs = new Map();
    try {
      await tab.wc.loadURL(normalizeUrl(url));
    } catch (error) {
      // The tab stays, showing Chromium's error page; the caller learns why.
      tab.loadError = error instanceof Error ? error.message : String(error);
    }
    this.changed();
  }

  /** @param {Tab} tab */
  closeTab(tab) {
    this.forget(tab);
    if (!tab.wc.isDestroyed()) {
      try {
        tab.wc.debugger.detach();
      } catch {
        // Already detached.
      }
      this.window.contentView.removeChildView(tab.view);
      tab.wc.close();
    }
  }

  /** @param {Tab} tab */
  forget(tab) {
    this.tabs.delete(tab.id);
    if (this.activeId === tab.id) this.activeId = this.visibleTabs().at(-1)?.id ?? null;
    this.layout();
    this.changed();
  }

  visibleTabs() {
    return [...this.tabs.values()].filter((tab) => !tab.internal);
  }

  /** @param {any} params */
  tab(params) {
    const id = requireString(params, 'tab_id');
    const tab = this.tabs.get(id);
    if (!tab || (params._command_session && tab.sessionId !== params._command_session) || tab.wc.isDestroyed()) throw new RpcError('not_found', `no browser tab ${id}`);
    return tab;
  }

  /**
   * Resolve `ref=N` or a CSS selector to a backend DOM node id.
   * @param {Tab} tab
   * @param {string} target
   */
  async resolve(tab, target) {
    const parsed = parseTarget(target);
    if ('ref' in parsed) {
      const node = tab.refs.get(parsed.ref);
      if (node === undefined) throw new RpcError('not_found', `no element ref=${parsed.ref} in the last snapshot; take a new snapshot`);
      return node;
    }
    const { root } = /** @type {{ root: { nodeId: number } }} */ (await tab.cdp('DOM.getDocument', { depth: 0 }));
    const { nodeId } = /** @type {{ nodeId: number }} */ (await tab.cdp('DOM.querySelector', { nodeId: root.nodeId, selector: parsed.selector }));
    if (!nodeId) throw new RpcError('not_found', `no element matches ${parsed.selector}`);
    const { node } = /** @type {{ node: { backendNodeId: number } }} */ (await tab.cdp('DOM.describeNode', { nodeId }));
    return node.backendNodeId;
  }

  /**
   * A real click: scroll the element into view and press the mouse at its centre.
   * @param {Tab} tab
   * @param {string} target
   */
  async click(tab, target) {
    const backendNodeId = await this.resolve(tab, target);
    await tab.cdp('DOM.scrollIntoViewIfNeeded', { backendNodeId });
    const { quads } = /** @type {{ quads: number[][] }} */ (await tab.cdp('DOM.getContentQuads', { backendNodeId }));
    const quad = quads?.[0];
    if (!quad) throw new RpcError('not_found', `${target} has no visible box to click`);
    const x = (quad[0] + quad[2] + quad[4] + quad[6]) / 4;
    const y = (quad[1] + quad[3] + quad[5] + quad[7]) / 4;
    await tab.cdp('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y });
    await tab.cdp('Input.dispatchMouseEvent', { type: 'mousePressed', x, y, button: 'left', clickCount: 1 });
    await tab.cdp('Input.dispatchMouseEvent', { type: 'mouseReleased', x, y, button: 'left', clickCount: 1 });
  }

  /** Fresh pixels, never a caller-supplied file. The command session comes from the frame.
   * @param {any} params
   */
  async view(params) {
    if (typeof params._command_session !== 'string' || !params._command_session) {
      throw new RpcError('invalid_params', 'View a page through the worker connection for the session that opened its tab.');
    }
    const tab = this.tab(params);
    if (params.target != null && typeof params.target !== 'string') {
      throw new RpcError('invalid_params', 'Give target as ref=N or a CSS selector, or leave it empty for the viewport.');
    }
    const target = params.target?.trim() || null;
    if (target && target.length > 4096) throw new RpcError('invalid_params', 'The target is too long. Use a ref from a fresh browser snapshot.');

    const before = await tab.cdp('Page.getFrameTree');
    const frame = before.frameTree.frame;
    const metrics = await tab.cdp('Page.getLayoutMetrics');
    const viewport = metrics.cssVisualViewport;
    const layout = metrics.cssLayoutViewport;
    if (!viewport || !layout || ![viewport.pageX, viewport.pageY, viewport.clientWidth, viewport.clientHeight, layout.pageX, layout.pageY].every(Number.isFinite)
        || viewport.clientWidth <= 0 || viewport.clientHeight <= 0) {
      throw new RpcError('unavailable', 'The page has no visible viewport. Open the browser pane and try again.');
    }
    let clip = { x: viewport.pageX, y: viewport.pageY, width: viewport.clientWidth, height: viewport.clientHeight };
    let node = null;
    /** @type {number[][] | null} */
    let originalQuads = null;
    if (target) {
      node = await this.resolve(tab, target);
      const { quads } = await tab.cdp('DOM.getContentQuads', { backendNodeId: node });
      if (!Array.isArray(quads) || quads.length === 0 || quads.length > 1024
          || !quads.every((quad) => Array.isArray(quad) && quad.length === 8 && quad.every(Number.isFinite))) {
        throw new RpcError('not_found', 'The target has no visible box. Take a fresh snapshot or use run to scroll it into view.');
      }
      originalQuads = quads;
      // Content quads are layout-viewport-relative; capture clips use document CSS coordinates.
      // Clamp to the visual viewport as well (its offset differs when the page is zoomed).
      const xs = quads.flatMap((quad) => [quad[0], quad[2], quad[4], quad[6]]);
      const ys = quads.flatMap((quad) => [quad[1], quad[3], quad[5], quad[7]]);
      const left = Math.max(viewport.pageX, layout.pageX + Math.min(...xs));
      const top = Math.max(viewport.pageY, layout.pageY + Math.min(...ys));
      const right = Math.min(viewport.pageX + viewport.clientWidth, layout.pageX + Math.max(...xs));
      const bottom = Math.min(viewport.pageY + viewport.clientHeight, layout.pageY + Math.max(...ys));
      if (right <= left || bottom <= top) {
        throw new RpcError('not_found', 'The target is outside the viewport. Use run to scroll it into view, then take a fresh snapshot.');
      }
      clip = { x: left, y: top, width: right - left, height: bottom - top };
    }
    const scale = Math.min(1, VIEW_MAX_SIDE / clip.width, VIEW_MAX_SIDE / clip.height);
    const { data } = await tab.cdp('Page.captureScreenshot', {
      format: 'jpeg', quality: 85, fromSurface: true, captureBeyondViewport: false, clip: { ...clip, scale },
    });
    const capturedMs = Date.now();
    const after = await tab.cdp('Page.getFrameTree');
    const nextMetrics = await tab.cdp('Page.getLayoutMetrics');
    const nextViewport = nextMetrics.cssVisualViewport;
    const nextLayout = nextMetrics.cssLayoutViewport;
    if (after.frameTree.frame.id !== frame.id || after.frameTree.frame.loaderId !== frame.loaderId
        || after.frameTree.frame.url !== frame.url || !nextViewport || !nextLayout
        || nextLayout.pageX !== layout.pageX || nextLayout.pageY !== layout.pageY
        || ['pageX', 'pageY', 'clientWidth', 'clientHeight', 'scale'].some((key) => nextViewport[key] !== viewport[key])) {
      throw new RpcError('unavailable', 'The page moved during capture. Take a fresh snapshot, then view it again.');
    }
    if (node !== null && originalQuads) {
      const { quads } = await tab.cdp('DOM.getContentQuads', { backendNodeId: node });
      if (!Array.isArray(quads) || quads.length !== originalQuads.length
          || originalQuads.some((quad, index) => !Array.isArray(quads[index]) || quad.some((value, point) => value !== quads[index][point]))) {
        throw new RpcError('unavailable', 'The element moved during capture. Take a fresh snapshot, then view it again.');
      }
    }
    let image = nativeImage.createFromBuffer(Buffer.from(data, 'base64'));
    if (image.isEmpty()) throw new RpcError('unavailable', 'The page returned no image. View the page again.');
    const size = image.getSize();
    if (size.width <= 0 || size.height <= 0) throw new RpcError('unavailable', 'The page returned no visible pixels. View the page again.');
    const resize = Math.min(1, VIEW_MAX_SIDE / size.width, VIEW_MAX_SIDE / size.height);
    if (resize < 1) image = image.resize({ width: Math.max(1, Math.floor(size.width * resize)), height: Math.max(1, Math.floor(size.height * resize)), quality: 'best' });
    let bytes = image.toJPEG(85);
    if (bytes.length > VIEW_MAX_BYTES) bytes = image.toJPEG(60);
    if (bytes.length > VIEW_MAX_BYTES) throw new RpcError('unavailable', 'The image is too large. View a smaller visible element.');
    const { width, height } = image.getSize();
    const url = frame.url;
    const title = tab.wc.getTitle();
    const dir = path.join(this.home, 'artifacts', 'browser');
    await fs.mkdir(dir, { recursive: true });
    const file = path.join(dir, `${tab.id}-${randomUUID()}.jpg`);
    await fs.writeFile(file, bytes);
    await this.record({
      path: file, kind: 'screenshot', bytes: bytes.length, mime: 'image/jpeg', url, sessionId: tab.sessionId, width, height,
      captured_ms: capturedMs, ...(target ? { target } : {}), clip_x: clip.x, clip_y: clip.y, clip_width: clip.width, clip_height: clip.height,
    });
    return { path: file, url, title, width, height, captured_ms: capturedMs, clip, target, image: { mime_type: 'image/jpeg', data: bytes.toString('base64') } };
  }

  /**
   * @param {Tab} tab
   * @param {string} expression
   */
  async evaluate(tab, expression) {
    const response = /** @type {any} */ (await tab.cdp('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true, userGesture: true }));
    if (response.exceptionDetails) {
      const details = response.exceptionDetails;
      throw new RpcError('eval_error', details.exception?.description ?? details.text ?? 'evaluation threw');
    }
    const result = response.result ?? {};
    return { value: 'value' in result ? result.value : null, type: result.type ?? 'undefined' };
  }

  /**
   * Run a page-scripts.js call in the tab's page and return its value. A page that navigates
   * while it is read takes its script with it; the caller is told to read the new page.
   * @param {Tab} tab
   * @param {string} expression from `pageCall`
   * @param {number} [contextId] an isolated world; the page's own world when left out
   */
  async inPage(tab, expression, contextId) {
    const moved = () => new RpcError('unavailable', 'The page changed while it was read. Wait for it to finish loading, then run this again.');
    let response;
    try {
      response = /** @type {any} */ (await tab.cdp('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true, ...(contextId === undefined ? {} : { contextId }) }));
    } catch (error) {
      this.log(`browser tab ${tab.id} page read failed: ${error}`);
      throw moved();
    }
    if (response.exceptionDetails) {
      const details = response.exceptionDetails;
      const text = String(details.exception?.description ?? details.text ?? 'the page script threw');
      if (/context was destroyed|Promise was collected|Cannot find context/i.test(text)) throw moved();
      throw new RpcError('eval_error', `The page could not be read: ${text.split('\n')[0]}. Reload the page, then run this again.`);
    }
    return response.result && 'value' in response.result ? response.result.value : null;
  }

  /**
   * Put the picker into the tab's page (once, however often it is asked) and listen for its pick.
   * @param {Tab} tab
   * @param {string | null} sessionId the session the pick is for
   */
  async startPick(tab, sessionId) {
    let contextId;
    try {
      const { frameTree } = /** @type {any} */ (await tab.cdp('Page.getFrameTree'));
      await tab.cdp('Runtime.addBinding', { name: PICK_BINDING, executionContextName: PICK_WORLD });
      // The same name gives the same world again for this document.
      ({ executionContextId: contextId } = /** @type {any} */ (await tab.cdp('Page.createIsolatedWorld', { frameId: frameTree.frame.id, worldName: PICK_WORLD })));
    } catch (error) {
      this.log(`browser tab ${tab.id} picker not started: ${error}`);
      throw new RpcError('unavailable', 'The page changed while the picker was put in. Wait for it to finish loading, then turn picking on again.');
    }
    const on = await this.inPage(tab, pageCall(pagePicker, true, PICK_BINDING), contextId);
    if (on !== true) throw new RpcError('unavailable', 'This tab shows no document to pick from. Open a web page in it, then turn picking on again.');
    tab.pick = { contextId, sessionId };
    this.changed();
  }

  /** @param {Tab} tab */
  async stopPick(tab) {
    const pick = tab.pick;
    if (!pick) return;
    tab.pick = null;
    this.changed();
    try {
      await tab.cdp('Runtime.evaluate', { expression: pageCall(pagePicker, false, PICK_BINDING), contextId: pick.contextId, returnByValue: true });
    } catch {
      // The document that held the picker is gone, and the picker with it.
    }
  }

  /**
   * The picker reported: a pick, or that the person pressed Escape. The picker has already taken
   * itself out of the page.
   * @param {Tab} tab
   * @param {{ contextId: number, sessionId: string | null }} pick
   * @param {string} payload JSON from the picker
   */
  async picked(tab, pick, payload) {
    this.changed();
    let data;
    try {
      data = JSON.parse(payload);
    } catch {
      return;
    }
    const box = data?.box;
    if (!data || data.cancel === true || typeof data.selector !== 'string' || !data.selector || !box
        || ![box.x, box.y, box.w, box.h].every((value) => typeof value === 'number' && Number.isFinite(value))) return;
    // Component names live in the page's own world, which the picker's world cannot read.
    let component = '';
    try {
      const response = /** @type {any} */ (await tab.cdp('Runtime.evaluate', { expression: pageCall(componentAt, data.selector, componentOf), returnByValue: true }));
      if (typeof response.result?.value === 'string') component = response.result.value;
    } catch {
      // The page left after the click; the pick stands without a component name.
    }
    this.publish('browser.picked', {
      tab_id: tab.id, selector: data.selector, box: { x: box.x, y: box.y, w: box.w, h: box.h },
      tag: String(data.tag ?? ''), text: String(data.text ?? ''),
      ...(component ? { component } : {}), ...(pick.sessionId ? { session_id: pick.sessionId } : {}),
    });
  }

  /** Conformance self-test, run for real on a hidden tab. */
  async probe() {
    /** @type {Array<{ name: string, ok: boolean, detail: string, ms: number }>} */
    const checks = [];
    const timed = async (/** @type {string} */ name, /** @type {() => Promise<string>} */ run) => {
      const started = Date.now();
      try {
        checks.push({ name, ok: true, detail: await run(), ms: Date.now() - started });
      } catch (error) {
        checks.push({ name, ok: false, detail: error instanceof Error ? error.message : String(error), ms: Date.now() - started });
      }
    };
    const page = 'data:text/html,' + encodeURIComponent('<title>probe</title><button id="b" onclick="this.textContent=\'pressed\'">press</button><script>console.log("probe-ready")</script>');
    /** @type {Tab | null} */
    let tab = null;
    await timed('open', async () => {
      tab = await this.openTab(page, { sessionId: null, activate: false, internal: true });
      return tab.wc.getTitle();
    });
    if (tab) {
      const probeTab = /** @type {Tab} */ (tab);
      await timed('snapshot', async () => {
        const result = /** @type {{ tree: string }} */ (await this.handle('browser.snapshot', { tab_id: probeTab.id }));
        if (!/button "press" \[ref=\d+\]/.test(result.tree)) throw new Error(`snapshot lacks the button: ${result.tree}`);
        return 'button found with a ref';
      });
      await timed('eval', async () => {
        const result = /** @type {{ value: unknown }} */ (await this.evaluate(probeTab, '6 * 7'));
        if (result.value !== 42) throw new Error(`6 * 7 evaluated to ${JSON.stringify(result.value)}`);
        return '42';
      });
      await timed('console', async () => {
        if (!probeTab.console.some((message) => message.text === 'probe-ready')) throw new Error('console message not captured');
        return 'captured';
      });
      this.closeTab(probeTab);
    }
    return { ok: checks.length > 0 && checks.every((check) => check.ok), checks };
  }

  changed() {
    if (this.publishTimer) return;
    this.publishTimer = setTimeout(() => {
      this.publishTimer = null;
      this.publish('browser.tabs', { tabs: this.visibleTabs().map((tab) => tab.info()), active: this.activeId });
    }, 50);
  }
}

/**
 * @param {any} params
 * @param {string} field
 */
/**
 * The `url` to open. A command in the model's shells (`_command_session`) opens web pages only:
 * local files open in the app.
 * @param {any} params
 */
function requireUrl(params) {
  const url = requireString(params, 'url');
  if (!params._command_session) return url;
  const lower = url.trim().toLowerCase();
  const web = lower.startsWith('http://') || lower.startsWith('https://') || lower === 'about:blank' || lower.startsWith('data:');
  // A bare host (`example.com`) or host and port (`localhost:3000`).
  const bare = (!lower.startsWith('/') && !lower.includes(':')) || (!lower.includes('://') && /:\d+$/.test(lower));
  if (!web && !bare) throw new RpcError('invalid_params', 'command browser navigation supports web URLs; open local files in the app');
  return url;
}

/**
 * The page size `browser.open` asked for, or null. Only a background tab can have one: a shown
 * tab is as large as the browser pane.
 * @param {any} params
 * @param {boolean} background
 */
function openSize(params, background) {
  if (params.width == null && params.height == null) return null;
  for (const field of ['width', 'height']) {
    const value = params[field];
    if (value != null && (!Number.isInteger(value) || value <= 0)) throw new RpcError('invalid_params', `\`${field}\` must be a whole number of CSS pixels above zero`);
  }
  if (!background) throw new RpcError('invalid_params', '`width` and `height` size a background tab; add `background: true`, or leave them out for a tab shown in the pane');
  return { width: params.width ?? DEFAULT_BOUNDS.width, height: params.height ?? DEFAULT_BOUNDS.height };
}

function requireString(params, field) {
  const value = params?.[field];
  if (typeof value !== 'string' || value === '') throw new RpcError('invalid_params', `\`${field}\` must be a non-empty string`);
  return value;
}

/**
 * Resolve once a navigation that may just have started has finished.
 * @param {import('electron').WebContents} wc
 * @returns {Promise<void>}
 */
async function waitForLoad(wc) {
  // Back, forward and reload start loading asynchronously; give the navigation a moment to begin.
  if (!wc.isLoading()) await new Promise((resolve) => setTimeout(resolve, 50));
  if (!wc.isLoading()) return;
  await new Promise((resolve) => wc.once('did-stop-loading', () => resolve(undefined)));
}
