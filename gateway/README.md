# The share gateway (`cortex-gateway`)

One binary that gives a person's work an address with nothing to sign up for
(`docs/BUILDER-PLAN.md` 8.5 and 10.3): `https://<site>.<domain>` for a published site and
`https://g-<token>.<domain>` for a guest link to a board. It holds one wildcard certificate, keeps
static sites (so they stay up while the laptop sleeps), and reaches people's computers over the
mesh for everything else. The project runs one (D8.1); anyone who wants no dependence on it runs
the same binary on their own server.

It is a server program, not a plugin: its own Cargo workspace at the repository root, depending
only on `cc-protocol` (for the wire and the shared shapes, `contracts::mesh` and
`contracts::service`).

## What it does

| Address | What answers |
|---|---|
| `https://<site>.<domain>/…` | the site's gate first (anyone, password, invited, mesh: the publish gate's rules and formats, `src/access.rs`); a `static` site's files from the store, by content (`ETag` the file's hash; a path with no file falls back to its `index.html`, then the site's `index.html` for single-page apps, else `404.html`); a `forward` site's request carried to its computer over the mesh (`site.forward`, then the bytes, WebSockets included) |
| `https://g-<token>.<domain>/…` | a guest link: the page and its files from the computer that shares it (`guest.page`), `POST /__cx/call` (`{method, params}`: a comment, a read; `guest.call`), `POST /__cx/presence` (`{name, data}`: a pointer; `guest.presence`). Answers carry `Cache-Control: no-store`, `Referrer-Policy: no-referrer` (the token is in the host) and `X-Robots-Tag: noindex`. A guest never reaches a dev server |
| `http://…` | a redirect to `https://` |

A computer reaches the gateway by its key (`cortex/gateway/1`, `contracts::mesh::alpns::GATEWAY`):
the mesh plugin's `[config] gateway` (and optionally `gateway_addr`, the address this program logs
at start as a ticket). Every call is that computer's, proven by its key; the gateway opens streams
back on the same connection for what only the computer can answer. It is **not a member** of
anyone's network: one gateway serves many people, and a member could borrow models and work in
projects. Calls it takes:

| Call | What |
|---|---|
| `gateway.hello {}` | `{domain, node}` |
| `gateway.site.have {hashes}` | `{missing}`: the files to send |
| `gateway.blob.put {hash, bytes}`, then the bytes | one file, checked against its SHA-256 and the computer's quota |
| `gateway.site.put {site, mode: static\|forward, files?: [{path, hash, bytes, content_type}], access}` | `{url}`; a name another computer holds, or taken down, is refused |
| `gateway.site.delete {site}` | the site goes; files no site uses are removed |
| `gateway.guest.put {key, until_ms}` | `{domain}`: a guest link's token hash, until a moment |
| `gateway.guest.delete {key}` | the link stops working here (its computer refuses it anyway) |

Streams it opens back: `guest.page {key, path}` -> `contracts::service::PageFile`; `guest.call {key,
method, params}`; `guest.presence {key, name, data}`; `site.forward {site}` then the bytes.

## Abuse on a shared domain

1. **Rate limits**: per visitor address (`ip_rate`, `ip_burst`) and per site (`site_rate`,
   `site_burst`), token buckets; past them, 429 with `Retry-After`.
2. **Quotas** per computer: `max_sites_per_node`, `max_bytes_per_node`, and
   `max_unreferenced_bytes_per_node` (files sent that no site uses yet; default 500 MB; the sweep
   removes such files after an hour).
3. **Takedowns**: `takedown_file`, one site name per line, read again when it changes; a site on it
   answers 451 with `takedown_notice` and cannot be published again. The notice names the address
   reports go to; handling them is a person's job.
4. **Cookie isolation**: every site is its own host, so one site's cookies never reach another, but
   only once browsers know that `<domain>` is a public suffix. **Before opening the gateway to the
   public, add `<domain>` to the Public Suffix List** (https://github.com/publicsuffix/list, the
   PRIVATE section; it takes weeks to land in browsers). Until then a site can set a cookie for the
   whole domain. A person's own gateway with only their own sites needs no entry.
5. `allow`: a person's own gateway lists their computers' keys; empty is a public gateway. A
   computer not listed stays connected and every call it makes is refused with the reason (its
   app shows it).
6. A password is checked (Argon2id) on a blocking thread, so logins never hold up other visitors.

## Its records (an exception to the app's rule)

The app's rule is that the graph is the only record. The gateway is a server program outside the
app with no memory plugin, so it keeps its own: a journal `<data_dir>/records.jsonl` (one change
per line: a site put or deleted, a guest link's hash put or deleted; replayed at start and written
whole again then), and the sites' files in `<data_dir>/blobs/<sha256>` (bytes, by content). Its key
is `<data_dir>/node.key` and the secret that signs password cookies `<data_dir>/secret.key` (both
0600; a server has no Keychain). **This exception is for the owner to accept or change.**

## Certificate

A wildcard certificate for `*.<domain>` and `<domain>` from Let's Encrypt over DNS-01, by `lego`
(https://go-acme.github.io/lego/, MIT; install its release binary), which supports many DNS
providers by name: `[acme] dns = "cloudflare"` first, with the provider's token in lego's own
environment variable (`CLOUDFLARE_DNS_API_TOKEN`) from the service's environment file, never in the
configuration. The first start issues it (`lego run`), every 12 hours `lego renew --days 30`, and a
renewed file is taken without a restart. `[acme] accept_tos = true` is the operator's acceptance of
the certificate authority's terms; without it nothing is issued. Or give `cert_file` and `key_file`
renewed by other means.

## Run

```sh
cd gateway && cargo build --release
sudo install -m 0755 target/release/cortex-gateway /usr/local/bin/
sudo useradd --system --home /var/lib/cortex-gateway --shell /usr/sbin/nologin cortex-gateway
sudo mkdir -p /etc/cortex-gateway /var/lib/cortex-gateway
sudo chown cortex-gateway:cortex-gateway /var/lib/cortex-gateway   # its records, files and keys
sudo chmod 0700 /var/lib/cortex-gateway
sudo cp gateway.example.toml /etc/cortex-gateway/gateway.toml   # then edit it
sudo -u cortex-gateway cortex-gateway --config /etc/cortex-gateway/gateway.toml
```

Point `*.<domain>` and `<domain>` (A/AAAA) at the server. The start logs the gateway's key and its
address: those go into the apps' mesh plugin configuration (`gateway`, `gateway_addr`). A systemd
unit like `node/cortexcode-node.service` with `ExecStart=/usr/local/bin/cortex-gateway --config
/etc/cortex-gateway/gateway.toml`, `EnvironmentFile=/etc/cortex-gateway/env` (the DNS token) and
`AmbientCapabilities=CAP_NET_BIND_SERVICE` runs it as `User=cortex-gateway` (the owner of
`/var/lib/cortex-gateway`).

## Not done

- Live board updates for guests (a guest sees the board as it was when the page loaded; members
  follow it live).
- HTTP/2, range requests, compression of static files.
- Not built or run when written.
