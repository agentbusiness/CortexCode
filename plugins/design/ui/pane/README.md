# @cortex-ui/design-pane

The Design view: one mockup of the project on its board, with Look, Comment and Edit, and the
project's app running (Live), at device sizes, on the Stage or in a window of its own.

- **Plugin id:** `design.pane`
- **Slot:** `pane.design@1`
- **Build:** `npm run build` → `dist/` (`index.js`, `style.css`, `manifest.json`)

React, ReactDOM and `@cortex/sdk` are peer dependencies the workbench provides.

## Slot contract

- **Fills:** `pane.design@1` as `design.pane`
- **Props:** `{ active: boolean, window?: "own" }` (whether this view is the right pane's open tab: Live shows the page only then; `window: "own"` in a view's own window)
- **Hosts:** no slots. Beside Live: the comment rail (`src/live-rail.tsx`) in Comment, the edit rail (`src/live-edit.tsx`) in Edit. Under the board: the Style strip (`src/StyleStrip.tsx`, the templates piece's)
- **Workbench state read:** `design.remote` (what is shown from another computer: `{kind: "board", member, computer, mockup_id, title}` or `{kind: "app", member, computer, preview_id, project_id, name, role}`; null: this computer's own), `design.mockup` (the mockup shown; null: the project's newest), `design.mode` (`look` | `comment` | `edit`, on the Board and on Live), `design.compare` (`{mockup_id, screen_id, url}`: a built page to compare with a screen; null: the board), `design.surface` (`board` | `live`), `design.device` (a device key of `browser.devices`; null: Fit), `design.landscape` (the device on its side), `design.allSizes` (Live: phone, tablet and desktop side by side), `design.preview` (the preview shown when the project has several; null: the first running), `design.pick` (the last part of the running page picked, below), `design.pickPaused` (true while "Pin after I open it" lets the page be used: the picker waits), `layout.stage`, `layout.fullScreen`, `layout.windows`, `overlay.open`, `agents.defaultMode`, `projectId`, `sessionId`, the theme's ground
- **Workbench state written:** `design.remote`, `design.mockup`, `design.mode`, `design.compare`, `design.surface`, `design.device`, `design.landscape`, `design.allSizes`, `design.preview`, `design.pick`, `design.pickPaused`, `publish.open` (`{project_id}`: Publish; the publish plugin's card opens on it), `layout.stage`, `layout.talk`, `layout.stageFromFullScreen`, `layout.fullScreen` (own window), `pane.tab` (Full window), `chat.stick` (after a message to the conversation)
- **Own durable state (survives hot swaps):** none (the rail in view, the comment being written, the compare view and the Fit width last as long as the pane)
- **Frame methods called:** `design.mockup.list`, `design.mockup.get`, `design.mockup.delete`, `design.styles.read`, `design.approve`, `design.capture.run`, `design.option.create` (names `A`, `B`, `C`), `design.option.use`, `design.version.restore`, `design.comment.create`, `design.comment.edit`, `design.comment.delete`, `design.comment.send`, `design.live.comment.create`, `design.live.comment.list`, `design.live.comment.edit`, `design.live.comment.delete`, `design.live.comment.send`, `design.live.crop.read`, `design.live.edit`, `design.live.keep`, `design.live.undo`, `design.live.redo`, `design.live.handoff`, `browser.cdp` (the helper in the page, below), `templates.list`, `templates.get`, `templates.apply_style`, `templates.palette.from_color` (the Style strip), `design.export.run`, `design.import.run`, `design.screen.read` and `design.screen.write` (Add phone version: a copy at the device's width, named `<name> · <width>`), `tools.artifact.list`, `browser.tabs`, `browser.devices`, `browser.emulate`, `browser.open` (`owner`: Show it here, All sizes), `browser.close`, `browser.navigate` (All sizes kept on one page), `browser.reload`, `browser.pick` (`hold`, `mode`), `preview.list`, `preview.start.run`, `preview.logs.read`, `frame.journal.append` (a `note` for a run of hand edits), `frame.session.get`, `frame.session.create`, `chatflow-<flow>.state`, `chatflow-<flow>.turn`, `chatflow-<flow>.steer`, `agents.steer`; on the mesh (`src/mesh.tsx`): `design.server`, `mesh.peers`, `mesh.status`, `mesh.service.call` (a member's `design.boards.list|get|comment.send|live.comment.send` and `preview.remote.file.read|rewrite.edit`), `mesh.preview.list`, `mesh.preview.open`, `mesh.preview.close`, `mesh.follow`, `mesh.unfollow`, `mesh.presence.send`, `mesh.share.list|set|revoke`, `mesh.guest.invite|list|revoke`, `preview.share.set`
- **Topics followed:** `design.changed`, `design.boards.changed`, `design.live.changed`, `browser.tabs`, `browser.picked`, `preview.changed`, `templates.changed`, `mesh.changed`, `mesh.presence`
- **Shell bridge used:** `pickFile` (Import a file), `pathForFile` (a design file dropped on the view), `reveal` (Show the file), `placeBrowserTabs` (through `useBrowserPlacement`: places `design.live`, `design.all.phone`, `design.all.tablet`, `design.all.desktop`), `setFullScreen`, `openWindow`, `closeWindow`, `windowView`

Styles use the theme's tokens and primitives only. Nothing is imported from the renderer or from another plugin: the package builds alone.

## Two surfaces, one bar

The bar starts with **Board | Live**, then the mode (Look, Comment, and on the Board Edit), the
device bar, the Board's own controls, and **Full window** (the Stage, `layout.stage`) and **Own
window** (a second screen; in that window: Full screen and Back to one window).

**Live** shows the project's app, which the preview plugin runs: `preview.list {project_id}` ->
`{previews: [{preview_id, name, url, status: "starting"|"ready"|"failed"|"stopped", tab_id?,
note?}]}`, followed on `preview.changed {project_id, preview_id, status, url?, tab_id?}`. The tab
is the preview's `tab_id`, else the tab whose `owner` is `preview:<preview_id>`. While the app
starts its lines are shown as they come (`preview.logs.read {preview_id, after?}` -> `{lines,
next}`, read again every second); when it failed, its last lines and **Fix this** (one message to
the conversation, `texts.ts`); with none running, **Run the app** (`preview.start.run
{project_id}`); running without a tab, **Show it here** (`browser.open {url, owner:
"preview:<id>"}`).

The page is placed with `useBrowserPlacement` at place `design.live`: at a device's size, centred
in a light outline and scaled down to fit (the scale is said in words only when it is not full
size), or in **Fit** filling the view, with the frame's edge dragged to any width. **All sizes**
opens three background tabs of the same address (`owner: "design-all:<preview>:phone|tablet|desktop"`),
each laid out as the bar's device of its kind, side by side and each scaled to its third; a page
that goes elsewhere takes the other two with it; leaving All sizes closes them.

**Comment** on Live turns the page's picker on (`browser.pick {on: true, hold, mode: "point"|"box"}`;
held still unless Hold still is off; Point or Draw a box), in each tab shown. A pick
(`browser.picked`) becomes `design.pick`: `{tab_id, selector, box, tag, text, component?,
source?: {file, line, col, tier}, elements?, area?, session_id?, url, device, landscape,
preview_id, at}`. The picker stays off while `design.pick` is set; the rail sets it to null when
the pick is done with. Esc in the page leaves Comment; a page that loads again gets its picker
back.

**The device bar** (`devices.ts`, `device-bar.tsx`): Phone, Tablet, Desktop (the rows of
`browser.devices` marked `bar`), More sizes (every device, under its kind), Rotate, Fit, and on
Live All sizes. On Live it lays the tab out as the device (`browser.emulate`). On the Board it
tells the board the width (`{type: "width", width}`) and brings into view the open screen's
version for that kind of device (a screen's kind is its `width`: under 600 a phone, under 1100 a
tablet; a width or a word after its name when the width is not set); a screen without one is
offered **Add phone version** (or tablet, desktop).

## Comments and hand edits on the running app

**The helper in the page** (`live-page.js`, read as text, run by `live-world.ts`): an isolated
world `cortex-design` of the preview tab's page (`browser.cdp` `Page.getFrameTree`, then
`Page.createIsolatedWorld {frameId, worldName}`; each command one `Runtime.evaluate {expression,
contextId, returnByValue, awaitPromise}`). What it draws is in one closed shadow root in the top
layer, as the browser's picker draws: pins, the selection with its grip, the line saying where a
change lands with Keep and Drop, the line where a dragged part would go. Commands: `pins`,
`light`, `select`, `clear`, `bar`, `apply`, `revert`, `forget`, `read`, `edit_text`, `watch`,
`record`, `next`, `stop`. `next` answers the person's next act in the page (`pin`, `pins`, `keep`,
`drop`, `text_start`, `text`, `text_cancel`, `text_refused`, `move`, `move_cancel`): one call
waits on it at a time, asked again after each act. A page that loads again has a new world.

