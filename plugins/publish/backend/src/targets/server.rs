//! The person's own server over SSH, the Kamal way (`docs/BUILDER-PLAN.md` 8.4.1): the image is
//! built here and sent without a registry, run in Docker behind Caddy, switched from old to new
//! only once the new one answers, and the previous version is kept for Roll back. A static site is
//! a folder Caddy serves. Our gate (`gate/`) runs next to them for passwords and invitations.
//!
//! On the server, everything lives under `/opt/cortex`:
//!
//! ```text
//! /opt/cortex/caddy/Caddyfile          written whole from the records (caddy.rs)
//! /opt/cortex/sites/<site>/v<n>/       a static site's versions (the last three kept)
//! /opt/cortex/bin/cx-gate              the gate's binary for the server's architecture
//! /opt/cortex/gate/sites/<site>/       the gate's settings of a site: mode, password (an Argon2
//!                                      hash), key (hex), revoked (ids), domains (names); 0600
//! containers  cortex-caddy (caddy:2, ports 80 and 443), cortex-gate (the gate, distroless),
//!             cx-<site>-v<n> (one per kept version; the live one runs), on network `cortex`
//! images      cx-<site>:v<n> (the last three kept)
//! ```
//!
//! SSH is the system's `ssh` with the person's own keys and agent, never a password:
//! `BatchMode=yes`, and a server seen for the first time is trusted on first use
//! (`StrictHostKeyChecking=accept-new`). Every remote command a step runs is said in its detail in
//! plain words. Secrets (the site's key, the password's hash) go to the server through a Keychain
//! lookup piped into `ssh`, never through the job's script text.
//!
//! NOT CONFIRMED on a real server (README, "To check first"): the image tags `caddy:2` and
//! `gcr.io/distroless/static-debian12`, `docker pussh`'s arguments, Railpack's `--platform`, and
//! busybox `wget` in the Caddy image for the health check.
//!
//! The scripts' bodies (the base, the gate, a version's start, the Caddyfile's reload, pruning)
//! are shared with a server node (`node.rs`), which runs them on its own machine without SSH.
//! A server app gets the project's secrets as environment variables: their values are asked of
//! the preview plugin that keeps them (`preview.secret.values`, [`super::secret_values`]) when the
//! step starts, put in the step's own environment (never its script) and piped into the SSH
//! session, where `docker run --env-file /dev/stdin` reads them; no file holds them on either side.

use super::{Adapter, Outcome, Run, env_refs, failure, secret_values, step_failed};
use crate::caddy::{self, Site, Upstream};
use crate::jobs::{Work, run_job};
use crate::project::App;
use crate::secrets::{self, shell_word};
use crate::service::Core;
use crate::store::{DeploymentRecord, TargetRecord};
use cc_protocol::contracts::publish::{DnsRecord, Failure, TargetAddParams, access, needs};
use cc_protocol::{BoxFuture, RpcError};
use sha2::{Digest, Sha256};
use std::sync::Arc;

pub struct Server;

/// Versions kept on the server for Roll back (the live one included).
pub const KEPT: u32 = 3;
const CADDY_IMAGE: &str = "caddy:2";
const GATE_IMAGE: &str = "gcr.io/distroless/static-debian12";
const SSH_OPTIONS: &str = "-o BatchMode=yes -o ConnectTimeout=15 -o StrictHostKeyChecking=accept-new -o ServerAliveInterval=15";
/// Every remote script starts here: root, a user who owns `/opt/cortex` (a server node's), or
/// `sudo -n`; and `docker` or `sudo -n docker`.
pub(crate) const PRELUDE: &str = "set -e\nSUDO=\"\"; [ \"$(id -u)\" -eq 0 ] || [ -w /opt/cortex ] || SUDO=\"sudo -n\"\nD=docker; docker info >/dev/null 2>&1 || D=\"$SUDO docker\"\n";

/// `user@host` with its port, as the target keeps them.
struct Address {
    user: String,
    host: String,
    port: Option<u16>,
}

fn address(target: &TargetRecord) -> Address {
    let raw = target.host.clone().unwrap_or_default();
    let (host, port) = match raw.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => (host.to_owned(), port.parse().ok()),
        _ => (raw.clone(), None),
    };
    Address { user: target.user.clone().unwrap_or_else(|| "root".to_owned()), host, port }
}

