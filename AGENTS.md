# CortexCode: notes for anyone working on this repository

CortexCode is a local coding agent: a Rust frame that runs everything as plugins (chat flow, model,
memory and code graph, tools, language plugins, skills, agents) and an Electron UI. Its model is a
small local one (Qwen3.8-27B, 4-bit, on uzu), offline. Design notes: `docs/BRAINSTORM.md`.
Optionally, agent work goes to a frontier CLI found on the computer or lent by a member of the
mesh (Claude Code or Codex, headless, through CortexCode's tools over MCP) while the local model
leads; that needs the network (`docs/FRONTIER-AGENTS.md`).

## The lens: design for the small model

**A small model doesn't follow rules; it follows the nearest strong cue at the moment it decodes.**

Every prompt, stage message, tool result, skill and flow decision is written with this in mind.

- **When the model does the wrong thing, find the cue it saw last** before that decision, and fix the
  cue: put the right one next to the decision, or take the wrong one out of its prompt. Do not answer
  with one more rule. Cues that misled it in real runs:
  - a stub's function name beat the task statement (it returned a bool for "compute an ordering");
  - a restated brief or work line placed just before the work beat the statement it summarised;
  - tool definitions in a prompt that could not run tools: it wrote tool calls as plain text;
  - a test log shown only head and tail: it stopped to ask for the rest instead of fixing;
  - a passing check script in view: it kept re-running it.
- **The text right before a decision wins.** Put the task's own statement, the files it touches and the
  whole evidence (test output) there; keep restatements of them out.
- **A message's last sentence is the step to take next.** Never end with "stop" or "reply" unless that
  is the step. A prompt that cannot use tools carries none.
- **Never hand the model all the data.** The prompt carries meaning, not code: the project's
  description (what the software is, written once from its documents), the project's own contract
  (its `AGENTS.md`) and what the project knows. No repository map and no generic reads. Code reaches
  the model only by targeted discovery inside a task: a semantic search for the task's topic, the
  files the task names, and the searches and reads the model asks for itself.
- **Plan first, then discover.** A change is planned from the request and the project description;
  each task then finds its own code.
- **Prompts are short numbered steps**, one reason per choice, with an example. No stacked clauses.
- **The host decides what it can decide from structural facts** (code side over model side); the
  model's steps stay small. Gates should let the model flow: prefer a call that runs with a note over
  a refusal that costs it a step; keep only refusals that protect work or safety.
- **What the host can repair, it repairs.** A call whose meaning is clear from its shape (a read of
  `run:<command>`, a duplicated line named by its shown anchor) is carried out, with a note, instead
  of failing and costing a step. A failure stays only where the model has to decide something.
- **The user's Git request is permission.** When asked to commit or push, carry out the normal
  required steps, including staging, without asking again. Do not commit or push on your own.
  Destructive actions (discarding edits, deleting refs, rewriting history or force pushing) still
  require separate confirmation in every mode; reading history runs at once.

## Rules for the model-facing text

- Never task- or domain-specific content: no benchmark exercise names, no solution hints. Examples are
  neutral (a CSV export, a cache).
- Tools: each description says what the tool is for and what to use instead (at most 100
  characters); the tools guide (`plugins/tools/backend/src/schemas.rs`) has the numbered "which tool"
  list and says how every result reads.
- Tool results carry only the answer: no headers that repeat the request, no counts, ids, sizes or
  timings nobody acts on, no internal jargon. A failure ends with its next step.
- Plans: planning is the session's, the work is agents'. A change is planned in the model's own
  words first (PLAN_NOTES: what was asked, what is known and what is only guessed, numbered
  steps), then as tasks; every task goes to an agent, a frontier CLI's (Claude Code, Codex) when
  one is chosen, else the local model's. The session never carries a plan out itself, also not a
  one-task plan; a runner job's tasks run one after the other. No review between tasks.
- Honesty is the law in every work prompt: fix the cause, never hide an issue (silencing,
  filtering, special-casing an error); no stubs, fallbacks or no-op branches in place of the real
  part; a guess is not a fact; a probe of the model's own is never proof; the report says what is
  fixed, what is not and what was guessed. Changing nothing is a valid result: no host text pushes
  the model to edit.
- Skills: line 1 is the catalog summary (when the skill helps, at most 100 characters), then a blank
  line, then concrete steps and commands; no worked scenario examples in procedural skills (the
  model copies their shape). See `docs/SKILLS-BRIEF.md`.
- Where things live: chat flow prompts `plugins/chatflow/backend/data/prompts/*.md`, short texts
  `plugins/chatflow/backend/data/texts.toml`, stage settings `plugins/chatflow/backend/data/stages.toml`,
  decision schemas `plugins/chatflow/backend/data/schemas/`, language guides
  `plugins/lang-*/data/skills/`, general skills `plugins/skills-*/data/skills/`, the memory
  plugin's own skills `plugins/memory-irongraph/data/skills/`.

## Where data lives

**The graph is the only record.** Breaking this is a serious defect, not a style choice.

- Everything the app keeps (projects, sessions, settings, tasks, runs, jobs, steps, checkpoints,
  installs, updates, notifications, mesh members, research, reports) lives in IronGraph, owned by
  the memory plugin and reached only through its contract methods (`memory.*`).
- It is a planned graph: each thing is a node with its properties, linked to what it belongs to
  and what it touches by named edges; nothing is stored unconnected (`Machine` is the root).
  Every node and edge keeps `first_ms` and `last_ms`; a thing that is gone is retired
  (`ended_ms`), not deleted; a value whose history matters is a temporal property. The model is
  `docs/GRAPH-MODEL.md`: a new kind of record is added there first.
- Plugins write with `memory.graph.put` (nodes and edges in one batch) and `memory.graph.retire`;
  history and anything time-ordered (changes, events, served calls, update rounds) goes to a stream
  (`memory.stream.*`), and work handed between plugins to a queue (`memory.queue.*`).
- A property is a scalar or a list of scalars. No property holds JSON text or a map standing in
  for nodes and edges.
- No JSON, JSONL, TOML, SQLite or other data files and no marker files hold records, not even as a
  copy or a cache.
- The one exception is the chat flow history: session journals (`<home>/journal/<id>.jsonl`).
- Bytes are not records and never go into the graph: model weights, packages and their install
  folders, content blobs, artifacts, mockup screens (`<home>/designs/`), attachments, git objects, workspace clones, logs (prompt
  dumps under `CORTEX_DUMP_PROMPTS` included), a shell's sourced state (`cwd`, `env`, functions,
  aliases: script text, and `env` may hold secrets), the agent browser's Chromium profile. They
  stay files; the graph holds their metadata and links (an `Artifact` node names its file).
