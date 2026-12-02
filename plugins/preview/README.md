# Preview (`preview`)

The project's app, running and kept running. What the project declares runs as a background job
on a free port, is watched until it answers, is restarted when it crashes, is shown in a browser
tab of its own, and what goes wrong in it is pushed as events. The person never chooses a port and
never configures anything: "Run the app" just works, progress shows from the first second, and a
failure is one card with its cause in plain words and Fix this. Contract: `preview@1`
(`protocol/src/contracts/preview.rs`). Design: `docs/BUILDER-PLAN.md` section 3 and 4.1 (tier A).

Rules it keeps: the graph is the only record (previews, the commands the person gave, the names of
a project's secrets are nodes; every event goes to stream `preview.events`); a secret's value is in
the Keychain (macOS) or the Secret Service (Linux) and reaches the app's process through a lookup
the command makes when it starts, never through a file; the job's output is the tools plugin's
artifact. The live state is held by one task fed by a channel: no lock. The browser is optional:
without it a preview runs and reports its build errors, and opens its tab when the window comes.

| Path | What |
|---|---|
| `plugin.toml` | identity, build command and output, provides / publishes / uses, the UI package, `data/` |
| `backend/` | Cargo workspace (depends on `cc-protocol`, `cc-lang-kit` and `cortex-stats-kit` by path), binary `cc-preview`: category `preview`, contract `preview@1` |
| `ui/card/` | `card.preview@1`: the project's services in the card, Run the app, Show, Restart, Stop, the failure card with Fix this |
| `data/skills/` | `preview-run`: how the model sees the running app, reads its errors, restarts it, and asks once how it runs |
| `data/stamp/vite-stamp.mjs` | the dependency-free Vite plugin that stamps every intrinsic element with `data-cx-src="<path>:<line>:<col>"` in development |

## Backend modules (`backend/src/`)

| File | What |
|---|---|
| `main.rs` | hello (`provides`, `commands`, `subscribes`), the probe, activation (previews left running are watched again) |
| `service.rs` | `Core`: dispatch; the manager task that holds every live preview, its newest events and its supervisor's channel |
| `supervisor.rs` | one task per running preview: port, start, output, ready, restarts with a growing pause, the tab, the record writer |
| `sources.rs` | what to run: `.claude/launch.json`, a `Procfile`, the language plugins' `Server`, the person's command; `devcontainer.json` ports as hints |
| `command.rs` | one run's script: the port rewritten, a package script run as its command, Vite with the stamping configuration, secret lookups |
| `output.rs` | the server's output: colour codes removed, the address it prints, error blocks |
| `tab.rs` | the preview's tab: opened, brought back to its route, read for the error screen, exceptions, console errors and failed requests |
| `net.rs` | whether an address answers, free ports, which process holds a port |
| `secrets.rs` | the Keychain and the Secret Service, and the line that reads a secret when the command starts |
| `store.rs`, `graph.rs` | the records in the graph (`memory.graph.*`) and the event stream |
| `skills.rs` | `preview.skills` / `preview.skill`, and where the stamping plugin's file is |
| `remote.rs` | sharing an app with the mesh (`preview.share.*`, kept by the mesh as a share of `preview:<id>`), and the shared service `preview.remote`: a member's hand edits and saves, written here by this computer's own language plugin and tools, refused when the file changed since the pick |

## Methods

| Method | What it does |
|---|---|
| `preview.list` | `{project_id}` -> `{previews}`: the project's services in declared order (a copy of the tree's after them) |
| `preview.get` | `{preview_id}` -> `{preview}` |
| `preview.start.run` | `{project_id, name?, workspace?, wait?}` -> `{previews}`: every declared service in order, or the one named; a running one is kept. At once with `starting`, or with `wait` once each is `ready` or `failed` (at most three minutes). Nothing declared: `not_found`, whose message says to ask the person once |
| `preview.stop` | `{project_id, name?, workspace?}` -> `{}`: the job ends, the tab closes; a copy's previews are retired |
| `preview.restart.run` | `{preview_id}` -> `{preview}`: started again with the project's current command (a failed one too) |
| `preview.logs.read` | `{preview_id, after?}` -> `{lines, next}`: the current run's output after line `after`, without colour codes |
| `preview.events.read` | `{preview_id, after?}` -> `{events, next}`: what went wrong after event `after`, oldest first (the newest 500 are held; the stream keeps all) |
| `preview.command.set` | `{project_id, name, command, url?}` -> `{preview}`: what the person said once, kept as a record; that service starts again with it |
| `preview.secret.set` | `{project_id, name, value}` -> `{}`: kept in the Keychain; an empty value removes it. Takes effect at the next start |
| `preview.secret.list` | `{project_id}` -> `{names}` |
| `preview.skills`, `preview.skill` | the plugin's skills for the catalog (`skill://preview/<name>`) |
| `preview.share.set` | `{preview_id, mesh, role?}` -> `{preview_id, mesh, role?, granted_ms?}`: the person's switch "Let my mesh see this app": `mesh.share.set {scope: preview:<id>, role: edit, member: ""}` (a narrower `role` when given), or the share taken back |
| `preview.share.get` | `{preview_id}` -> as above |
| `preview.shares` | the services this plugin shares: `preview.remote` (audience `apps`) |
| `preview.remote.file.read` | `{preview_id, path}` -> `{path, content, hash}` (SHA-256 of the bytes) |
| `preview.remote.rewrite.edit` | `{preview_id, path, at?, op, tokens?, hash}` -> `{rewrite, saved?}`: a member's hand edit at a project-relative source place; `conflict` with `{path, content, hash}` in the error's data when the file changed since the pick; else this computer's `lang-*.rewrite` writes it and `tools.save` keeps it as one undoable step (`rewrite` alone when it was not written, e.g. `repeated`) |
| `preview.remote.save.edit` | `{preview_id, files: [{path, content, hash?}], author?, hash?}` -> `tools.save.many`'s answer; the same refusal per file |

