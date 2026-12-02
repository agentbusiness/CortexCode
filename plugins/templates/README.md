# Templates (`templates`)

The library a first draft and a new project start from: palettes, type pairs, scales, page
sections, pages, project starters, backends and hosts, in one format. The model never invents a style or
a stack: the host narrows by structural facts and a search by meaning, the model picks names from a
short list, and the host assembles. Contract: `templates@1` (`protocol/src/contracts/templates.rs`).
Design: `docs/BUILDER-PLAN.md` sections 1, 2 and 7.

Rules it keeps: the graph is the only record (packs and items are `TemplatePack` and `Template`
nodes, a project's style origin is `(:StyleSet)-[:FROM]->(:Template)`, a project's starter is
`(:Project)-[:STARTED_FROM]->(:Template)` (the starter and its backend), where it runs
`(:Project)-[:HOSTED_ON]->(:Template)`, job lines go to stream `templates.jobs`); item bytes are
files (the core pack in the plugin's data, fetched packs under `<home>/templates/<pack>/<version>/`);
search by meaning is the memory plugin's catalog (`memory.catalog.*`, the model IronGraph already
uses), never a second index. The library is one value a reload replaces whole: no lock.

| Path | What |
|---|---|
| `plugin.toml` | identity, build, provides / publishes / uses, `data/` |
| `backend/` | Cargo workspace (depends on `cc-protocol`, `cc-lang-kit`, `cortex-stats-kit` by path; `reqwest` and `sha2` for the full pack), binary `cc-templates`: category `templates`, contract `templates@1` |
| `data/schema/item.schema.json` | the item format, a superset of the shadcn registry item |
| `data/packs/core/` | the core pack: `registry.json` and `items/<kind>/<name>/` (24 palettes, 16 type pairs, 6 scales, 40 sections, 10 pages, 21 starters, 5 backends, 24 hosts) |
| `data/skills/` | `templates-pick` |
| `packer/` | the full pack builder (Node; run by the owner, not packaged) |
| `NOTICE` | Material Color Utilities (Apache-2.0), fonts, creators |

## The format

`item.json`: `name, type, title, description (≤100 characters), files[{path, type, target?, role?}],
cssVars{theme, light, dark}, font{heading, body, mono: {family, fallback, weights, licence}},
dependencies, devDependencies, registryDependencies, categories, variables[{name, type:
text|choice|toggle, label, default, choices}], steps[{run, cwd?, when?, title?, optional?, with_secrets?}],
secrets[{name, generate: random-32|random-64|password, note}], meta{kind, tags, keywords, mood,
licence, source, attribution, preview, requires, conflicts, hosts, verified, neighbours, framework,
pins, commands, role, backend, frameworks, dir, takes, free, cli, config_file, avoid}`. Kinds:
`palette`, `type-pair`, `scale`, `section`, `page`, `starter`, `backend`, `host`.
Composition is `registryDependencies` (a page names its sections in order). `verified` is a date a
person built and ran the item, empty until then.

Tokens (custom properties) every section uses, and nothing else: colours `--background --surface
--surface-2 --text --muted --border --accent --accent-text --accent-soft --success --warning
--danger --shadow-color` (a palette); type `--font-heading --font-body --font-mono --weight-heading
--weight-body --leading-tight --leading-body --tracking-heading --text-xs … --text-4xl` (a type
pair); scale `--space-1 … --space-8 --radius-sm --radius-md --radius-lg --radius-full --shadow-sm
--shadow-md --shadow-lg --ease --duration --container`. A section marks the elements whose words
the model writes with `data-fill`.

The core pack's type pairs name OFL fonts from Google Fonts with system fallbacks; it carries no
font files, and a mockup loads nothing from the network, so the board draws the fallback until a
full pack with the font files is installed.

## Backend modules (`backend/src/`)

| File | What |
|---|---|
| `main.rs` | hello (`provides`, `commands`), the probe, activation (index the packs) |
| `service.rs` | `Core`: dispatch; list, get, search, apply_style, packs, first-use fetch |
| `library.rs` | reading the packs from disk; an item's summary, search text and facets |
| `mix.rs` | the host's variation by seed within neighbours; tokens of an item |
| `hct.rs` | HCT (CAM16 + L*), the solver, tonal palettes, a palette from one colour |
| `project.rs` | `templates.project.create.run` and `templates.job.get` |
| `fetch.rs` | the full pack: release catalog, download, SHA-256, unpack |
| `store.rs` | the records in the graph and the catalog put |
| `graph.rs`, `frame.rs`, `skills.rs` | memory calls, frame calls, `templates.skills` / `templates.skill` |

