# Design (`design`)

Mockups a person designs by chat, by comments and by hand, approves, and gets built exactly as
seen. A mockup is real HTML and CSS; every element of a stored screen carries a stable part id
(`data-cx="p7"`) that comments, edits and the build check address. Contract: `design@1`
(`protocol/src/contracts/design.rs`). Design: `docs/DESIGN-MODULE-PLAN.md`.

Rules it keeps: the graph is the only record (mockups, screens, versions, comments, notes, a
project's style set with its tokens and parts are nodes; every edit goes to stream
`design.edits`); a mockup's bytes are files under `<home>/designs/<mockup_id>/v<n>/`, a version
directory written once and never changed, and a part's markup is a file under
`<home>/designs/styles/<project>/parts/`; a thing that is gone is retired, and the bytes of a
project go when the project is deleted. Changes to a mockup run one after another on one writer
task fed by a channel: no lock. The browser is optional: without it comments are sent without
pictures, and capture, compare and picture exports say so.

| Path | What |
|---|---|
| `plugin.toml` | identity, build command and output, provides / publishes / uses, the UI packages, `data/` |
| `backend/` | Cargo workspace (depends on `cc-protocol` and `cc-lang-kit` by path; `zip`, `flate2` and `zstd` for Figma files), binary `cc-design`: category `design`, contract `design@1` |
| `backend/board/` | the board's pages and scripts, built into the binary (`include_str!`) |
| `ui/pane/`, `ui/entries/` | `pane.design@1` and `chat.entry.mockup@1` |
| `data/skills/` | `design-mockup`, `design-from-app`, `design-match` and `applies.toml` |

## Backend modules (`backend/src/`)