**Comment** (`live-rail.tsx`): a pick opens the comment field; Save is
`design.live.comment.create` (source place, selector, FNV-1a text hash, route, device, box or
drawn area, the steps of "Pin after I open it"), then the picker runs again. The comments are
listed by route (the page in view first), newest first; their pins are found again after a reload
by `data-cx-src`, then selector, then text hash; one found nowhere is "Lost its place" with its
crop. A press on a comment navigates the tab to its route (`browser.navigate`), sets its device
and lights its pin; a press on a pin lights its comment. **Send all** is
`design.live.comment.send`. "Pin after I open it" turns the picker off (`design.pickPaused`) and
keeps the clicks; Pin it brings the picker back.

**Edit** (`live-edit.tsx`; one size at a time): the picker selects a part; the rail offers the
project's colours (Fill, Text colour), Size, Inside and Between (Tight, Regular, Roomy), Corners
(Square, Soft, Round), Lay out (Row, Stack, Grid), Edit text (or a double-click in the page),
Duplicate, Delete, a drag of the corner mark in the page among its siblings, and "Tell Cortex what
to change here". A gesture is tried in the page at once, written by `design.live.edit`, and shown
with its line ("Changes Button.tsx: all 3 uses", "Changes the token --accent: the whole app",
"Changes this page only", "This changes all 3 cards. Change them all?", "Cortex will make this
change"), by the part in the page and in the rail; Enter or Keep keeps it (`design.live.keep`,
or `design.live.handoff`), Esc or Drop drops it. A kept change is checked once the page took it
(its hot reload, else a reload): the same, the tried style goes; different, "The page did not
take this change" and it goes to Cortex. Undo and Redo take back the steps kept here
(`design.live.undo`, `.redo`). Kept edits are told to the conversation in runs: one `note`
`{text, host_message: true, purpose: "design_edit", source: "live", edits}`.

