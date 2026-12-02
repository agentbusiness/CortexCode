# Publish (`publish`)

The project's app on a phone, on the person's own account, on a server, on a domain. One button
with one result, an address: the running preview on the local network with a QR code; a static
build uploaded to Cloudflare, GitHub Pages, Netlify or Vercel; an image run behind Caddy on the
person's own server over SSH (the Kamal way), or through Fly.io, Render, Railway, Coolify or
Dokploy; who may see it (anyone, a password, invited people) at our own gate; a check before it
goes out; earlier versions with Roll back; the person's own domain. The person never types a
number, never faces a crowd of options, and is asked only for what a place needs (a token pasted
once, a server's address, a yes). Contract: `publish@1` (`protocol/src/contracts/publish.rs`).
Design: `docs/BUILDER-PLAN.md` section 8 (8.1 to 8.7). The mesh adds three kinds of its own:
`gateway` (Share a link), `quick-link` (a Cloudflare quick tunnel, for testing) and `mesh-node`
(a server joined to the mesh; `node/`).

Rules it keeps: the graph is the only record (targets, deployments, invitations, domains are
nodes; every step of every publish goes to stream `publish.events`); tokens, a site's signing key
and its password's hash are in the Keychain (macOS) or the Secret Service (Linux), and a token
reaches a host's tool through a lookup its command makes when it runs, never through a file or a
script's text; builds kept for Roll back are bytes under `<home>/publish/builds/`. Publishing is
the person's action: the model runs the check and fixes what it finds, nothing more. The live
state (jobs, the phone proxies) is held by tasks fed by channels: no lock.

| Path | What |
|---|---|
| `plugin.toml` | identity, build command and output, provides / publishes / uses, the UI package, `data/` |
| `backend/` | Cargo workspace (depends on `cc-protocol`, `cc-lang-kit` and `cortex-stats-kit` by path), binary `cc-publish`: category `publish`, contract `publish@1` |
| `gate/` | its own Cargo workspace, binary `cx-gate`: access on a server, behind Caddy's `forward_auth` (built for Linux amd64 and arm64 by the release scripts) |
| `ui/card/` | `card.publish@1`: the row in the project card, and the Publish card over the window |
| `data/hosts/hosts.toml` | the places, as data: label, one line, what each takes and fits, what it asks, access modes, tools and pinned versions, `verified` |
| `data/gate/` | `cx-gate-linux-amd64`, `cx-gate-linux-arm64`, put there by the release script (not in the repository) |
| `data/skills/publish.md` | how the model runs the check, reads the findings and fixes them |

## Backend modules (`backend/src/`)

| File | What |
|---|---|
| `main.rs` | hello (`provides`, `commands`, `subscribes`), the probe, activation (publishes an earlier run left going are recorded as failed) |
| `service.rs` | `Core`: dispatch; the flows every target shares (the check, the static build and its kept copy, the records, the live check); the manager task (jobs, one job per target) |
| `project.rs` | what the app is: the starter's `meta.hosts` and build command (`templates.get`), else the files; the site's short name; whether the page needs a secure context |
| `targets/mod.rs` | the `Adapter` trait, the shared `Run`, HTTP and GitHub helpers |
| `targets/server.rs` | the person's own server: SSH, Docker, Caddy, the gate, health-checked switch, Roll back from the kept image |
| `targets/statics.rs` | Cloudflare (Workers static assets, direct upload), GitHub Pages (git data interface), Netlify and Vercel (their tools) |
| `targets/hosted.rs` | Fly.io, Render, Railway |
| `targets/panels.rs` | Coolify, Dokploy |
| `targets/gateway.rs` | the share gateway through the mesh (`mesh.site.publish`, `mesh.site.unpublish`) |
| `targets/quick.rs` | a Cloudflare quick tunnel to the running app, as a tools job |
| `targets/node.rs` | a server on the mesh: here the image (`mesh.image.push`) or archive (`mesh.file.send`) and `mesh.call`; there `publish.node.*`, the same Docker, Caddy and gate run locally |
| `caddy.rs` | the Caddyfile of a server, written whole from the records |
| `access.rs` | the site's key, the password's Argon2 hash, invitation tokens and links |
| `check.rs` | the check before publishing, and the live address's headers after |
| `domains.rs` | DNS over HTTPS lookups, whether a domain points here, Cloudflare "Set it up for me" |
| `phone.rs` | the local-network proxy with a secret path, its QR code |
| `jobs.rs` | a job's steps, each command a background job of the tools plugin with its last line live |
| `hosts.rs` | `data/hosts/hosts.toml` |
| `secrets.rs` | the Keychain and the Secret Service, and the line that reads a secret when a command runs |
| `store.rs`, `graph.rs` | the records in the graph (`memory.graph.*`) and the stream |
| `skills.rs` | `publish.skills` / `publish.skill`, and where the data folders are |

## Methods

| Method | What it does |
|---|---|
| `publish.targets.list` | `{project_id}` -> `{app: {kind, from, hosts, build?, output?}, targets: [{target_id?, kind, label, line, ready, needs?, note?, consent?, token_page?, token_hint?, takes, access, can_rollback, can_domain}]}`: the project's places first, then the kinds that fit |
| `publish.target.add` | `{project_id, kind, token?, host?, user?, consent?}` -> `{target}`: a token goes to the Keychain; a server is looked at over SSH (its processor, Docker); `consent: true` installs Docker |
| `publish.target.remove` | `{target_id}` -> `{}` |
| `publish.check.run` | `{project_id, target_id?, build?}` -> `{findings: [{severity: block|warn, text, path?, line?, fix?, check}], blocked, skipped}` |
| `publish.run` | `{project_id, target_id, access?: {mode, password?, invite?: {name, until_ms?}}}` -> a job: `{id, state, started, ended?, text, action, project_id, target_id, deployment_id?, steps: [{id, title, state, detail?, line?}], url?, failure?: {text, next, findings}, warnings}`; answers at once |
| `publish.job.get` | `{job_id}` -> the job as it is now |
| `publish.list` | `{project_id}` -> `{deployments: [{deployment_id, target_id, target_kind, target_label, version, url, access_mode, status, image?, made_ms, invites, domains, warnings, can_rollback}]}`, newest first |
| `publish.rollback.run` | `{deployment_id}` -> a job: that version live again |
| `publish.unpublish.run` | `{deployment_id}` -> a job: the site off line |
| `publish.access.set` | `{deployment_id, access}` -> `{access_mode, link?, invite_id?}` |
| `publish.invite.revoke` | `{invite_id}` -> `{}`: the gate's list of taken-back links is written again |
| `publish.domain.add` | `{deployment_id, domain}` -> `{domain_id, name, records: [{type, name, value}], verified, can_set_up}` |
| `publish.domain.check.run` | `{domain_id}` -> `{domain_id, verified, secure, note?}` |
| `publish.domain.setup.run` | `{domain_id, token?}` -> as the check: the records added through Cloudflare's interface |
| `publish.phone` | `{project_id}` -> `{url, qr_svg, secure_note?}`: asked again every 10 s while the panel is open; stops 30 s after the last ask |
| `publish.phone.stop` | `{project_id}` -> `{}` |
| `publish.skills`, `publish.skill` | the plugin's skills for the catalog (`skill://publish/<name>`) |
| `publish.node.list` | served on a server node: `{}` -> `{arch, ip, docker, sites: [{site, version, url, status, image?}]}` |
| `publish.node.deploy.run` | on a node: `{site, version, image_ref? \| archive?, port?, env_names, env: {NAME: value}, access: {mode, password_hash?, key?, revoked}, ip?}` -> `{url, version}`: started (or unpacked) behind Caddy, switched once it answers, the old container stopped and kept |
| `publish.node.rollback.run` | on a node: `{site, version, image_ref?, env, access, ip?}` -> `{url, version}`: an earlier version live again; also how a change of access is applied (the live version again with the new rules) |
| `publish.node.remove.run` | on a node: `{site}` -> `{}`: out of Caddy, its containers stopped |

Event: `publish.changed` (`{project_id, what: targets|job|deployments|domain|phone, job_id?, deployment_id?, state?}`).
A command in the model's shells may call `publish.targets.list`, `publish.check.run`, `publish.list`
and `publish.job.get` only.

## How a publish runs

1. **What the app is.** The starter's `meta.hosts` when the graph says the project came from one
   (`(:Project)-[:STARTED_FROM]->(:Template)`), else the files: a `Dockerfile`, a `Procfile`, a
   Node server package, a Python, Go or Rust server: a server; a static framework or a build
   script: static. The places offered are the ones whose `fits` (or `takes`) match.
2. **Build** (static): the starter's build command, else `package.json`'s `build` through the
   project's package manager. The folder it wrote (`dist`, `build`, `out`, `.output/public`,
   `_site`, `public`) is copied to `<home>/publish/builds/<site>/v<n>`; the last five are kept.