## Methods

| Method | What it does |
|---|---|
| `templates.list` | `{kind?, tags?}` -> `{items: [{name, kind, title, summary, tags, preview, licence, pack, swatch}]}` |
| `templates.get` | `{name}` -> the item, its text files' `content` filled |
| `templates.search` | `{kind, query, facts?: {dark?, framework?, hosts?}, limit}` -> `{hits: [summary + score]}`: facts filter (for backends `framework` matches `meta.frameworks` and `hosts` host ids), `memory.catalog.search` ranks (30), the request's words rank what is not embedded yet, then the rest by name; 8 by default |
| `templates.mix` | `{palette, type_pair, scale, seed, dark?}` -> `{palette, type_pair, scale, tokens: [{name, value, kind}]}`; seed 0 keeps the picks, 1 moves the palette to its first neighbour |
| `templates.palette.from_color` | `{color: "#rrggbb"}` -> `{light, dark}` token lists |
| `templates.apply_style` | `{mockup_id, palette?, type_pair?, scale?, seed?, dark?}` -> `{screens, version, tokens}`: `set_var` on every screen in one version (`design.screens.edit`); an empty part stays; `palette` may be `#rrggbb` |
| `templates.project.create.run` | `{starter, parent_dir?, name?, variables, job_id?, preview?, backend?, host?, own_setup?}` -> `{project_id, root, job, preview, backend?, secrets?}` (secret names only) |
| `templates.job.get` | `{job_id}` -> `{id, state, started, ended, lines, project_id}` |
| `templates.preview.get` | `{name}` -> `{data_url}` |
| `templates.packs.list` / `templates.pack.fetch.run` | the installed packs (and the full pack's version the catalog offers); fetch it now |
| `templates.skills` / `templates.skill` | the plugin's skills |

Events: `templates.progress {job_id, line, state, project_id?}` (each line of a project creation
or of the full pack's download, `job_id` `pack-full`), `templates.changed {packs}`.

Commands (`cx`): `templates.list`, `templates.get`, `templates.search`, `templates.mix`,
`templates.palette.from_color`.

## Packs

- **Core**: shipped in `data/packs/core`, read from the live folder's copy first. Works offline.
- **Full**: built by `packer/` from the sources in `packer/sources.toml`, released as
  `templates-full-<version>.tar.gz` and named in the release catalog under `templates-full`. The
  first list or search of a process reads the catalog; a version not installed is downloaded in the
  background, checked against its size and SHA-256 (`.part`, then renamed), unpacked into
  `<home>/templates/full/<version>/`, read, recorded and indexed. Offline, nothing happens.
- On start every installed pack is recorded and indexed (`memory.catalog.put {catalog:
  "templates"}`: the item's title, summary, keywords, mood and tags; facets: the kind, the tags,
  `host:<h>`, `framework:<f>`).

## Backends and hosts

A starter names its backend slot (`meta.backend`: `optional`, `required`, or `none`, the default).
A backend item is merged into the starter's project when it is made; a host item says what a place
to run takes. Every version they pin is unverified (`verified: ""`) until a person built and ran it.

| Backend | Stack | Fits starters (`meta.frameworks`) | Hosts (`meta.hosts`) |
|---|---|---|---|
| `backend-none` | data as JSON files in the repository (an `AGENTS.md` section only) | any | static hosts |
| `backend-one-container` (the default, tag `default`) | `server/`: Hono on Node, Drizzle 0.44 (the 0.x line) with SQLite on a volume, Better Auth 1.3, uploads on disk | vite-react, astro, sveltekit, nuxt, hono, vite | local, own-server, fly, render, railway, northflank, koyeb, digitalocean, coolify, dokploy |
| `backend-postgres-set` | `server/` as above with Postgres 17; Compose: app, Postgres, RustFS as S3, Mailpit (dev profile) | as above | local, own-server, render, railway, northflank, digitalocean, coolify, dokploy |
| `backend-next-fullstack` | in Next's own `src/`: Postgres, Drizzle 0.44, Better Auth 1.3, route handlers | next | local, own-server, vercel, netlify, render, railway, northflank, digitalocean, coolify, dokploy |
| `backend-python` | in the FastAPI app: SQLModel, Alembic, session sign-in (email and password, sign-in link; no passkeys) | fastapi | local, own-server, fly, render, railway, northflank, koyeb, digitalocean, coolify, dokploy |

Each backend carries its schema file, sign-in (email and password and a sign-in link from the first
run, passkeys on, Google and GitHub present but off until their keys are set; the Python one: email
and password and a sign-in link), a storage interface with a disk and an S3 adapter and signed
addresses, a `seed` that can run twice, `backup` and `restore`, a `Dockerfile` and `compose.yaml`,
`.env.example` with names only, `.gitignore` lines, the config file of each host it lists, and an
`AGENTS.md` section: where the schema is, how to add a table with its access rule, the commands, and
"the agent works only on development data; live data changes only through migrations applied at
publish". The example table (`note`) and the uploads table check the owner in every query, next to
their routes.

File roles when a project is made: `append` adds the file's text to the end of its target once
(`AGENTS.md`, `.gitignore`, `.env.example`, `.dockerignore`, `requirements.txt`); `launch` adds its
`configurations` to `.claude/launch.json` by name (the `server/` backends add an `api` service the
preview runs); every other role writes the file in place, after the starter's own.

Secrets: a backend's `secrets` are generated by the host when the project is made (letters and
digits from the operating system's randomness), given in their environment only to the backend's
steps that say `with_secrets` (the database it starts, a migration, the development data; never a
package install, whose scripts are code nobody here wrote), never on a command line or in a job
line, and kept with `preview.secret.set`, from where the
preview's processes read them at start. Nothing real is written to disk.

Hosts (`items/host/host-<id>`): `meta.takes` (static, functions, containers, workers), `meta.free`
(one plain line), `meta.cli`, `meta.config_file`, and `meta.avoid` with the reason for those not
offered (Heroku, AWS App Runner, Deno Deploy). A backend's `meta.hosts` names host ids.

## New projects

`templates.project.create.run` makes `<parent>/<name>` (`~/Projects` by default), runs the
starter's steps through `tools.run` with `{{variable}}` filled (a creator such as `npm create
astro@<version>` writes into the empty folder), writes the overlay files (`AGENTS.md`,
`.claude/launch.json`, `.cortexcode/first-plan.md`, source files), then the backend's when one is
named (`backend`), or a section with the person's own setup in `AGENTS.md` (`own_setup`); installs
the starter's and the backend's `dependencies` exactly, one list per folder (the backend's
`meta.dir`); runs the backend's steps (first migration, development data; an `optional` step that
fails, such as one that needs Docker running, is a line and the creation goes on); starts git (a
first commit when git has an identity), opens the project (`frame.project.open`), records
`STARTED_FROM` (starter and backend) and `HOSTED_ON` (`host`), keeps the secrets in the Keychain and
starts its preview (`preview.start.run`, when a preview plugin serves it).

The chat flow's route NEW asks "Where should this run?" in the starter's form when the starter
takes a backend and the request keeps records or has accounts, and picks the backend by the answer
(`src/newproject.rs`). A step needs the network once (packages):
offline, the failing step says so. The starters' pinned versions are unverified (`verified: ""`).

## Build

`cortex-pack build plugins/templates --install` (only when the owner asks). The Rust toolchain is
the repository's pin (`rust-toolchain.toml`).

## Wiring outside this folder

- `protocol/src/contracts/templates.rs` (the contract), `memory.catalog.*` in
  `protocol/src/contracts/memory.rs` and `plugins/memory-irongraph/backend/src/catalog.rs` (a
  standard change, also in CortexTerm).
- The chat flow: stages `STYLE`, `SECTION`, `NEW` and `NEW_BACKEND` (`src/style.rs`, `src/newproject.rs`).
- The sidebar's New project (`plugins/sidebar/ui/open-project/src/NewProject.tsx`) and the design
  pane's Style strip (`plugins/design/ui/pane/src/StyleStrip.tsx`).
- The tools plugin's `cx templates …` commands.