**Compare**: a difference whose place the built page stamps (`file:line:col`) and that is a text
or a CSS property offers "Use the approved value": the same `design.live.edit`, line and Keep;
Keep saves and checks again.

## The pages it embeds

The design backend serves its own pages on this computer (`base_url` of `design.mockup.get`, plain
http on a loopback address; any other address is never embedded). The pane puts three of them in
frames:

| Page | Address | When |
|---|---|---|
| the board | `<base_url>/board/<mockup_id>?theme=light\|dark` | always, hidden behind the other two |
| compare | `<base_url>/compare/<mockup_id>/<screen_id>?url=<built url>&theme=…&session=<session id>` | while `design.compare` names a screen of the mockup shown |
| present | `<base_url>/present/<mockup_id>?theme=…` | after Present, until `present_end` or Back to the mockup |

Every message is `{cx: "design", type, …}` through `window.postMessage`. The pane posts to the
page server's origin, and takes a message only when its origin is that origin and its source is
the frame the pane holds; the pages take messages only from `window.parent`.

Pane to board:

| `type` | Fields | What |
|---|---|---|
| `mode` | `mode` | Look, Comment or Edit |
| `focus` | `screen_id` | bring one screen into view |
| `zoom` | `to`: `fit` \| `in` \| `out` | the Fit, In and Out detents (no number is shown) |
| `insert_part` | `name`, `html` | a part of the project, carried by the pointer until it is dropped |
| `undo`, `redo` | | |
| `apply_style` | `value`, and `prop`, or `kind` and `name` | a style on the selection; without `prop` the board picks the property from the token's kind |
| `select` | `part`, `screen_id?` | select a part (Layers) |
| `move_part` | `part`, `into`, `before?`, `screen_id?` | a drag in Layers; the board makes it a `move` Op |
| `comment_focus` | `comment_id` | light a comment's pin up and bring it into view |
| `comment_cancel` | | the comment being written was dropped |
| `width` | `width` (null: Fit) | the device bar's width: each screen shows only its version of that kind (its `width`; a width after its name for an old mockup whose width is the default), and one without shows itself with "No phone version yet" |
| `preview_vars` | `vars: [{name, value}]` or null | a style tried on every screen without saving (the Style strip): custom properties on each screen's root; null puts the stored values back |
| `refresh` | | read the mockup again |