3. **Check** (`check.rs`): secrets in the source (`secaudit.py scan --json --classes
   obvious,cloud-deploy`, a job) and in the build (key-shaped strings, a Supabase service-role
   key); secret-shaped browser variables; dependencies (`secaudit.py deps --json`, a critical one
   blocks); `.env`, `.git` and source maps served; debug mode; admin pages with no sign-in check
   (a guess from names, said so); database ports open in compose files; the example's default
   passwords; data rules (Drizzle, Prisma: "could not tell" where no file that uses a table
   checks the signed-in person; Supabase migrations: a table without row level security blocks).
4. **The target's steps**, each with its remote command said in plain words.
5. **Records**: the new deployment live, the one before it `previous`.
6. **The live address** read as a browser does: HSTS, a content security policy, cookie flags,
   CORS `*` with credentials, as warnings.

## The person's own server

`targets/server.rs`, `caddy.rs`, `gate/`. On the server everything is under `/opt/cortex`; Caddy
(`caddy:2`, ports 80 and 443) and the gate (`cortex-gate`, distroless) run on Docker network
`cortex`; each version is a container `cx-<site>-v<n>` from image `cx-<site>:v<n>` with `PORT=8080`,
or a folder `/opt/cortex/sites/<site>/v<n>`. The image is built here for the server's processor
(`docker buildx build --platform linux/<arch>`, or `railpack build` with no Dockerfile) and sent
without a registry (`docker pussh` when installed, else `docker save | gzip | ssh … docker load`).
The new container must answer inside Docker's network before Caddy is switched to it; the old one
is stopped and kept; the last three versions stay for Roll back. Without a domain a site is
`https://<site>.<ip-with-dashes>.sslip.io` with an ordinary Let's Encrypt certificate; a domain
gets on-demand TLS, asked of the gate's `/_cx/ask`. SSH uses the person's own keys, never a
password; a server seen for the first time is trusted on first use.