/// `ssh <options> user@host` as a shell line.
fn ssh(target: &TargetRecord) -> String {
    let a = address(target);
    let port = a.port.map(|port| format!(" -p {port}")).unwrap_or_default();
    format!("ssh {SSH_OPTIONS}{port} {}", shell_word(&format!("{}@{}", a.user, a.host)))
}

/// `scp <options> <file> user@host:<path>`.
fn scp(target: &TargetRecord, file: &str, path: &str) -> String {
    let a = address(target);
    let port = a.port.map(|port| format!(" -P {port}")).unwrap_or_default();
    format!("scp {SSH_OPTIONS}{port} {} {}", shell_word(file), shell_word(&format!("{}@{}:{path}", a.user, a.host)))
}

/// A local line that runs `body` on the server (after [`PRELUDE`]).
fn remote(target: &TargetRecord, body: &str) -> String {
    format!("{} 'bash -s' <<'CX_REMOTE'\n{PRELUDE}{body}\nCX_REMOTE\n", ssh(target))
}

/// `body` run on the server with the project's secrets on its standard input, one `NAME=value`
/// line each (what `docker run --env-file /dev/stdin` reads). The values ride in the step's
/// environment (`CX_ENV_<i>`, the second part of the answer, for [`Work::sh`]); the script holds
/// the names only. Without secrets, as [`remote`].
fn remote_with_env(run: &Run, body: &str, values: &[(String, String)]) -> (String, Vec<(String, String)>) {
    if values.is_empty() {
        return (remote(&run.target, body), Vec::new());
    }
    let mut script = String::from("{ ");
    for (i, (name, _)) in values.iter().enumerate() {
        script.push_str(&format!("printf '%s=%s\\n' {name} \"$CX_ENV_{i}\"; "));
    }
    // ssh joins its words into one command line for the server's shell: one quoted word that
    // runs `bash -c` with the whole script as its argument, so standard input stays the pipe.
    let remote_script = format!("{PRELUDE}{body}");
    script.push_str(&format!("}} | {} {}\n", ssh(&run.target), shell_word(&format!("bash -c {}", shell_word(&remote_script)))));
    let env = values.iter().enumerate().map(|(i, (_, value))| (format!("CX_ENV_{i}"), value.clone())).collect();
    (script, env)
}

/// A file written on the server by a quoted here-document (its text taken as it is).
pub(crate) fn write_file(path: &str, text: &str, private: bool) -> String {
    let umask = if private { "umask 077; " } else { "" };
    format!("( {umask}cat > {path} ) <<'CX_FILE'\n{text}\nCX_FILE\n")
}

/// The server's public IP, kept as `remote_id`.
fn ip(target: &TargetRecord) -> String {
    target.remote_id.clone().unwrap_or_else(|| address(target).host)
}

/// `x86_64` -> `amd64`, `aarch64` -> `arm64`.
fn arch_of(machine: &str) -> Option<&'static str> {
    match machine.trim() {
        "x86_64" | "amd64" => Some("amd64"),
        "aarch64" | "arm64" | "armv8l" => Some("arm64"),
        _ => None,
    }
}

pub(crate) fn image(site: &str, version: u32) -> String {
    format!("cx-{site}:v{version}")
}

/// What a probe of the server found.
struct Probe {
    arch: Option<&'static str>,
    docker: bool,
}

async fn probe(core: &Core, app: &App, target: &TargetRecord) -> Result<Probe, String> {
    let script = format!("{} 'uname -m; (docker version --format \"{{{{.Server.Version}}}}\" 2>/dev/null || sudo -n docker version --format \"{{{{.Server.Version}}}}\" 2>/dev/null || echo NODOCKER)'", ssh(target));
    let output = run_job(core, &app.root, &script, &[], &mut |_: &str| {}).await.map_err(|failed| failed.tail)?;
    let mut lines = output.lines().map(str::trim).filter(|line| !line.is_empty());
    let arch = lines.next().and_then(arch_of);
    let docker = lines.next().is_some_and(|line| line != "NODOCKER");
    Ok(Probe { arch, docker })
}