- Runtime files are not records either: the home lock, `run/` (pid, socket, children of a dead
  frame), OS file locks, the cortex-network's running apps (`~/.cortex-network/apps/`, removed on
  exit), the notification helper's click spool (drained into queue `notify.activations`), and the
  frame's boot pointers (which installed version of each plugin and of the frame runs and which
  serves a category, `<home>/plugins/<id>/.current` and its siblings `.previous`, `.known_good`,
  `.disabled`, `.chosen`, `.bundled`, `frame/handover.json`, the journal's `.streams-migrated`,
  an install batch's baseline until its result is in stream `updates`): the frame reads them
  before it can start the memory plugin, so they are part of the installation.
- Deleting a project is the one removal: its `Project` node is retired, and the repository's own
  IronGraph project (code graph, tasks, knowledge, notes, routines, findings) is dropped.
- Secrets live in the macOS Keychain (on Linux, the Secret Service), never in a file or the graph.
- Shipped data (prompts, texts, stages, schemas, skills in the live folder) is the app's source,
  not records.

## Plugin boundaries

- Plugins talk only through the contract methods in `protocol/src/contracts/`: a named question with
  typed parameters and a typed answer (`memory.callers {sid}`, `memory.files`). The frame routes a
  call by its method's prefix to the active plugin of that category.
