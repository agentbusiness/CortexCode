# @cortex-ui/design-pane

The Design view: one mockup of the project on its board, with Look, Comment and Edit.

- **Plugin id:** `design.pane`
- **Slot:** `pane.design@1`
- **Build:** `npm run build` → `dist/` (`index.js`, `style.css`, `manifest.json`)

React, ReactDOM and `@cortex/sdk` are peer dependencies the workbench provides.

## Slot contract

- **Fills:** `pane.design@1` as `design.pane`
- **Props:** `{ active: boolean }` (whether this view is the right pane's open tab; not read)
- **Hosts:** no slots
- **Workbench state read:** `design.mockup` (the mockup shown; null: the project's newest), `design.mode` (`look` | `comment` | `edit`), `design.compare` (`{mockup_id, screen_id, url}`: a built page to compare with a screen; null: the board), `agents.defaultMode`, `projectId`, `sessionId`, the theme's ground
- **Workbench state written:** `design.mockup`, `design.mode`, `design.compare`, `chat.stick` (after a message to the conversation)
- **Own durable state (survives hot swaps):** none (the rail in view, the comment being written and the compare view last as long as the pane)
- **Frame methods called:** `design.mockup.list`, `design.mockup.get`, `design.mockup.delete`, `design.styles.read`, `design.approve`, `design.capture.run`, `design.option.create` (names `A`, `B`, `C`), `design.option.use`, `design.version.restore`, `design.comment.create`, `design.comment.edit`, `design.comment.delete`, `design.comment.send`, `design.export.run`, `design.import.run`, `tools.artifact.list`, `browser.tabs`, `frame.journal.append` (a `note` for a run of hand edits), `frame.session.get`, `frame.session.create`, `chatflow-<flow>.state`, `chatflow-<flow>.turn`, `chatflow-<flow>.steer`, `agents.steer`
- **Topics followed:** `design.changed`, `browser.tabs`
- **Shell bridge used:** `pickFile` (Import a file), `pathForFile` (a design file dropped on the view), `reveal` (Show the file)

Styles use the theme's tokens and primitives only. Nothing is imported from the renderer or from another plugin: the package builds alone.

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
