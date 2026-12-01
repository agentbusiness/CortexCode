# A server node (`docs/BUILDER-PLAN.md` 8.3)

CortexCode without a window on a Linux server, a member of the person's mesh like any of their
computers. Publishing is then: build the image here, send it over the mesh (only the layers the
server lacks, `mesh.image.push`), run it there behind the publish plugin's proxy. No SSH keys, no
registry, no ports opened by hand. Always on, it can also run scheduled work and serve as the
person's own relay.

**Why a folder and not a crate.** The node is the frame, unchanged, started with `--headless`
(the frame has it: no Electron shell) and a configuration that names a small plugin set. Nothing
new is built for it: the released frame and the released Linux plugins are what it runs, and the
updater keeps them current. This folder holds what differs: the configuration, the plugin set, the
systemd unit and the install script.

| File | What |
|---|---|
| `cortex.toml` | the frame's configuration: no window, the packages folder, and the mesh's node keys (`join`, `serve_members`) |
| `plugins.txt` | the plugin set: memory-irongraph (the graph: every record), source-manager (live data), stats, updater, tools (jobs, saves), container (Docker), mesh, preview, publish (the runtime parts: proxy, gate) |
| `cortexcode-node.service` | the systemd unit |
| `install.sh` | the install, readable before it runs (released as an asset beside the frame, with its checksum) |

## Install (what the app shows, one step at a time)

The Publish card's "Add a server" shows these with the invitation filled in; the person runs them
on the server. Nothing is piped into a shell.

```sh
# 1. Get the install script and check it (the checksum is in the release's SHA256SUMS).
curl -fsSLO https://github.com/agentbusiness/CortexCode/releases/download/node-v<version>/install.sh
curl -fsSLO https://github.com/agentbusiness/CortexCode/releases/download/node-v<version>/SHA256SUMS
sha256sum -c --ignore-missing SHA256SUMS
# 2. Read it, then run it with the invitation from Settings > Mesh (one hour, one computer).
less install.sh
sudo bash install.sh '<invitation>'
```

What `install.sh` does: a system user `cortexcode` (home `/var/lib/cortexcode-node`, in the `docker`
group when Docker is installed); the released frame for this machine (`linux-x64` or
`linux-arm64`) and the plugins in `plugins.txt` from the catalog, each checked against the
catalog's SHA-256; `/opt/cortexcode-node/cortex.toml` with the invitation; the systemd unit,
enabled and started. On its first start the mesh joins the network with the invitation
(`[config] join`, three tries) and shows up in Settings > Mesh on the person's computers. The four
words alone find the inviter only on the same local network; a server elsewhere needs the full
invitation (`<words>@<ticket>`), which Copy gives.

## What the node lets the person's computers do

- **Deploy**: `serve_members = ["publish.", "container."]`: a member that may work here (Settings >
  Mesh, its switch) calls the node's `publish.*` and `container.*` methods as the node's own window
  would (a standard change of 2026-11-30, `mesh` `serves_member`). Nothing else is served this way.
- **Images**: `mesh.image.push` streams `docker save` entries; layers the node holds stay home.
- **Models**: a node without a GPU loads no model (the shared standard) and borrows a member's.

## Notes for the server

- The mesh's key: a server has no Secret Service, so it is kept in `<home>/mesh/node.key`, readable
  by the node's user only (the mesh's own fallback, `identity.rs`).
- The preview plugin's secrets need the Secret Service; on a server without one, a project's
  secrets cannot be set there (its probe says so).
- Let's Encrypt issues certificates for bare IP addresses (since January 2026, to be checked on a
  real server first: `verified = ""`), so the node's proxy can serve HTTPS before any domain.

## Release lines (for `scripts/release-node.sh`, not written: the release scripts are the owner's)

```sh
# Release the node's files: install.sh and the unit, in `node-v<version>` with SHA256SUMS; the
# catalog names it as {node: {version, tag, files: {install: asset, unit: asset}}}.
version="$(choose_version "$given" "$(jq -r '.node.version // empty' "$catalog")" "0.1.0")"
cp "$repo/node/install.sh" "$repo/node/cortexcode-node.service" "$out/"
(cd "$out" && shasum -a 256 -- install.sh cortexcode-node.service > SHA256SUMS)
tag="node-v$version"
rid="$(gh_release "$tag" "CortexCode server node $version" "Install a CortexCode server node: read install.sh, then run it with an invitation." false false)"
for file in install.sh cortexcode-node.service SHA256SUMS; do gh_upload "$rid" "$out/$file"; done
jq --arg v "$version" --arg t "$tag" --argjson i "$(asset_json "$out/install.sh" "$tag")" --argjson u "$(asset_json "$out/cortexcode-node.service" "$tag")" \
  '.node = {version: $v, tag: $t, files: {install: $i, unit: $u}}' "$catalog" > "$catalog.next" && mv "$catalog.next" "$catalog"
```

`scripts/release.sh` would release the node when `node/` changed (its digest, `digest.mjs`), and
release the plugins in `plugins.txt` for `linux-x64 linux-arm64` whenever they change (they are
already released for Linux when `RELEASE_PLATFORMS` names it). The gateway is released the same
way from `gateway/` (`gateway-v<version>`: `cortex-gateway-<version>-linux-x64.tar.gz`,
`-linux-arm64`, `gateway.example.toml`, `SHA256SUMS`), built in the Linux Docker image
(`scripts/release/in-docker.sh`, a new `gateway` target: `cd gateway && cargo build --release`).

Not built or run when written.