Board to pane:

| `type` | Fields | What the pane does |
|---|---|---|
| `ready` | `mockup_id` | sends the mode |
| `selection` | `screen_id`, `parts: [{part, tag, text, box, styles}]` | the open screen; the selected rows of Layers |
| `comment_draft` | `screen_id`, `part`, `selector`, `box` | opens the comment field in the rail |
| `comment_open` | `comment_id` | scrolls the rail to that comment |
| `comment_cancel` | | closes the comment field |
| `comments` | `pins: [{comment_id, n, screen_id, part}]`, `orphaned: [comment_id]` | the rail's numbers are the pins' numbers; lost comments are marked |
| `outline` | `screen_id`, `nodes: [{part, parent, tag, name}]` | Layers |
| `edited` | `screen_id`, `version`, `summary` | a note to the conversation, one per run of edits |
| `ask` | `screen_id`, `part`, `text` | a message to the conversation |
| `history` | `can_undo`, `can_redo` | Undo and Redo |

Pane to compare: `view {view: "side"|"overlay"|"swipe"}`, `check {session_id?}`,
`show_difference {index}`. Compare to pane: `comparing`, `compared {pass, matched, differences}`,
`compare_failed {text}`, `difference {index}`. The compare page runs `design.compare.run` itself,
once when it opens and again on `check`.

Present to pane: `present_end`.

## Hand edits and the conversation

Each `edited` message is kept with its mockup and conversation; after four seconds without
another, the run is written as one journal entry of kind `note`: `{text, host_message: true,
purpose: "design_edit", mockup_id, screen_id, version, edits: [summary]}`. The chat flow gives a
note with `host_message` to the model as a host message, and the conversation draws one line per
edit ("You moved Format above Period."). No run starts.

## On the mesh

**From the mesh** (the bar) lists the running apps and boards the person's other computers share
with this one; a click opens one. A member's app is shown on Live like this project's own (with
a badge: Direct, Nearby, Through relay); its comments and hand edits go to the member
(`live-rail.tsx`, `live-edit.tsx`). A member's board is the board page with `?member=<node>`, Look
and Comment only; its comments go to the member as they are saved. **Back to mine** returns to
this computer's own. **Share** (the bar, this computer's board or app) is one switch, "Let my
mesh see this", a guest's link for a board (For a day, For a week; copied and shown once), and who
has access with Remove. On any board, others' pointers and selections are drawn by the board
(`presence` message) and **Follow <name>** moves this view with theirs (`follow_view`); the board
reports ours as `pointer` (at most five a second, only while it moves).