A preview: `{preview_id, project_id, name, url, status: starting | ready | failed | stopped,
tab_id?, note?, source: project | lang | person, command, port?, stamped, job_id?, workspace?,
updated_ms}`. An event: `{seq, at_ms, kind: build_error | overlay | exception | console_error |
request_failed | http_error | crash | restart, text, url?, source?}`.

Event: `preview.changed` (`{project_id, preview_id, status, url?, tab_id?, note?}`), whenever a
preview's state, address, tab or note changes.

## What runs, and how

1. **What.** `.claude/launch.json` as written (`name`, `runtimeExecutable`, `runtimeArgs`, `port`,
   `cwd`, `env`, `url`, `autoPort`; comments and trailing commas allowed), else a `Procfile`'s
   `web` line, else the first language plugin `Server` that applies (`lang::servers::first`). The
   person's commands then replace a service of the same name or add one. `devcontainer.json`'s
   `forwardPorts` are the port tried first by a service without one.
   A service with an address and no command (a launch configuration with `url` and no
   `runtimeExecutable`; a person's command that is only an address) is an app the person runs:
   steps 2 to 4 do not apply, the preview waits for the address, shows it in its tab while it
   answers and says `Nothing answers at <url>` while it does not. It is never started or ended.
2. **Port.** The configured or hinted port when free, else one the system gives; passed as `PORT`
   and in the command (`--port`, `-p`, `PORT=`, `http.server`, `runserver`; `--port` added for a
   known dev server). A port held by the process this preview recorded is freed; another program's
   is never touched. `autoPort: false` keeps the port and the words.
3. **Run.** `tools.run {workspace: <root>, command, background: true, env}` without a session, so
   the job outlives every conversation. A package script that is one plain command runs as that
   command with `node_modules/.bin` on the PATH.
4. **Ready.** The local address the server prints wins; else the given port, and after 20 seconds
   the configured address. Ready once any HTTP answer comes back.
5. **Kept alive.** A crash is an event with the last 40 lines and a restart after 1, 2, 4, 8, then
   30 seconds; five quick crashes in a row (within 30 seconds of the start, or before it was ever
   ready) make it `failed` with a note. A program that is not installed (exit 127) fails at once.
6. **Tab.** Once ready, `browser.open {url, background: true, owner: "preview:<id>"}`; after a
   restart the same tab goes back to its last route. While ready the tab is read every two seconds
   (`browser.console`, `browser.network`, the error overlays through `browser.eval`) and only new
   entries become events.
7. **Source places (tier A).** A command that runs Vite's dev server gets `--config` naming a
   wrapper written to `node_modules/.cortex-preview/` (inside the project's ignored dependencies,
   where the write sandbox lets Vite write its temporary files and `vite` resolves): it loads the
   project's own configuration with `loadConfigFromFile` and appends `data/stamp/vite-stamp.mjs`.
   A server that ends before it is ready with the wrapper starts again without it, noted "Exact
   source places are off for this project". Next.js runs as it is.

## Shared with the mesh

One switch on the card, "Let my mesh see this app", is `preview.share.set {mesh: true}`. A dev
server runs code for whoever reaches it, so seeing it is the same trust as changing it: the switch
grants `edit` (the person's consent is recorded on the share), and members then open the app
through the mesh (`mesh.preview.open`, `cortex/preview/1`; the mesh dials only this preview's own
port on `127.0.0.1`) and send hand edits back (`preview.remote.*`). A call of `preview.remote.*` from
another computer is taken only for a shared app (the mesh has checked the caller's role); from this
machine, for any. Guests never reach a dev server.

## Build

```sh
cd backend && cargo build --release
cortex-pack build plugins/preview --install
```

The probe checks that the stamping plugin is in the data folder, that the secrets store answers,
and that the skills are listed.

## Wiring outside this folder

The plugin relies on these in files it does not own:

1. `protocol/src/contracts/mod.rs`, `CATEGORIES`: `("preview", "preview@1")` and the Cargo feature
   `preview` (in place). This is a frame-interface change: it takes a new frame.
2. `protocol/src/contracts/skills.rs`, `CARRIERS`: `("preview@1", "skills")`, so the catalog lists
   `preview.skills` and reads `skill://preview/<name>` with `preview.skill` (to add).
3. `plugins/tools/backend/cx/src/registry.rs`: the `cx preview …` commands the skill names (to add):

   | Command | Method | Arguments | Prints |
   |---|---|---|---|
   | `preview list` | `preview.list` | project from the context | `id  [status]  url  name  tab:<tab_id>` per preview, its note indented under it |
   | `preview start [name] [--wait]` | `preview.start.run` | project from the context | as `preview list` |
   | `preview restart <id>` | `preview.restart.run` | | as one line of `preview list` |
   | `preview logs <id> [--after n]` | `preview.logs.read` | | the lines, then `next <n>` |
   | `preview events <id> [--after n]` | `preview.events.read` | | `<seq>. [kind] text` per event (text whole, `at <source>` and the url after it), or `no problems` |
   | `preview command <name> -- <command…>` | `preview.command.set` | project from the context; the words after `--` joined into `command` | as one line of `preview list` |

4. `plugins/browser` (`browser.open`): the `owner` field (`preview:<preview_id>`), added in
   parallel; a background tab with an owner is the one the Design view's Live shows.
5. `plugins/tools` (`tools.run`): a job started without a session is owned by none and outlives
   every conversation (in place). `RunParams` has no `project_id`, so a preview's job lists under
   no project in the Jobs card.
6. `plugins/chatflow` and `plugins/agents`, `screencheck.rs`: a screen check asks
   `preview.start.run {project_id, workspace, wait: true}` for the built page's address and stops
   a copy's preview after (in place).