/// The first IPv4 address of a name (the server's), or the name itself when it is an address.
async fn resolve(host: &str) -> Option<String> {
    if host.parse::<std::net::IpAddr>().is_ok() {
        return Some(host.to_owned());
    }
    let found = tokio::net::lookup_host((host, 22)).await.ok()?;
    let addresses: Vec<std::net::SocketAddr> = found.collect();
    addresses.iter().find(|a| a.is_ipv4()).or(addresses.first()).map(|a| a.ip().to_string())
}

/// The gate's settings of the run's site, written on the server. The key and the password's hash
/// are piped from the Keychain into `ssh`.
fn gate_files(run: &Run) -> String {
    let site = &run.target.site;
    let dir = gate_dir(site);
    let target = &run.target;
    let mut script = remote(target, &gate_settings_body(site, &run.access_mode, &run.revoked, &run.domains));
    let lookup = |account: String| secrets::export_line("CX_VALUE", &account);
    script.push_str(&format!("{}\nprintf '%s' \"$CX_VALUE\" | {} {}\nunset CX_VALUE\n", lookup(secrets::account::site_key(site)), ssh(target), shell_word(&format!("umask 077; cat > {dir}/key"))));
    if run.access_mode == access::PASSWORD {
        script.push_str(&format!(
            "{}\nprintf '%s' \"$CX_VALUE\" | {} {}\nunset CX_VALUE\n",
            lookup(secrets::account::site_password(site)),
            ssh(target),
            shell_word(&format!("umask 077; cat > {dir}/password"))
        ));
    }
    script
}

/// The folder of a site's gate settings.
pub(crate) fn gate_dir(site: &str) -> String {
    format!("/opt/cortex/gate/sites/{site}")
}

/// The gate's settings of a site that hold no secret (who may see it, the links taken back, the
/// domains); the key and the password's hash are written apart.
pub(crate) fn gate_settings_body(site: &str, mode: &str, revoked: &[String], domains: &[String]) -> String {
    let dir = gate_dir(site);
    format!(
        "mkdir -p {dir}\nchmod 700 {dir}\n{}{}{}",
        write_file(&format!("{dir}/mode"), mode, false),
        write_file(&format!("{dir}/revoked"), &revoked.join("\n"), false),
        write_file(&format!("{dir}/domains"), &domains.join("\n"), false),
    )
}

/// The Caddyfile of the run's server: every other live site as recorded, and the run's site at
/// `version` (or without it, when `serving` is None: an unpublish).
async fn caddyfile(run: &Run, serving: Option<(u32, bool)>) -> Result<String, Failure> {
    let host = run.target.host.clone().unwrap_or_default();
    let ip = ip(&run.target);
    let live = run.core.store.live_on_host(&host).await.map_err(|error| failure(format!("The server's sites could not be read: {}.", error.message), "Try again in a moment."))?;
    let mut sites = Vec::new();
    for d in live.iter().filter(|d| d.site != run.target.site) {
        let domains = run.core.store.domains(&d.target_key).await.unwrap_or_default().into_iter().map(|domain| domain.name).collect();
        let upstream = if d.image.is_some() { Upstream::Container(caddy::container(&d.site, d.version)) } else { Upstream::Folder(format!("/srv/sites/{}/v{}", d.site, d.version)) };
        sites.push(Site { site: d.site.clone(), address: caddy::site_address(&d.site, &ip), domains, access_mode: d.access_mode.clone(), upstream });
    }
    if let Some((version, container)) = serving {
        let site = &run.target.site;
        let upstream = if container { Upstream::Container(caddy::container(site, version)) } else { Upstream::Folder(format!("/srv/sites/{site}/v{version}")) };
        sites.push(Site { site: site.clone(), address: caddy::site_address(site, &ip), domains: run.domains.clone(), access_mode: run.access_mode.clone(), upstream });
    }
    sites.sort_by(|a, b| a.site.cmp(&b.site));
    Ok(caddy::caddyfile(&sites))
}

/// Write the Caddyfile, have Caddy check it, then reload it (the old one stays when the check
/// fails).
fn caddy_reload(target: &TargetRecord, text: &str) -> String {
    remote(target, &caddy_reload_body(text))
}