- No direct queries across plugins: no Cypher, SQL or other query text in a call, with one
  exception: `memory.graph.query`, one read-only statement over the app's graph, refused by the
  memory plugin when it could write. The store, its query language and its schema belong to the
  plugin that owns them (IronGraph stays inside
  `plugins/memory-irongraph`), so a plugin can be replaced by another that implements the same
  contract.
- A caller that needs something the contract lacks gets a new named method in the contract and in
  the owning plugin.
- Each plugin contract is a feature of `cc-protocol`: a crate names the contracts it uses in its
  `Cargo.toml` (`features = ["vcs"]`), so a contract change rebuilds and releases only those
  plugins. Only the frame's interface (`frame`, `lifecycle`, `records`) is in every build.
- A method a command in the model's shells may call (`cx`) is in its plugin's hello (`commands`);
  the frame keeps no list of plugin methods. A plugin's own inspection methods (`memory.query`) serve its own tests and
  verify scripts, never other plugins.
- Know-how about a store's query language and schema is a skill of the plugin that owns the store
  (`plugins/memory-irongraph/data/skills/irongraph-queries.md`, `skill://memory/...`), never of a
  skills plugin, so it leaves with the store.

## The shared standard (CortexCode and CortexTerm)

CortexTerm (`../CortexTerm`, an AI-native terminal) is a separate app with its own frame and plugins,
built to the same standard as CortexCode. The standard is:

- the plugin package: `plugin.toml` (`ccplugin/1`), `.ccplugin`, hello and lifecycle;
- CPP/1 and routing by method prefix;
- the wire shape of every contract both apps have (`model@1`, `mesh@1`, `notify@1`, `skills@1`,
  `terminal@1`, `chatflow@1`);
- the mesh: ALPNs, pairing, membership log, card, claims, lending, `mesh.link`, `mesh.session.start`;
- model and resource sharing: model tags (`coding`, `office`, `smalloffice` for Gemma E2B, `largeoffice` for Gemma 26B), every app keeps and lends its own
  model (no second copy of one model on a computer; another app on this computer ranks after the
  other computers), the serving order on one computer (each app says its own `sharing_priority` on its card, the highest first; no app knows another by name): an app hands a tag over to an app of a higher priority that serves the tag on the same computer, stops its own model for it, uses the other app's and does not lend it (a model an app does not run is not its to share), a model only on a GPU (Metal on macOS, CUDA or Vulkan on Linux; a machine
  without one, or a Linux CortexCode with under 16 GB of GPU memory, loads no model and uses a
  member's through the mesh), one models folder for every Cortex app (`~/.cortex-models`,
  `docs/SHARED-MODELS.md`; `shared-models/`);
- lent frontier CLIs (`protocol/src/contracts/frontier.rs`, `agents.frontier.*`): a computer with
  Claude Code or Codex signed in runs it for a member under the same switch as its model
  (`mesh.lend`); the CLI only thinks there, with no tools of its own in an empty folder, and its
  MCP messages go back to the asking computer, whose own tools do the work where the project is.
  Optional as every service: an app with no plugin serving these methods lends none;
- shared services (`protocol/src/contracts/service.rs`): the verbs and what each may do, the
  `<category>.shares` declaration, who a service is for (its `audience`: models, apps or peers),
  where a call may come from, the caller, run options, jobs and read sizes, and the
  one-tool-per-service builder. Every service is optional: an app shares what it has, a caller
  that finds no provider does without, and no app names another app's service in its code;