The gate (`gate/src/main.rs`): `forward_auth` asks `/_cx/check`; a password is checked against
its Argon2 hash and answered with a signed cookie; an invitation link `/_cx/invite/<id>.<until>.<sig>`
(HMAC-SHA256 with the site's key) becomes a cookie that ends with it unless taken back; identity
headers a visitor sends are removed by Caddy first; `mesh` is a hook that refuses for now. Its
settings are files under `/opt/cortex/gate/sites/<site>/`, written over SSH, the key and the hash
piped from the Keychain.

## Sharing on the mesh

- **Share a link** (`gateway`): one click in the card. A static build goes to the share gateway
  (`mesh.site.publish {site, dir, access}`; only the files it lacks travel, and it stays up while
  this computer sleeps); a server app is reached back over the mesh on its running preview's port
  (`{site, port}`; up while this computer is on). Who may see it is checked at the gateway by the
  gate's rules: `access` carries the password's Argon2 hash (PHC form), the site's key that signs
  invitation links and the links taken back. Changing who may see it publishes again (the files the
  gateway has come back as kept). Unpublish is `mesh.site.unpublish`. Whether a gateway is set up is
  `mesh.status` `gateway`; whether it answers is asked by publishing nothing (`mesh.site.publish`
  with neither folder nor port: the gateway refuses the empty site and changes nothing).
- **A quick link** (`quick-link`), offered when no gateway is set up: `cloudflared tunnel
  --no-autoupdate --url http://127.0.0.1:<the running app's port>` as a background job of the tools
  plugin; its address is read from its output; the deployment keeps the job's id (`job_id`); the
  link lives while the job runs (`publish.list` marks one whose job ended as taken off line);
  Unpublish stops the job. The card says plainly that it is for testing (Cloudflare's terms). Anyone
  with the address sees it.
- **My own server on the mesh** (`mesh-node`): every member that is Linux with Docker and this
  plugin (`mesh.peers`) is a place, `My own server <name>`; Add a server shows `node/README.md`'s
  install steps with an invitation (`mesh.pair.start`, one hour, one computer). A server app's image
  is built here for the server's processor and sent with `mesh.image.push` (only the layers it
  lacks); a static build goes as one archive (`mesh.file.send`, into the node's mesh inbox). Then
  `mesh.call {node, method: "publish.node.deploy.run"}` (the node's `serve_members` lets members
  call `publish.`): the node's own publish plugin runs the same Docker, Caddy and gate as the SSH
  server (`server.rs`'s script bodies, the same `/opt/cortex`), with `bash` on its own machine. Its
  sites are `NodeSite` records in its own graph; its address is `https://<site>.<ip>.sslip.io` with
  the first public IPv4 of its `mesh.status` addresses.

## A server app's secrets

A server app (on the SSH server or a mesh node) gets the project's secrets as environment
variables: the names are the preview plugin's (`preview.secret.list`), the values are asked of it
when the version starts (`preview.secret.values`, a host call that is not a shell command; this
plugin never reads another plugin's Keychain items), and they are written only into the container's
environment on the server:

- **Over SSH**: the values ride in the start step's own environment (`CX_ENV_0`, …, never its
  script text); the script prints `NAME=value` lines into a pipe, and the pipe is the SSH
  session's standard input; on the server `docker run --env-file /dev/stdin` reads them. The remote
  script is passed as one `bash -c` argument so standard input stays the pipe. No file holds a value
  on either side; the job's script text holds only the names.
- **A mesh node**: this process reads the values and passes them in the `publish.node.deploy.run`
  call (the mesh is end to end encrypted); the node writes them to `docker run --env-file
  /dev/stdin` on its standard input. The node keeps nothing.

A version started again (Roll back) gets them again the same way; a container that still exists
keeps the environment it was created with.

## Build

```sh
cd backend && cargo build --release
cortex-pack build plugins/publish --install
```

The gate is built apart, for Linux, by the release scripts (see "Wiring outside this folder").
The probe checks the hosts' data, the secrets store, the skills, a QR code, and says whether the
gate's binaries are in the data folder.

## To check first (not confirmed; nothing here was run)

- Cloudflare's direct upload of Workers static assets: the manifest's `hash` (here the first 32
  hex digits of the file's SHA-256), `base64=true` parts named by hash, an assets-only Worker
  written with `metadata.assets.jwt` and no module, `not_found_handling`, the `workers.dev`
  subdomain call.
- Let's Encrypt IP certificates through Caddy (`tls { issuer acme { profile shortlived } }`): not
  used; sslip.io names are. sslip.io answering `<site>.<ip-with-dashes>.sslip.io`.
- The image tags `caddy:2` and `gcr.io/distroless/static-debian12`; busybox `wget` inside the
  Caddy image for the health check; `docker pussh <image> user@host`; `railpack build --platform`.
- Every host tool's flags (`netlify deploy --json --site`, `vercel link --project`, `vercel deploy
  --prebuilt`, `fly launch --no-deploy --copy-config`, `fly deploy --remote-only`, `railway up
  --ci`, `railway domain`; the Vercel tool reading `VERCEL_TOKEN` from its environment, since no
  token is put on a command line), Render's service fields and `/rollback`, Coolify's and Dokploy's paths
  and fields (`data/hosts/hosts.toml` pins no version yet: `version = ""` runs the newest).
- The apex addresses a host publishes (GitHub Pages `185.199.108.153`, `185.199.109.153`; Netlify
  `75.2.60.5`; Vercel `76.76.21.21`).
- The terms of each free plan named in `hosts.toml`.
- cloudflared's quick tunnel output (the `https://*.trycloudflare.com` line) and a flag that lets
  only invited people through (the research named `--allowed-mail`; not found confirmed, so
  `invite_flag` is empty and quick links are for anyone).
- `docker run --env-file /dev/stdin` reading the SSH session's standard input; `mesh.call` holding
  a deploy that takes minutes (a first Caddy image pull).
- A mesh node's public address from `mesh.status`'s `addrs` (their text is the transport's debug
  form; the first public IPv4 in it is taken).

## What is not done

- Secrets for the hosted kinds (Fly.io, Render, Railway, the panels): the person sets them on the
  host.
- On a mesh node: the person's own domain, and `mesh` access. The node's `/opt/cortex` must be
  writable by the node's user (`node/install.sh` should make it, owned by `cortexcode`).
- "Add a server" names the node release from `hosts.toml` (`mesh-node`'s `version`), which the
  release script should keep current.
- The gateway's own domain for a site, and Roll back of a server app through the gateway (it is
  the running app as it is now).
- The gate as the reverse proxy itself when Caddy is not used; rate limits on password tries
  (Argon2's cost is the only brake); `mesh` access (8.3/8.5).
- Domain Connect (needs a template registered with each DNS provider); domains on Render,
  Railway and the panels (their dashboards add them).
- Roll back on Vercel, Fly.io, Railway and the panels (each host keeps its own versions; the card
  hides the button and the failure names the host's own way).

## Wiring outside this folder

The plugin relies on these in files it does not own:

1. `protocol/src/contracts/mod.rs`, `CATEGORIES`: `("publish", "publish@1")` and the Cargo feature
   `publish` (in place). A frame-interface change: it takes a new frame.
2. `protocol/src/contracts/skills.rs`, `CARRIERS`: `("publish@1", "skills")`, so the catalog lists
   `publish.skills` and reads `skill://publish/<name>` with `publish.skill` (to add).
3. `plugins/tools/backend/cx/src/registry.rs`: `cx publish check [--build]` (`publish.check.run`,
   project from the context; prints `[block]`/`[warn]` text, `path:line`, then `fix: …` per
   finding, the skipped checks last, or `nothing to fix`), `cx publish list` (`publish.list`;
   `v<n>  [status]  url  access  target_label` per deployment) (to add).
4. `plugins/design/ui/pane/src/index.tsx`: a Publish button in the toolbar (`room`) that sets
   `setShared('publish.open', { project_id: projectId })` (to add).
5. `scripts/release*`: build `plugins/publish/gate` for `x86_64-unknown-linux-musl` and
   `aarch64-unknown-linux-musl` (Docker on the owner's Mac) and put the binaries in
   `plugins/publish/data/gate/cx-gate-linux-amd64` and `cx-gate-linux-arm64` before the plugin is
   packed; `.gitignore`: `plugins/publish/data/gate/cx-gate-*` (to add).
