# Workbench (`workbench`)

The window (`window@1`: the page the frame serves at `/ui/`, with the slot engine that loads every plugin's UI packages, the workbench layout and its Stage, a view's own window, the start-up splash, and React and `@cortex/sdk` for every plugin through its import map; a new version reloads open windows), the workbench's right pane host (`workbench.rightPane@1`: one view at a time from every `pane.<name>@1` plugin, as tabs) the brand band's connection mark (`workbench.band@1`: nothing while connected; "Connecting to the frame" or "Frame unreachable" in rubric otherwise), and Settings > Appearance (`settings.appearance@1`: the ground, Plate, Auto or Page).

One self-contained plugin folder, separable into its own repository (only `cc-protocol` and `@cortex/sdk` come from outside):

| Path | What |
|---|---|
| `plugin.toml` | identity, build commands and outputs, UI packages and their slots, shell modules, source location |
| `ui/` | one npm workspace (own `package-lock.json`, `@cortex/sdk` as a local dependency): `ui/band-connection` (workbench.band@1), `ui/right-pane` (workbench.rightPane@1), `ui/settings-appearance` (settings.appearance@1), `ui/window` (window@1; its `build.mjs` builds the SDK from source and puts it beside React in `dist/vendor/`); each package builds `dist/` with `manifest.json` |

## The Stage, full screen and a view's own window

The Stage is the right pane over the whole window: the sidebar, the dividers and the band step
out, and the conversation becomes a slim bar at the foot ("Tell Cortex what to change") that opens
upward into the conversation itself. Nothing is unmounted: the chat's slot is moved into the foot
row and hidden or shown there, so its state and scroll stay, and nothing slides (a browser page is
a native view that follows the boxes exactly, so it never trails an animation). The Design view's
Full window button turns it on (and brings the Design view to the front); Cmd+\ (Ctrl+\ elsewhere)
turns it on and off from anywhere, also while a browser page has the keyboard (the shell catches
the key there); Esc leaves it (first folding the open conversation), unless a text field or the
view itself used the Esc. Full screen (in the bar) adds the system's full screen; Esc and Leave
full window leave both.

A view's own window (`?window=<view>` on the workbench page, opened by the shell's `openWindow`)
shows `pane.<view>@1` alone with props `{ active: true, window: "own" }`. It loads the same state
from the frame but never saves it; values both windows show (`design.*`, `projectId`,
`sessionId`, `projectNode`, `view`) are kept in step through topic `ui.shared`
`{ from, key, value }` (each page load has its own `from` and skips its own echoes).

| Workbench state | What |
|---|---|
| `layout.stage` | the Stage is on (reset to false at every start) |
| `layout.talk` | the Stage's conversation is open above its bar |
| `layout.fullScreen` | this window is in the system's full screen (each window its own; set from the shell's `onFullScreen`) |
| `layout.stageFromFullScreen` | the Stage came with full screen: leaving full screen by the system's own controls leaves the Stage too |
| `layout.windows` | the views open in their own window now (`["design"]`), from the shell's `onWindows` |

The Stage's bar calls `frame.session.get`, `frame.session.create`, `chatflow-<flow>.state`,
`chatflow-<flow>.turn`, `chatflow-<flow>.steer` and `agents.steer` (a message is a turn, or a
steer of the run that is going), follows `journal.<session>` for whether a run is going, and
writes `chat.stick` after it sends.

## Build and run

```sh
cd ui && npm ci && npm run build && npm test     # after the SDK is built (cd ../../ui/sdk && npm run build)
cortex-pack build plugins/workbench                  # -> plugins/workbench/target/workbench-<version>-<target>.ccplugin
```

`cortex-pack build plugins/workbench --install` packs the folder into a `.ccplugin` that the frame installs (`frame.plugins.install`), which hot-swaps the UI packages together; Settings > Plugins disables and enables the whole plugin.