- where data lives (the rule above) and the graph's contract: `memory.graph.*`, `memory.stream.*`,
  `memory.queue.*`, settings and the app's records, with the memory plugin's `graphapi.rs`,
  `streams.rs`, `settings.rs` and `app.rs` the same in both repositories, byte for byte;
- the write sandbox, `sandbox-kit/`: the same code in both repositories, byte for byte.
- the caller's side of shared services and their text for a model, `service-kit/`: the same code
  in both repositories, byte for byte.
- what an app records about itself and its delivery to CortexManage, `stats-kit/` (errors and
  calls as Parquet day files, `contracts::reports`): the same code in every repository, byte for
  byte; every process calls `cortex_stats_kit::start` in place of its own log setup, and the
  `stats` plugin (`plugins/stats`, the same in every repository) alone writes and delivers.

**Any change to the plugin architecture, the mesh, or model and resource sharing is made in both
CortexCode and CortexTerm**, in the same piece of work, and listed in both repositories' docs with the
version it lands in. Any other app that carries the standard (its own copy of `cc-protocol` and of
the mesh's files) takes the same change. A change to anything outside the standard stays in its own app.

## Checking a change

- **Absolutely no building and no running until the owner asks for it specifically.** No `cargo
  build`, `cargo check`, `npm run build`, `cortex-pack`, release scripts, starting the app or a
  frame, and no background builds. Write the change and stop; build or run only when the owner's
  own message asks for it, and only what it asks for.
- No tests, test harnesses or benchmarks in this repository: no unit tests (`#[cfg(test)]`,
  `*.test.*`), no `tests/` folders, no verify or check scripts, no eval or bench folders. Check a
  change by using the real app on a real project.
- The frame runs plugins only from installed packages (`~/.cortexcode/plugins/<id>/<version>/`),
  never from a plugin folder: a cargo or npm build alone does not reach the app. Deliver a changed
  plugin with `packer/target/release/cortex-pack build plugins/<name> --install` (a dev build; the
  running app swaps to it live, backend and UI together, and the source manager merges the
  package's data folders (`[data] dirs`) into the live folder `~/.cortexcode/live/plugins/<name>/`,
  where plugins read prompts, texts, skills and scripts); `cx plugin rollback <name>` undoes the
  swap.
- The app edits only its data (the live folder: prompts, texts, stages, schemas, skills), never
  its code; packages carry no source.
- One CortexCode runs at a time: the home lock refuses a second frame, and a frame stops the
  processes a dead predecessor left (`<home>/run/children.json`) before it starts its own.
- When the model does the wrong thing, read its steps (the session's journal) before changing
  anything: the fix goes to the mechanism (stage, schema, cue), not to wording.
- No locks or quiet waits in code.

## Releases

- Everything is built on the owner's Mac (Linux in Docker on it), never on GitHub; files go to the
  repository's GitHub releases and the catalog (release `catalog`) names what is current.
- The frame is a small core: the frame binary, its Electron shell (`ui/shell`) and the frame's
  interface in `protocol/`. New work goes into plugins (the window is the workbench plugin's, cx
  the tools plugin's); a frame change is the exception. `scripts/release/digest.mjs` says what each
  part is built from.
  Guide: `README.md` "Releasing"; design: `docs/RELEASES.md`.
- `scripts/release.sh` releases whatever changed since the last release (content digests against
  the catalog): the frame, each changed plugin, the app when the frame moved, the npx launcher when
  `npm/cortexcode` changed. The parts also run on their own (`scripts/release-plugin.sh <plugin>`,
  `release-frame.sh`, `release-app.sh`, `release-npm.sh`). Versions: three numbers, each 0 to 99.
- The app updates itself through `plugins/updater` (`update@1`): plugins the user did not change
  install when no run is going, changed ones ask first, a new frame waits for Restart to update
  (`frame/src/update.rs`: staged frames in `<home>/frame/<version>/`, the app's own frame is the
  safe copy).
- The release scripts change only version lines; committing them is the owner's call.