| File | What |
|---|---|
| `main.rs` | hello (`provides`, `commands`), the probe, activation |
| `service.rs` | `Core`: dispatch; mockups, screens, versions, options, approval, notes, the outline; one new version per change |
| `writer.rs` | the one task that makes changes to a mockup, in the order they arrive |
| `store.rs` | the records in the graph (`memory.graph.*`) and the edit stream |
| `files.rs` | version directories, their SHA-256, assets, part files |
| `html.rs` | the HTML tokenizer and serializer, part ids, every `Op`, a part's markup |
| `comments.rs` | comments, and sending the open ones to a session as one message |
| `server.rs` | the local page server |
| `styles.rs` | `design.styles.read`: custom properties (the default theme's values), token files, the Tailwind theme, `DESIGN.md`; kept as `StyleSet`, `Token` and `Part` records |
| `tokenfiles.rs` | Design Tokens (DTCG) and Style Dictionary JSON, a Tailwind config (parsed, never run), `DESIGN.md`: read and written |
| `parts.rs`, `jsx.rs` | the project's components from the code graph and its component classes; a component's static HTML form |
| `capture.rs` | `design.capture.run`: a page of a browser tab as a clean screen, its repeated structures as parts |
| `compare.rs`, `color.rs` | `design.compare.run`: the built page against a screen, part by part, at each width; CIEDE2000 |
| `export.rs`, `import.rs` | `design.export.run`, `design.import.run` |
| `pen.rs`, `fig.rs` | a pen.dev file and a Figma file (or Figma's clipboard) as screens, tokens and parts |
| `icons.rs` | `design.icons.list` / `.read`: the icon sets in the project's `node_modules` |
| `serve.rs` | `design.serve.resolve`: how the language plugins say the project is served |
| `browser.rs` | background tabs of the built-in browser, by method name |
| `share.rs`, `skills.rs` | `design.shares` (services `design.mockups` and `design.boards`), `design.skills` / `design.skill` |

## Methods

| Method | What it does |
|---|---|
| `design.mockup.create` / `.list` / `.get` / `.delete` | `{project_id, session_id?, title}` -> `{mockup}`; a project's mockups; one with its screens, versions, comments, notes and `base_url`; retire one with its screens, comments, notes and versions (the files stay until the project is deleted) |
| `design.screen.write` | `{mockup_id, screen_id?, name, html, css?, width?, height?, by, note?}` -> `{screen, version}`. A fragment is wrapped in `<body>`; every element that draws gets a `data-cx`; ids already there are kept |
| `design.screen.edit` | `{mockup_id, screen_id, ops, by, note?}` -> `{version, html, created?}`. All operations apply or none |
| `design.screen.read` / `.delete` | a screen's HTML and CSS of a version; retire a screen |
| `design.version.restore` | `{mockup_id, n}` -> `{version}`: a new version with version `n`'s content |
| `design.comment.create` / `.list` / `.edit` / `.delete` | comments pinned to parts; a comment whose part goes becomes `orphaned` |
| `design.comment.send` | `{mockup_id, session_id, mode?}` -> `{sent}`: the open comments as one message (steer when a run is going, else a turn in `mode`: `ask` or `auto`, the mode of the session's composer), each with its part's markup and a picture of the part |
| `design.note.create` / `.edit` / `.delete` | `{mockup_id, x, y, w, h, text, tone?}` -> `{note}`; `{note_id, x?, y?, w?, h?, text?, tone?}` -> `{note}`; `{note_id}` -> `{}`. A note is a box of text on the board; `tone`: `plain`, `accent`, `warn`, `good` |
| `design.outline` | `{mockup_id, screen_id}` -> `{nodes: [{part, parent?, tag, name}]}`: a screen's parts in document order |
| `design.option.create` / `.use` | copies of a screen as its options; keep one, retire its siblings and the screen it replaces |
| `design.approve` | freezes the current version as the approved one |
| `design.styles.read` | `{project_id, refresh?}` -> `{tokens, parts}`: answered from the records while the files it was read from are the same and none is newer; `refresh` reads the code again |
| `design.capture.run` | `{project_id, tab_id, session_id?, title?}` -> `{mockup, screen, parts?, notes?}`: `parts` are the repeated structures registered, `notes` say what was left out and which pictures load from a server on this computer |
| `design.compare.run` | `{mockup_id, screen_id, version?, url, session_id?}` -> `{pass, matched, differences, reference_path?, built_path?, widths?, notes?}`. A screen of the same name with a width after it (`Reports · 390`) is compared at that width; one with a state after it (`Reports · hover`) only for presence and text. A difference carries `width` when several widths were compared |
| `design.export.run` | formats `html`, `svg`, `project` (pages and stylesheets through `tools.save`, so each is a step that can be undone), `tokens` (DTCG), `design-md`, `png`, `jpeg`, `webp`, `pdf` |
| `design.import.run` | `{project_id, path, format?}` -> `{mockup?, tokens, parts, notes?}`. `html` (also Figma's clipboard saved as a page), `svg`, `pen`, `fig`: a new mockup; `tokens`, `design-md`: the project's tokens, no mockup |
| `design.icons.list` / `.read` | `{project_id, query?}` -> `{sets: [{set, count}], icons: [{set, name}]}`; `{project_id, set, name}` -> `{svg}` (no scripts, event attributes or references outside the drawing) |
| `design.serve.resolve` | `{project_id}` -> `{command?, url?, name?, ready?}`: the first server the project's language plugins declare that applies; nothing is started |
| `design.server` | `{}` -> `{base_url}` |
| `design.shares` | the services `design.mockups` (any app and its model) and `design.boards` (the design plugin of another computer: `list`, `get`, `screen.read`, `asset.read`, `comment.list`, `comment.send`) |

Event: `design.changed` (`{mockup_id, screen_id?, version?, kind}`).

## The page server

`base_url = http://127.0.0.1:<port>/<key>` (a free port, a random key per process). Under it:
`/board/<mockup_id>`, `/board/assets/<file>`, `/screen/<mockup_id>/<version or "latest">/<screen_id>`,
`/screen/<mockup_id>/<version or "latest">/assets/<file>`, `/compare/<mockup_id>/<screen_id>?url=…`,
`/present/<mockup_id>`, `POST /call` (`{method, params}` -> `{ok: true, result}` or
`{ok: false, error: {code, message}}`, always status 200; only a request whose `Origin` is this
origin may call, as `application/json`: another origin, `null`, and a request without an origin
that the browser does not mark `same-origin` are refused) and `/events` (server-sent events: each `design.changed` as `data: <json>`;
`event: resync` when a listener fell behind). A screen is served with a content policy that lets
it load only from this origin, pictures alone from any `http` or `https` address (a captured
screen keeps its pictures by their address), and connect to nothing.

## Build

```sh
cd backend && cargo build --release
cortex-pack build plugins/design --install
```

The probe parses, stamps and edits a screen, writes a version to a scratch folder and reads it
back, lists the skills, starts the page server, checks the share declarations and reads a
stylesheet's tokens.

## Wiring outside this folder

The plugin relies on these in files it does not own (all in place):

1. `protocol/src/contracts/mod.rs`, `CATEGORIES`: `("design", "design@1")` (the frame refuses
   a category it does not know). This is a frame-interface change: it takes a new frame.
2. `protocol/src/contracts/skills.rs`, `CARRIERS`: `("design@1", "skills")`, so the catalog
   lists `design.skills` and reads `skill://design/<name>` with `design.skill`.
3. `plugins/tools/backend/cx/src/registry.rs`: the `cx design …` commands the skills name:

   | Command | Method | Arguments | Prints |
   |---|---|---|---|
   | `design mockups` | `design.mockup.list` | project from the context | `id  [status]  v<version>  title` per mockup |
   | `design styles [--refresh]` | `design.styles.read` | project from the context | `name  kind  value` per token, then `part  name  source` per part |
   | `design screen <mockup_id> <screen_id> [--version n]` | `design.screen.read` | | the HTML, a blank line, the CSS |
   | `design outline <mockup_id> <screen_id>` | `design.outline` | | `part  tag  name` per part, indented by depth |
   | `design comments <mockup_id> [--state s]` | `design.comment.list` | | `id  [state]  screen  part  text` per comment |
   | `design capture <tab_id> [--title t]` | `design.capture.run` | project and session from the context | `mockup <id>  screen <id>`, then each note on its own line |
   | `design compare <mockup_id>/<screen_id> <url> [--version n]` | `design.compare.run` | the first word split at `/`; session from the context | `matches (<n> parts)` or `<i>. <text>  <source>` per difference, then each note |
   | `design export <mockup_id> <format> [--screen-id s] [--into dir]` | `design.export.run` | | one path per line |
   | `design import <path> [--format f]` | `design.import.run` | project from the context | `mockup <id>` or `<n> tokens`, then each note |
   | `design icons [query]` | `design.icons.list` | project from the context | `set  count` per set; with a query `set  name` per icon |
   | `design icon <set> <name>` | `design.icons.read` | project from the context | the SVG |
   | `design serve` | `design.serve.resolve` | project from the context | `<command>  <url>`, or `no server declared for this project` |

4. `docs/GRAPH-MODEL.md`: the records in the head of `backend/src/store.rs`.
5. `protocol/src/contracts/lang.rs` (changed with this plugin): `Server` and `Description.servers`,
   and `lang/servers.rs` (which declared server applies to a project). `lang-kit/src/pack.rs`
   passes a pack's `servers()` into its description; `plugins/lang-web` declares a static file
   server and `plugins/lang-typescript` the dev scripts of Next, Astro, SvelteKit, Vite and
   Create React App. A host that runs a `screen` check starts the command `design.serve.resolve`
   answers and stops it after.
6. `plugins/design/ui/pane`: `design.comment.send` takes `mode` (the composer's `ask` or `auto`).
7. `backend/board/notes.js`, when it is written, is added to the board's files in
   `backend/src/server.rs` (`BOARD`), as every board file is.
