# Browser (`browser`)

The agent browser (`browser@1`). Its backend is the Electron shell module in `shell/`: it serves `browser@1` over its own frame connection from Electron's main process, with WebContentsView tabs driven through the Chrome DevTools Protocol on a persistent profile in CORTEX_HOME, laid over the right pane's Browser view (`ui/pane`, `pane.browser@1`).

One self-contained plugin folder, separable into its own repository (only `cc-protocol` and `@cortex/sdk` come from outside):

## Rendered evidence for workers

`browser.view` captures fresh pixels of a command session's own tab, optionally restricted to a visible element. The worker-facing `view_page` MCP tool returns the image itself; `browser.screenshot` continues to return a saved PNG file. View images are JPEGs bounded to 1536 pixels per side and 2 MiB, with graph-linked artifact metadata and the original crop coordinates. The operation accepts no input file path and checks document/viewport/element movement around capture. Offscreen elements require normal browser commands and a fresh snapshot.

Source added 21 November 2026; not built, installed or run by this work. See [the worker guide](../../docs/WORKER-VISUAL-EVIDENCE.md) for ownership, client requirements and validation limits.

## Reading a page for the design module

Three methods read a page as elements rather than as pixels or an accessibility tree. A command in the model's shells may call them on its own session's tabs; the app may call them on any tab.

`browser.capture {tab_id}` returns `{url, title, width, height, nodes}`: the page's visible elements in document order. Each node has a numeric `id`, its `parent`, the `tag`, a short list of attributes (`id`, `class`, `href`, `src`, `alt`, `type`, `value`, `placeholder`, `role`, `aria-label`, `data-cx`, test ids), the text directly inside it, its `box` (`{x, y, w, h}` in CSS pixels from the top left of the page) and its `styles` from a fixed list: layout, box, colours, borders and type. A style the element would have anyway is left out: its tag's built-in value, or what it inherits. Sizes are the values the page set (`auto`, `50%`, `1fr`), not the pixels they came to. An inline `svg` is one node with its markup in `text`; images keep an absolute `src`; open shadow roots and frames of the same origin are walked; a frame of another origin is one empty box. Where React or Vue names a component, its top element carries it as `data-component`. When text and child elements are mixed, `flow` gives both in order.

Not captured: elements that are not drawn, `script`, `style`, `noscript`, closed shadow roots, password and hidden fields, canvas pixels, web font files. A page with more than 20,000 visible elements is cut by depth, not by position: every element down to one depth is returned, each element at that depth carries the text of what was inside it, `collapsed` lists those elements and `omitted` counts what was folded away.

`browser.pick {tab_id, on}` turns an element picker in the page on or off. While it is on, the element under the pointer is outlined and nothing in the page can be pressed. A click publishes topic `browser.picked {tab_id, selector, box, tag, text, component?, session_id?}` and turns picking off; Escape (when the page has the keyboard) or `on: false` cancels; a navigation clears it. The selector is the element's id, test id or `data-cx` when that names it alone, else the path of child steps from the nearest such element above. A frame, and a component with a shadow root, is picked as one element. `picking` in the tab list (`browser.tabs`) says whether a tab's picker is on. The picker runs in its own JavaScript world in the page, so the page's scripts can neither see it nor fake a pick.

`browser.measure {tab_id, attr}` returns `{width, height, parts, overflow, overlap}` for every element that carries the attribute (`data-cx` when left out): the attribute's value as `part`, the `parent` part, the box rounded to half a pixel, the text when no part is inside it, and the computed styles a comparison needs. `overflow` lists the parts whose content does not fit their box or that reach past the viewport's width; `overlap` lists pairs of sibling parts whose boxes share more than 1 px. It waits for the page's fonts and two animation frames first; `fonts_ready: false` says the fonts did not arrive within five seconds.

To measure at a set size, open the page with `browser.open {url, background: true, width, height}`: a background tab is laid out at that size in CSS pixels, at device scale factor 1, whatever the size of the browser pane. A shown tab is as large as the pane, so the two are refused for it.

Source added 29 November 2026; not built, installed or run by this work.

## Where tabs show, device sizes, owned tabs and the picker's source places

**Places.** Views report the boxes they keep for pages (`useBrowserPlacement` in `@cortex/sdk`,
batched per animation frame into one IPC message `cortex:browser-place` `[{place, tab_id, x, y,
width, height, visible, scale}]` from the window that sends it). A tab shows in the visible place
that claimed it last (a place claims when it appears or is given another tab); a hidden place lets
go; a place whose `tab_id` is null shows the Browser view's own tab (`place: "browser"`). A place in
another workbench window moves the tab's view into that window; when that window closes its tabs
come back to the main one, hidden. Renderers that only report the Browser view's bounds
(`cortex:browser-bounds`) still work.

