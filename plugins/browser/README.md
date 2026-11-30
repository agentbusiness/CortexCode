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

## Files

| Path | What |
|---|---|
| `plugin.toml` | identity, build commands and outputs, UI packages and their slots, shell modules, source location |
| `ui/` | one npm workspace (own `package-lock.json`, `@cortex/sdk` as a local dependency): `ui/pane` (pane.browser@1); each package builds `dist/` with `manifest.json` |
| `shell/` | Electron main-process module `browser.shell-module` (serves `browser`); no build step |

## Build and run

```sh
cd ui && npm ci && npm run build && npm test     # after the SDK is built (cd ../../ui/sdk && npm run build)
cortex-pack build plugins/browser                  # -> plugins/browser/target/browser-<version>-<target>.ccplugin
```

`cortex-pack build plugins/browser --install` packs the folder into a `.ccplugin` that the frame installs (`frame.plugins.install`), which hot-swaps the UI package and shell module together; Settings > Plugins disables and enables the whole plugin.