/// Write the Caddyfile beside the live one, have Caddy check it, then take it and reload.
pub(crate) fn caddy_reload_body(text: &str) -> String {
    format!(
        "{}$D exec cortex-caddy caddy validate --config /etc/caddy/Caddyfile.new --adapter caddyfile\nmv /opt/cortex/caddy/Caddyfile.new /opt/cortex/caddy/Caddyfile\n$D exec cortex-caddy caddy reload --config /etc/caddy/Caddyfile --adapter caddyfile",
        write_file("/opt/cortex/caddy/Caddyfile.new", text, false)
    )
}

/// The base under `/opt/cortex`: folders, Docker's network `cortex`, Caddy running.
pub(crate) fn setup_body() -> String {
    format!(
        "$SUDO mkdir -p /opt/cortex/caddy /opt/cortex/sites /opt/cortex/bin /opt/cortex/gate/sites\n$SUDO chown \"$(id -u):$(id -g)\" /opt/cortex /opt/cortex/caddy /opt/cortex/sites /opt/cortex/bin /opt/cortex/gate /opt/cortex/gate/sites\n$D network inspect cortex >/dev/null 2>&1 || $D network create cortex >/dev/null\n[ -f /opt/cortex/caddy/Caddyfile ] || printf '{{\\n}}\\n' > /opt/cortex/caddy/Caddyfile\n$D inspect cortex-caddy >/dev/null 2>&1 || $D run -d --name cortex-caddy --network cortex --restart unless-stopped -p 80:80 -p 443:443 -p 443:443/udp -v /opt/cortex/caddy:/etc/caddy:ro -v /opt/cortex/sites:/srv/sites:ro -v cortex-caddy-data:/data -v cortex-caddy-config:/config {CADDY_IMAGE} >/dev/null\n$D start cortex-caddy >/dev/null"
    )
}

/// The gate's container, started when it is not running (its binary at /opt/cortex/bin/cx-gate).
pub(crate) fn gate_run_body() -> String {
    format!("$D inspect cortex-gate >/dev/null 2>&1 || $D run -d --name cortex-gate --network cortex --restart unless-stopped -v /opt/cortex/bin/cx-gate:/cx-gate:ro -v /opt/cortex/gate:/gate:ro -e CX_GATE_DIR=/gate -e CX_GATE_LISTEN=0.0.0.0:9180 --entrypoint /cx-gate {GATE_IMAGE} >/dev/null\n$D start cortex-gate >/dev/null")
}

/// The command that builds the app's image here for `linux/<arch>`, said in plain words for its
/// step, and the script.
pub(crate) fn image_build(app: &App, arch: &str, tag: &str) -> (String, String) {
    let (shown, build) = if app.dockerfile {
        (format!("docker buildx build --platform linux/{arch} -t {tag} --load ."), format!("docker buildx build --platform linux/{arch} -t {tag} --load ."))
    } else {
        (
            format!("railpack build . --name {tag} --platform linux/{arch} (no Dockerfile: Railpack works out how to build it)"),
            format!(
                "command -v railpack >/dev/null || {{ echo 'Railpack is not installed on this computer: install it with curl -sSL https://railpack.com/install.sh | sh, or add a Dockerfile.'; exit 127; }}\nrailpack build . --name {tag} --platform linux/{arch}"
            ),
        )
    };
    (shown, format!("command -v docker >/dev/null || {{ echo 'Docker is not installed on this computer: install Docker Desktop, then publish again.'; exit 127; }}\n{build}"))
}

/// Wait until the container answers on the app's port, inside Docker's network (any HTTP answer
/// counts, a 404 too); its last lines when it does not.
pub(crate) fn health(container: &str) -> String {
    let port = caddy::APP_PORT;
    format!(
        "ok=\"\"\nfor i in $(seq 1 30); do\n  $D inspect -f '{{{{.State.Running}}}}' {container} 2>/dev/null | grep -q true || break\n  if $D exec cortex-caddy wget -q -T 3 -O /dev/null http://{container}:{port}/ 2>/tmp/cx-wget; then ok=1; break; fi\n  grep -q 'server returned error' /tmp/cx-wget && {{ ok=1; break; }}\n  sleep 2\ndone\nif [ -z \"$ok\" ]; then echo \"The new version does not answer on port {port}. Its last lines:\"; $D logs --tail 30 {container} 2>&1; exit 1; fi"
    )
}