**Device sizes.** `browser.devices {}` -> `{devices: [{key, label, group, width, height, dpr,
touch, mobile, user_agent, bar, verified}]}` is shipped data, `data/devices.toml`, read at every
call from the live folder (`<home>/live/plugins/browser/data/devices.toml`, else the installed
package). `verified` is empty on every row: the sizes and user agents are not checked yet.
`browser.emulate {tab_id, device: string|null, landscape?}` -> `{tab_id, device, landscape, width,
height}` lays any tab out as the device (`Emulation.setDeviceMetricsOverride` with the pixel density,
`mobile` and the screen's orientation, `setUserAgentOverride` with client hints read from a Chromium
user agent, `setTouchEmulationEnabled`, `setEmitTouchEventsForMouse`) and reloads it, so the page
reads its user agent and touch again; `device: null` lays it out as itself again. A shown tab is
drawn at the device's size; the place's `scale` (at most 1) is passed as the metrics' `scale`, so
a device larger than its place is drawn smaller there. Neither method is a command of the model's
shells.

**Owned tabs.** `browser.open {url, owner}` (`preview:<id>`, `design-all:<preview>:<kind>`): an
owned tab is never the Browser view's tab (it is not activated, and the Browser view leaves it out
of its strip); `browser.tabs` lists it with `owner` (a background tab too, when it has an owner),
and a view shows it by id. After a failed load it loads its address again by itself, quietly, after
1, 2, 4, 8 and then every 10 seconds, until the server answers (the route is kept). Every tab in
`browser.tabs` carries `owner`, `device` and `landscape`.

**The picker.** `browser.pick {tab_id, on, session_id?, hold?, mode?: "point"|"box"}`. While it is
on: the element under the pointer lights up with its name ("Export button"); Up and Down step to
the parent and back, Left and Right to the siblings, Enter picks; Shift with a click or Enter adds
and keeps picking; a drag (every press in `box` mode) draws a box, and letting go picks the box and
the elements it covers whole (the outermost, largest first, at most 20) under the smallest element
holding them; Escape cancels. `hold` pauses CSS animations and transitions (a style the picker puts
in the page) and the page's timeline (`Animation.setPlaybackRate 0`) until picking ends. Picking
gives the tab the keyboard. `browser.picked` gains `source?: {file, line, col, tier}` (on the
element and on each of `elements`), `elements: [{selector, box, tag, text, component?, source?}]`
and `area?: {x, y, w, h}`; it is published before the tab list says picking is off.

`source` comes from, in order: a `data-cx-src="<file>:<line>:<col>"` on the element or one above it
(`tier: "stamped"`, put there by a dev server; the preview plugin's), else the framework's
development data read in the page's own world (`tier: "runtime"`): React before 19 `_debugSource`
(a file on disk), React 19 `_debugStack` (a place in a served script, mapped back through the
script's source map, fetched through the browser's own profile and kept for the last 32 scripts),
Svelte `__svelte_meta.loc`, Vue's component `__file` (line and column 0: not known). A mapped file
is relative to the dev server's root where the map names it so (`src/app.tsx`), else as named.

Source added 30 November 2026; not built, installed or run by this work. The `scale` of the device
metrics drawing a page smaller inside a `WebContentsView` is not checked yet.

## Files

| Path | What |
|---|---|
| `plugin.toml` | identity, build commands and outputs, UI packages and their slots, shell modules, source location |
| `ui/` | one npm workspace (own `package-lock.json`, `@cortex/sdk` as a local dependency): `ui/pane` (pane.browser@1); each package builds `dist/` with `manifest.json` |
| `shell/` | Electron main-process module `browser.shell-module` (serves `browser`); no build step |
| `data/` | `devices.toml`: the devices `browser.emulate` knows (merged into the live folder) |

## Build and run

```sh
cd ui && npm ci && npm run build && npm test     # after the SDK is built (cd ../../ui/sdk && npm run build)
cortex-pack build plugins/browser                  # -> plugins/browser/target/browser-<version>-<target>.ccplugin
```

`cortex-pack build plugins/browser --install` packs the folder into a `.ccplugin` that the frame installs (`frame.plugins.install`), which hot-swaps the UI package and shell module together; Settings > Plugins disables and enables the whole plugin.
