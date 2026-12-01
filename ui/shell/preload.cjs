// The renderer's only door into the shell. The workbench runs with no Node integration and with
// context isolation; this exposes these calls and nothing else:
//   setBrowserBounds      - where the browser pane is (the browser shell module lays the page there)
//   placeBrowserTabs      - where views show browser tabs: a batch of places, applied at once
//   setFullScreen         - the window's full screen on or off; resolves to whether it is on
//   onFullScreen          - the window entered or left full screen (the system's own way out too)
//   openWindow            - a view of the workbench in a window of its own (a second monitor)
//   closeWindow           - close that window
//   openWindows / onWindows - which views have their own window open now
//   onShortcut            - a key the shell caught while a page had the keyboard (`stage`)
//   pickFolder / pickFile - the native dialogs (Open project; a plugin executable to swap in)
//   pickPaths             - one dialog for files and folders together (attachments)
//   pathForFile           - the local path of a dropped or picked File (empty when it has none)
//   saveAttachment        - write pasted bytes where the chat flow's attachment store takes them in
//   reveal                - show a project file in Finder
//   openExternal          - an https page in the user's own browser (GitHub's sign-in), where
//                           every other link opens in the agent browser
//   loadState             - the slot state an earlier shell kept itself (the frame keeps it now:
//                           frame.ui_state), read once to move it into the frame
//   stateMoved            - the frame holds the slot state: the earlier shell's file is deleted
//   onNavigate            - a shell module asks the workbench to show a target (a session, a view)
const { contextBridge, ipcRenderer, webUtils } = require('electron');

contextBridge.exposeInMainWorld('cortexShell', {
  /** @param {{ x: number, y: number, width: number, height: number, visible: boolean }} bounds */
  setBrowserBounds(bounds) {
    if (!bounds || typeof bounds !== 'object') return;
    ipcRenderer.send('cortex:browser-bounds', {
      x: Number(bounds.x) || 0,
      y: Number(bounds.y) || 0,
      width: Number(bounds.width) || 0,
      height: Number(bounds.height) || 0,
      visible: Boolean(bounds.visible),
    });
  },
  /**
   * @param {Array<{ place: string, tab_id?: string | null, x: number, y: number, width: number, height: number, visible: boolean, scale?: number }>} list
   */
  placeBrowserTabs(list) {
    if (!Array.isArray(list)) return;
    const clean = [];
    for (const item of list.slice(0, 32)) {
      if (!item || typeof item !== 'object' || typeof item.place !== 'string' || !item.place) continue;
      clean.push({
        place: item.place.slice(0, 64),
        tab_id: typeof item.tab_id === 'string' ? item.tab_id.slice(0, 64) : null,
        x: Number(item.x) || 0,
        y: Number(item.y) || 0,
        width: Number(item.width) || 0,
        height: Number(item.height) || 0,
        visible: Boolean(item.visible),
        scale: Number(item.scale) > 0 ? Number(item.scale) : 1,
      });
    }
    if (clean.length > 0) ipcRenderer.send('cortex:browser-place', clean);
  },
  /** @param {boolean} on */
  setFullScreen(on) {
    return ipcRenderer.invoke('cortex:full-screen', Boolean(on));
  },
  /** @param {(on: boolean) => void} listener */
  onFullScreen(listener) {
    if (typeof listener !== 'function') return;
    ipcRenderer.on('cortex:full-screen-changed', (_event, on) => listener(Boolean(on)));
  },
  /** @param {string} view */
  openWindow(view) {
    return ipcRenderer.invoke('cortex:open-window', String(view));
  },
  /** @param {string} view */
  closeWindow(view) {
    return ipcRenderer.invoke('cortex:close-window', String(view));
  },
  openWindows() {
    return ipcRenderer.invoke('cortex:windows');
  },
  /** @param {(views: string[]) => void} listener */
  onWindows(listener) {
    if (typeof listener !== 'function') return;
    ipcRenderer.on('cortex:windows', (_event, views) => listener(Array.isArray(views) ? views.map(String) : []));
  },
  /** @param {(name: string) => void} listener */
  onShortcut(listener) {
    if (typeof listener !== 'function') return;
    ipcRenderer.on('cortex:shortcut', (_event, name) => listener(String(name)));
  },
  /** @param {string} [title] */
  pickFolder(title) {
    return ipcRenderer.invoke('cortex:pick-folder', typeof title === 'string' ? title : '');
  },
  /** @param {string} [title] */
  pickPaths(title) {
    return ipcRenderer.invoke('cortex:pick-paths', typeof title === 'string' ? title : '');
  },
  /** @param {File} file */
  pathForFile(file) {
    try {
      return webUtils.getPathForFile(file) || '';
    } catch {
      return '';
    }
  },
  /** @param {Uint8Array} bytes @param {string} name */
  saveAttachment(bytes, name) {
    return ipcRenderer.invoke('cortex:save-attachment', bytes, String(name ?? ''));
  },
  /** @param {string} title */
  pickFile(title) {
    return ipcRenderer.invoke('cortex:pick-file', String(title ?? ''));
  },
  /** @param {(target: unknown) => void} listener */
  onNavigate(listener) {
    if (typeof listener !== 'function') return;
    ipcRenderer.on('cortex:navigate', (_event, target) => listener(target));
  },
  /** @param {string} path */
  reveal(path) {
    return ipcRenderer.invoke('cortex:reveal', String(path));
  },
  /** @param {string} url */
  openExternal(url) {
    return ipcRenderer.invoke('cortex:open-external', String(url));
  },
  loadState() {
    return ipcRenderer.invoke('cortex:state-load');
  },
  stateMoved() {
    return ipcRenderer.invoke('cortex:state-moved');
  },
});