impl Server {
    /// The server's base: folders, Docker's network, Caddy, and the gate (its binary sent when
    /// it changed).
    async fn setup(&self, run: &Run, work: &mut Work) -> Result<(), Failure> {
        let target = &run.target;
        work.start("setup", Some(format!("On {}: make /opt/cortex, the Docker network cortex, start Caddy and the gate if they are not running", address(target).host)));
        let mut script = remote(target, &setup_body());
        let arch = target.arch.clone().unwrap_or_else(|| "amd64".to_owned());
        match crate::skills::gate_binary(&run.core.env, &arch) {
            Some(binary) => {
                let hash = std::fs::read(&binary).map(|bytes| hex::encode(Sha256::digest(bytes))).unwrap_or_default();
                script.push_str(&format!(
                    "REMOTE_HASH=$({} 'sha256sum /opt/cortex/bin/cx-gate 2>/dev/null | cut -d\" \" -f1' || true)\nif [ \"$REMOTE_HASH\" != \"{hash}\" ]; then\n{}\n{}\nfi\n",
                    ssh(target),
                    scp(target, &binary.to_string_lossy(), "/opt/cortex/bin/cx-gate.new"),
                    remote(target, "chmod 755 /opt/cortex/bin/cx-gate.new\nmv /opt/cortex/bin/cx-gate.new /opt/cortex/bin/cx-gate\n$D rm -f cortex-gate >/dev/null 2>&1 || true"),
                ));
                script.push_str(&remote(target, &gate_run_body()));
            }
            None if run.access_mode != access::ANYONE || !run.domains.is_empty() => {
                let shown = "This build of CortexCode does not carry the gate for passwords, invitations and domains.";
                work.fail_step("setup", shown);
                return Err(failure(shown, "Show it to anyone for now, or update CortexCode and publish again."));
            }
            None => {}
        }
        match work.sh("setup", &run.app.root, &script, &[]).await {
            Ok(_) => {
                work.done("setup", None);
                Ok(())
            }
            Err(failed) => Err(step_failed(work, "setup", failed, "Check that this computer can sign in to the server with SSH and that Docker runs there, then publish again.")),
        }
    }

    /// Write the gate's settings and the Caddyfile, and reload Caddy.
    async fn switch(&self, run: &Run, work: &mut Work, serving: Option<(u32, bool)>, step: &str) -> Result<(), Failure> {
        let target = &run.target;
        let text = caddyfile(run, serving).await?;
        let mut script = String::new();
        if crate::skills::gate_binary(&run.core.env, target.arch.as_deref().unwrap_or("amd64")).is_some() {
            script.push_str(&gate_files(run));
        }
        script.push_str(&caddy_reload(target, &text));
        match work.sh(step, &run.app.root, &script, &[]).await {
            Ok(_) => Ok(()),
            Err(failed) => Err(step_failed(work, step, failed, "The version that was live before stays live. Read the step's lines, then publish again.")),
        }
    }

    /// Remove versions older than the kept ones (containers, images, static folders).
    fn prune(run: &Run, newest: u32) -> String {
        remote(&run.target, &prune_body(&run.target.site, newest))
    }

}

/// Remove versions older than the kept ones (containers, images, static folders).
pub(crate) fn prune_body(site: &str, newest: u32) -> String {
    let keep_from = newest.saturating_sub(KEPT - 1).max(1);
    format!(
        "for name in $($D ps -a --filter label=cortex.site={site} --format '{{{{.Names}}}}'); do v=${{name##*-v}}; [ \"$v\" -lt {keep_from} ] 2>/dev/null && $D rm -f \"$name\" >/dev/null || true; done\nfor tag in $($D images cx-{site} --format '{{{{.Tag}}}}'); do v=${{tag#v}}; [ \"$v\" -lt {keep_from} ] 2>/dev/null && $D rmi -f \"cx-{site}:$tag\" >/dev/null || true; done\nfor dir in /opt/cortex/sites/{site}/v*; do [ -d \"$dir\" ] || continue; v=${{dir##*/v}}; [ \"$v\" -lt {keep_from} ] 2>/dev/null && rm -rf \"$dir\" || true; done"
    )
}

/// Start a version's container (made from its image when it is gone) and wait until it answers;
/// `env`: its environment comes on standard input as `NAME=value` lines.
pub(crate) fn start_version(site: &str, version: u32, env: bool) -> String {
    let container = caddy::container(site, version);
    let env_file = if env { " --env-file /dev/stdin" } else { "" };
    format!(
        "if ! $D start {container} >/dev/null 2>&1; then $D rm -f {container} >/dev/null 2>&1 || true; $D run -d --name {container} --network cortex --restart unless-stopped -e PORT={port}{env_file} --label cortex.site={site} --label cortex.version={version} {image} >/dev/null; fi\n{health}",
        port = caddy::APP_PORT,
        image = image(site, version),
        health = health(&container)
    )
}

impl Adapter for Server {
    fn kind(&self) -> &'static str {
        "server"
    }

    fn prepare<'a>(&'a self, core: &'a Arc<Core>, app: &'a App, target: &'a mut TargetRecord, add: &'a TargetAddParams) -> BoxFuture<'a, Result<(), RpcError>> {
        Box::pin(async move {
            let raw = add.host.clone().or_else(|| target.host.clone()).map(|host| host.trim().trim_start_matches("ssh://").trim_end_matches('/').to_owned()).filter(|host| !host.is_empty());
            let Some(raw) = raw else {
                target.ready = false;
                target.note = Some("Type the server's address (its IP or name).".to_owned());
                return Ok(());
            };
            let (user, host) = match raw.split_once('@') {
                Some((user, host)) => (Some(user.to_owned()), host.to_owned()),
                None => (add.user.clone().filter(|user| !user.trim().is_empty()), raw.clone()),
            };
            target.host = Some(host.clone());
            target.user = Some(user.unwrap_or_else(|| target.user.clone().unwrap_or_else(|| "root".to_owned())));
            let name = address(target).host;
            target.label = format!("My server {name}");
            target.remote_id = resolve(&name).await;
            if target.remote_id.is_none() {
                target.ready = false;
                target.note = Some(format!("{name} cannot be found on the network. Check the address."));
                return Ok(());
            }
            let mut found = match probe(core, app, target).await {
                Ok(found) => found,
                Err(lines) => {
                    target.ready = false;
                    let shown = address(target);
                    let last = lines.lines().last().unwrap_or("").trim().to_owned();
                    target.note = Some(format!(
                        "This computer could not sign in to {} over SSH{}. Add your SSH key to the server (ssh-copy-id {}@{}), then try again.",
                        shown.host,
                        if last.is_empty() { String::new() } else { format!(" ({last})") },
                        shown.user,
                        shown.host
                    ));
                    return Ok(());
                }
            };
            if !found.docker && add.consent {
                let install = remote(target, "command -v curl >/dev/null || ($SUDO apt-get update -qq && $SUDO apt-get install -y -qq curl)\ncurl -fsSL https://get.docker.com | $SUDO sh");
                if let Err(failed) = run_job(core, &app.root, &install, &[], &mut |_: &str| {}).await {
                    target.ready = false;
                    target.consent = None;
                    target.note = Some(format!("Docker could not be installed: {} {}", failed.text, failed.tail.lines().last().unwrap_or("").trim()));
                    return Ok(());
                }
                found = probe(core, app, target).await.unwrap_or(found);
            }
            target.arch = found.arch.map(str::to_owned);
            if !found.docker {
                target.ready = false;
                target.consent = Some("Docker is not on this server. Install it now? It takes a few minutes.".to_owned());
                target.note = None;
                return Ok(());
            }
            if found.arch.is_none() {
                target.ready = false;
                target.note = Some("This server's processor is neither Intel/AMD nor ARM 64-bit, which CortexCode cannot build for.".to_owned());
                return Ok(());
            }
            target.ready = true;
            target.note = None;
            target.consent = None;
            Ok(())
        })
    }

    fn steps(&self, app: &App) -> Vec<(&'static str, &'static str)> {
        if app.is_static() {
            vec![("setup", "Getting the server ready"), ("upload", "Sending the site"), ("switch", "Switching to the new version")]
        } else {
            vec![
                ("setup", "Getting the server ready"),
                ("image", "Building the app's image"),
                ("send", "Sending the image to the server"),
                ("start", "Starting the new version"),
                ("switch", "Switching to the new version"),
            ]
        }
    }

    fn publish<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<Outcome, Failure>> {
        Box::pin(async move {
            self.setup(run, work).await?;
            let site = run.target.site.clone();
            let version = run.version;
            let host = address(&run.target).host;
            let url = format!("https://{}", caddy::site_address(&site, &ip(&run.target)));
            if run.app.is_static() {
                let Some(output) = run.output.clone() else { return Err(failure("There is no built site to send.", "Publish again: the build runs first.")) };
                work.start("upload", Some(format!("Copy the built site to {host}:/opt/cortex/sites/{site}/v{version}")));
                let script = format!(
                    "COPYFILE_DISABLE=1 tar -C {} -czf - . | {} {}",
                    shell_word(&output.to_string_lossy()),
                    ssh(&run.target),
                    shell_word(&format!("mkdir -p /opt/cortex/sites/{site}/v{version} && tar -xzf - -C /opt/cortex/sites/{site}/v{version}"))
                );
                work.sh("upload", &run.app.root, &script, &[]).await.map_err(|failed| step_failed(work, "upload", failed, "Check the connection to the server, then publish again."))?;
                work.done("upload", None);
                work.start("switch", Some(format!("On {host}: point Caddy at version {version} and reload it")));
                self.switch(run, work, Some((version, false)), "switch").await?;
                let _ = work.sh("switch", &run.app.root, &Self::prune(run, version), &[]).await;
                work.done("switch", None);
                return Ok(Outcome { url, image: None, job_id: None });
            }

            // A server app: an image for the server's processor.
            let arch = run.target.arch.clone().unwrap_or_else(|| "amd64".to_owned());
            let tag = image(&site, version);
            let (shown, script) = image_build(&run.app, &arch, &tag);
            work.start("image", Some(shown));
            work.sh("image", &run.app.root, &script, &[]).await.map_err(|failed| step_failed(work, "image", failed, "Press Fix this: Cortex reads the build's error and fixes it."))?;
            work.done("image", None);

            work.start("send", Some(format!("Send {tag} to {host} without a registry (docker pussh when installed, else docker save piped into docker load over SSH)")));
            let a = address(&run.target);
            let script = format!(
                "if docker pussh --help >/dev/null 2>&1; then docker pussh {tag} {}; else docker save {tag} | gzip | {} {}; fi",
                shell_word(&format!("{}@{}", a.user, a.host)),
                ssh(&run.target),
                shell_word("gunzip | { if docker info >/dev/null 2>&1; then docker load; else sudo -n docker load; fi; }")
            );
            work.sh("send", &run.app.root, &script, &[]).await.map_err(|failed| step_failed(work, "send", failed, "Check the connection to the server and its free disk space, then publish again."))?;
            work.done("send", None);

            work.start("start", Some(format!("On {host}: start {} and wait until it answers", caddy::container(&site, version))));
            let values = secret_values(run).await.map_err(|failed| {
                work.fail_step("start", &failed.text);
                failed
            })?;
            let (script, env) = remote_with_env(run, &format!("$D rm -f {} >/dev/null 2>&1 || true\n{}", caddy::container(&site, version), start_version(&site, version, !values.is_empty())), &values);
            if let Err(failed) = work.sh("start", &run.app.root, &script, &env_refs(&env)).await {
                let _ = run_job(&run.core, &run.app.root, &remote(&run.target, &format!("$D rm -f {} >/dev/null 2>&1 || true", caddy::container(&site, version))), &[], &mut |_: &str| {}).await;
                return Err(step_failed(work, "start", failed, "The version that was live stays live. Press Fix this: Cortex reads why it did not start."));
            }
            work.done("start", None);

            work.start("switch", Some(format!("On {host}: point Caddy at version {version}, reload it, stop the old version (kept for Roll back)")));
            self.switch(run, work, Some((version, true)), "switch").await?;
            if let Some(live) = run.live.as_ref().filter(|live| live.version != version) {
                let _ = work.sh("switch", &run.app.root, &remote(&run.target, &format!("$D stop {} >/dev/null 2>&1 || true", caddy::container(&site, live.version))), &[]).await;
            }
            let _ = work.sh("switch", &run.app.root, &Self::prune(run, version), &[]).await;
            work.done("switch", None);
            Ok(Outcome { url, image: Some(tag), job_id: None })
        })
    }

    fn rollback<'a>(&'a self, run: &'a mut Run, to: &'a DeploymentRecord, work: &'a mut Work) -> BoxFuture<'a, Result<Outcome, Failure>> {
        Box::pin(async move {
            let site = run.target.site.clone();
            let host = address(&run.target).host;
            let url = format!("https://{}", caddy::site_address(&site, &ip(&run.target)));
            let container = to.image.is_some();
            if container {
                work.start("start", Some(format!("On {host}: start version {} again and wait until it answers", to.version)));
                let values = secret_values(run).await.map_err(|failed| {
                    work.fail_step("start", &failed.text);
                    failed
                })?;
                let (script, env) = remote_with_env(run, &start_version(&site, to.version, !values.is_empty()), &values);
                work.sh("start", &run.app.root, &script, &env_refs(&env)).await.map_err(|failed| step_failed(work, "start", failed, "The version that is live stays live."))?;
                work.done("start", None);
            } else {
                work.skip("start", "A static site: nothing to start.");
            }
            work.start("switch", Some(format!("On {host}: point Caddy at version {} and reload it", to.version)));
            self.switch(run, work, Some((to.version, container)), "switch").await?;
            if container && let Some(live) = run.live.as_ref().filter(|live| live.version != to.version) {
                let _ = work.sh("switch", &run.app.root, &remote(&run.target, &format!("$D stop {} >/dev/null 2>&1 || true", caddy::container(&site, live.version))), &[]).await;
            }
            work.done("switch", None);
            Ok(Outcome { url, image: to.image.clone(), job_id: None })
        })
    }

    fn unpublish<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<(), Failure>> {
        Box::pin(async move {
            let site = run.target.site.clone();
            let host = address(&run.target).host;
            work.start("switch", Some(format!("On {host}: take the site out of Caddy and reload it")));
            self.switch(run, work, None, "switch").await?;
            work.done("switch", None);
            work.start("stop", Some(format!("On {host}: stop the site's containers (its versions stay until the next publish)")));
            let script = remote(&run.target, &format!("for name in $($D ps --filter label=cortex.site={site} --format '{{{{.Names}}}}'); do $D stop \"$name\" >/dev/null; done"));
            work.sh("stop", &run.app.root, &script, &[]).await.map_err(|failed| step_failed(work, "stop", failed, "The site no longer answers; stop its containers on the server by hand if they still run."))?;
            work.done("stop", None);
            Ok(())
        })
    }

    fn apply_access<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<(), Failure>> {
        Box::pin(async move {
            if run.access_mode == access::MESH {
                return Err(failure("Showing the site to your mesh comes with the mesh update.", "Choose a password or invite people for now."));
            }
            let Some(live) = run.live.clone() else { return Err(failure("The site is not live.", "Publish it first.")) };
            if crate::skills::gate_binary(&run.core.env, run.target.arch.as_deref().unwrap_or("amd64")).is_none() && run.access_mode != access::ANYONE {
                return Err(failure("This build of CortexCode does not carry the gate for passwords and invitations.", "Update CortexCode, then try again."));
            }
            work.start("access", Some(format!("On {}: write who may see the site for the gate and reload Caddy", address(&run.target).host)));
            self.switch(run, work, Some((live.version, live.image.is_some())), "access").await?;
            work.done("access", None);
            Ok(())
        })
    }

    fn domain<'a>(&'a self, run: &'a mut Run, domain: &'a str) -> BoxFuture<'a, Result<Vec<DnsRecord>, RpcError>> {
        Box::pin(async move {
            let ip = ip(&run.target);
            let labels: Vec<&str> = domain.split('.').collect();
            let name = if labels.len() <= 2 { "@".to_owned() } else { labels[..labels.len() - 2].join(".") };
            let kind = if ip.contains(':') { "AAAA" } else { "A" };
            Ok(vec![DnsRecord { record_type: kind.to_owned(), name, value: ip }])
        })
    }

    fn origin(&self, run: &Run) -> Option<String> {
        Some(caddy::site_address(&run.target.site, &ip(&run.target)))
    }
}

/// What a server target needs, for the list.
pub fn needs_of(target: &TargetRecord) -> Option<&'static str> {
    if target.ready {
        None
    } else if target.consent.is_some() {
        Some(needs::NOTHING)
    } else {
        Some(needs::SERVER)
    }
}
