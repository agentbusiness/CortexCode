//! A server that is a member of the mesh (`docs/BUILDER-PLAN.md` 8.3; `node/`): "My own server"
//! with no SSH keys, no registry and no ports opened by hand.
//!
//! **Here (the person's computer)**, the target `mesh-node`: the image is built here for the
//! server's processor and sent over the mesh (`mesh.image.push`: only the layers the server lacks
//! travel); a static build goes as one archive (`mesh.file.send`). Then this plugin on the server
//! does the rest, reached with `mesh.call` (the node's `serve_members` lets its members call
//! `publish.`):
//!
//! | Method (served on the node) | What |
//! |---|---|
//! | `publish.node.list {}` | `{arch, ip, docker, sites: [{site, version, url, status, image?}]}` |
//! | `publish.node.deploy.run {site, version, image_ref? \| archive?, port?, env_names, env, access, ip?}` | `{url, version}`: the version started behind Caddy and switched to once it answers |
//! | `publish.node.rollback.run {site, version, image_ref?, env, access, ip?}` | `{url, version}`: an earlier version live again (also how a change of access is applied) |
//! | `publish.node.remove.run {site}` | `{}`: the site out of Caddy, its containers stopped |
//!
//! **There (the node)**, the same Docker, Caddy and gate as the person's own server over SSH
//! (`server.rs`'s script bodies, the same `/opt/cortex` layout), run on its own machine with
//! `bash`. The gate's key and the password's hash arrive in the call and are written by this
//! process into files only the node's user reads (never through a script). The app's secrets
//! arrive as `env` in the call (the mesh is end to end encrypted) and go to `docker run
//! --env-file /dev/stdin` on its standard input: no file holds them. The node's own sites are
//! `NodeSite` records in its own graph.

use super::server::{self, PRELUDE};
use super::{Adapter, Outcome, Run, failure, step_failed};
use crate::caddy::{self, Site, Upstream};
use crate::jobs::Work;
use crate::project::App;
use crate::service::Core;
use crate::store::{DeploymentRecord, NodeSiteRecord, TargetRecord};
use cc_protocol::contracts::mesh::{FileSent, ImagePushResult, PeersResult};
use cc_protocol::contracts::now_ms;
use cc_protocol::contracts::publish::{DnsRecord, Failure, TargetAddParams, access, needs};
use cc_protocol::{BoxFuture, RpcError, codes, parse_params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::AsyncWriteExt;

pub const LIST: &str = "publish.node.list";
pub const DEPLOY_RUN: &str = "publish.node.deploy.run";
pub const ROLLBACK_RUN: &str = "publish.node.rollback.run";
pub const REMOVE_RUN: &str = "publish.node.remove.run";
pub const METHODS: &[&str] = &[LIST, DEPLOY_RUN, ROLLBACK_RUN, REMOVE_RUN];

pub struct MeshNode;

/// Who may see a site, as the node's gate needs it: the hash, never the password.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NodeAccess {
    #[serde(default)]
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default)]
    pub revoked: Vec<String>,
}

/// What `publish.node.list` answers.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NodeInfo {
    #[serde(default)]
    pub arch: String,
    #[serde(default)]
    pub ip: String,
    #[serde(default)]
    pub docker: bool,
    #[serde(default)]
    pub sites: Vec<NodeSiteInfo>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NodeSiteInfo {
    pub site: String,
    pub version: u32,
    pub url: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct DeployParams {
    site: String,
    version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    image_ref: Option<String>,
    /// A static build's archive, as `mesh.file.send` left it in this computer's inbox.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    archive: Option<String>,
    /// The port the app listens on in its container (every app is given `PORT=8080`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    port: Option<u16>,
    #[serde(default)]
    env_names: Vec<String>,
    /// The app's secrets: `NAME -> value`, passed to `docker run` on its standard input only.
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default)]
    access: NodeAccess,
    /// This server's public address, when the asking computer knows it better.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ip: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct RemoveParams {
    site: String,
}

// ---- here: the members that can be a server ----

/// The members that can run a site: Linux, Docker, and this plugin there.
pub async fn members(core: &Core) -> Vec<(String, String)> {
    let Ok(answer) = core.frame.call("mesh.peers", json!({})).await else { return Vec::new() };
    let Ok(peers) = parse_params::<PeersResult>(answer) else { return Vec::new() };
    peers
        .peers
        .into_iter()
        .filter(|peer| !peer.member.local)
        .filter(|peer| {
            peer.card.as_ref().is_some_and(|card| card.docker && card.os_version.to_ascii_lowercase().contains("linux") && card.plugins.iter().any(|plugin| plugin.id == "publish"))
        })
        .map(|peer| (peer.member.node, peer.member.name))
        .collect()
}

/// A call to this plugin on the node.
async fn node_call(core: &Core, node: &str, method: &str, params: Value) -> Result<Value, RpcError> {
    core.frame.call("mesh.call", json!({ "node": node, "method": method, "params": params })).await
}

fn node_of(target: &TargetRecord) -> String {
    target.host.clone().unwrap_or_default()
}

/// Who may see the run's site, for the node's gate.
fn access_of(run: &Run) -> NodeAccess {
    NodeAccess {
        mode: run.access_mode.clone(),
        password_hash: if run.access_mode == access::PASSWORD { run.password_hash.clone() } else { None },
        key: Some(run.key.clone()).filter(|key| !key.is_empty()),
        revoked: run.revoked.clone(),
    }
}

/// The app's secrets' values, asked of the preview plugin now, for the node's `docker run`.
async fn env_of(run: &Run) -> Result<BTreeMap<String, String>, Failure> {
    Ok(super::secret_values(run).await?.into_iter().collect())
}

/// The node's answer `{url}`.
fn url_of(answer: &Value) -> String {
    answer.get("url").and_then(Value::as_str).unwrap_or_default().to_owned()
}

fn node_failed(work: &mut Work, step: &str, error: RpcError) -> Failure {
    let text = error.message.trim().trim_end_matches('.').to_owned();
    work.fail_step(step, &text);
    let next = if error.code == codes::UNAVAILABLE { "Check that the server is on and joined to your mesh (Settings > Mesh), then try again." } else { "Read the step's lines, then try again." };
    failure(format!("Your server said: {text}."), next)
}

impl Adapter for MeshNode {
    fn kind(&self) -> &'static str {
        "mesh-node"
    }

    fn prepare<'a>(&'a self, core: &'a Arc<Core>, _app: &'a App, target: &'a mut TargetRecord, add: &'a TargetAddParams) -> BoxFuture<'a, Result<(), RpcError>> {
        Box::pin(async move {
            let node = add.host.clone().map(|host| host.trim().to_owned()).filter(|host| !host.is_empty()).or_else(|| target.host.clone()).unwrap_or_default();
            if node.is_empty() {
                target.ready = false;
                target.note = Some("Add a server to your mesh first.".to_owned());
                return Ok(());
            }
            target.host = Some(node.clone());
            let name = members(core).await.into_iter().find(|(id, _)| *id == node).map(|(_, name)| name).unwrap_or_else(|| "server".to_owned());
            target.label = format!("My own server {name}");
            match node_call(core, &node, LIST, json!({})).await.and_then(parse_params::<NodeInfo>) {
                Ok(info) => {
                    target.arch = Some(info.arch.clone()).filter(|arch| arch == "amd64" || arch == "arm64");
                    target.remote_id = Some(info.ip.clone()).filter(|ip| !ip.is_empty());
                    if !info.docker {
                        target.ready = false;
                        target.note = Some(format!("Docker is not running on {name}. Start it there (sudo systemctl start docker), then try again."));
                    } else if target.arch.is_none() {
                        target.ready = false;
                        target.note = Some(format!("{name}'s processor is neither Intel/AMD nor ARM 64-bit, which CortexCode cannot build for."));
                    } else {
                        target.ready = true;
                        target.note = None;
                    }
                }
                Err(error) => {
                    target.ready = false;
                    target.note = Some(format!("{name} did not answer ({}). Check that it is on and its CortexCode is up to date.", error.message.trim().trim_end_matches('.')));
                }
            }
            Ok(())
        })
    }

    fn steps(&self, app: &App) -> Vec<(&'static str, &'static str)> {
        if app.is_static() {
            vec![("send", "Sending the site to your server"), ("switch", "Making it live")]
        } else {
            vec![("image", "Building the app's image"), ("send", "Sending the image to your server"), ("switch", "Starting the new version and switching to it")]
        }
    }

    fn publish<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<Outcome, Failure>> {
        Box::pin(async move {
            let node = node_of(&run.target);
            let site = run.target.site.clone();
            let version = run.version;
            let mut params = DeployParams {
                site: site.clone(),
                version,
                port: Some(caddy::APP_PORT),
                env_names: run.secret_names.clone(),
                access: access_of(run),
                ip: run.target.remote_id.clone(),
                ..DeployParams::default()
            };
            let mut image = None;
            if run.app.is_static() {
                let Some(output) = run.output.clone() else { return Err(failure("There is no built site to send.", "Publish again: the build runs first.")) };
                work.start("send", Some("Pack the built site and send it over your mesh".to_owned()));
                let outbox = run.core.env.home.join("publish").join("outbox");
                let archive = outbox.join(format!("{site}-v{version}.tgz"));
                let script = format!(
                    "mkdir -p {}\nCOPYFILE_DISABLE=1 tar -C {} -czf {} .",
                    crate::secrets::shell_word(&outbox.to_string_lossy()),
                    crate::secrets::shell_word(&output.to_string_lossy()),
                    crate::secrets::shell_word(&archive.to_string_lossy())
                );
                work.sh("send", &run.app.root, &script, &[]).await.map_err(|failed| step_failed(work, "send", failed, "Check the free disk space, then publish again."))?;
                let sent = run.core.frame.call("mesh.file.send", json!({ "member": node, "path": archive.to_string_lossy() })).await.and_then(parse_params::<FileSent>);
                let _ = std::fs::remove_file(&archive);
                let sent = sent.map_err(|error| node_failed(work, "send", error))?;
                work.done("send", None);
                params.archive = Some(sent.path);
            } else {
                let arch = run.target.arch.clone().unwrap_or_else(|| "amd64".to_owned());
                let tag = server::image(&site, version);
                let (shown, script) = server::image_build(&run.app, &arch, &tag);
                work.start("image", Some(shown));
                work.sh("image", &run.app.root, &script, &[]).await.map_err(|failed| step_failed(work, "image", failed, "Press Fix this: Cortex reads the build's error and fixes it."))?;
                work.done("image", None);
                work.start("send", Some(format!("Send {tag} over your mesh: only the layers your server does not have yet")));
                let pushed = run.core.frame.call("mesh.image.push", json!({ "member": node, "image_ref": tag })).await.and_then(parse_params::<ImagePushResult>).map_err(|error| node_failed(work, "send", error))?;
                let said = if pushed.present { "Your server had this image already.".to_owned() } else { format!("{} layer{} sent, {} kept.", pushed.sent_layers, if pushed.sent_layers == 1 { "" } else { "s" }, pushed.kept_layers) };
                work.done("send", Some(said.as_str()));
                params.env = env_of(run).await?;
                params.image_ref = Some(tag.clone());
                image = Some(tag);
            }
            work.start("switch", Some("Your server starts the new version, waits until it answers, then switches Caddy to it (the old one is kept for Roll back)".to_owned()));
            let value = serde_json::to_value(&params).map_err(|error| failure(error.to_string(), "Try again."))?;
            let answer = node_call(&run.core, &node, DEPLOY_RUN, value).await.map_err(|error| node_failed(work, "switch", error))?;
            work.done("switch", None);
            Ok(Outcome { url: url_of(&answer), image, job_id: None })
        })
    }

    fn rollback<'a>(&'a self, run: &'a mut Run, to: &'a DeploymentRecord, work: &'a mut Work) -> BoxFuture<'a, Result<Outcome, Failure>> {
        Box::pin(async move {
            work.start("start", Some(format!("Your server starts version {} again and waits until it answers", to.version)));
            let env = if to.image.is_some() { env_of(run).await? } else { BTreeMap::new() };
            let params = DeployParams { site: run.target.site.clone(), version: to.version, image_ref: to.image.clone(), env_names: run.secret_names.clone(), env, access: access_of(run), ip: run.target.remote_id.clone(), ..DeployParams::default() };
            let value = serde_json::to_value(&params).map_err(|error| failure(error.to_string(), "Try again."))?;
            let answer = node_call(&run.core, &node_of(&run.target), ROLLBACK_RUN, value).await.map_err(|error| node_failed(work, "start", error))?;
            work.done("start", None);
            work.skip("switch", "Your server switched to it.");
            Ok(Outcome { url: url_of(&answer), image: to.image.clone(), job_id: None })
        })
    }

    fn unpublish<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<(), Failure>> {
        Box::pin(async move {
            work.start("stop", Some("Your server takes the site out of Caddy and stops it".to_owned()));
            node_call(&run.core, &node_of(&run.target), REMOVE_RUN, json!({ "site": run.target.site })).await.map_err(|error| node_failed(work, "stop", error))?;
            work.done("stop", None);
            Ok(())
        })
    }

    /// The live version made live again with the new rules (the node writes the gate's settings).
    fn apply_access<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<(), Failure>> {
        Box::pin(async move {
            if run.access_mode == access::MESH {
                return Err(failure("Showing the site to your mesh is not ready yet.", "Choose a password or invite people for now."));
            }
            let Some(live) = run.live.clone() else { return Err(failure("The site is not live.", "Publish it first.")) };
            work.start("access", Some("Your server writes who may see the site for its gate and reloads Caddy".to_owned()));
            let env = if live.image.is_some() { env_of(run).await? } else { BTreeMap::new() };
            let params = DeployParams { site: run.target.site.clone(), version: live.version, image_ref: live.image.clone(), env_names: run.secret_names.clone(), env, access: access_of(run), ip: run.target.remote_id.clone(), ..DeployParams::default() };
            let value = serde_json::to_value(&params).map_err(|error| failure(error.to_string(), "Try again."))?;
            node_call(&run.core, &node_of(&run.target), ROLLBACK_RUN, value).await.map_err(|error| node_failed(work, "access", error))?;
            work.done("access", None);
            Ok(())
        })
    }

    fn domain<'a>(&'a self, _run: &'a mut Run, _domain: &'a str) -> BoxFuture<'a, Result<Vec<DnsRecord>, RpcError>> {
        Box::pin(async move { Err(RpcError::invalid_params("Your own domain on a mesh server is not ready yet. Publish on your server over SSH to use your domain.")) })
    }
}

/// What a mesh-node target needs when not ready: a server added to the mesh.
pub fn needs_of(target: &TargetRecord) -> Option<&'static str> {
    if target.ready { None } else { Some(needs::SERVER) }
}

// ---- there: this computer is the server node ----

/// This machine's processor as Docker names it.
fn arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    }
}

/// Whether an IPv4 address is reachable from the internet.
fn public(ip: std::net::Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    !(ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() || ip.is_broadcast() || ip.is_documentation() || (a == 100 && (64..128).contains(&b)))
}

/// This server's public address: the one given, else the first public IPv4 the mesh reaches it
/// at (`mesh.status`'s `addrs`).
async fn public_ip(core: &Core, given: Option<&str>) -> Option<String> {
    if let Some(given) = given.map(str::trim).filter(|ip| ip.parse::<std::net::IpAddr>().is_ok()) {
        return Some(given.to_owned());
    }
    let status = core.frame.call("mesh.status", json!({})).await.ok()?;
    let pattern = regex::Regex::new(r"(\d{1,3}\.\d{1,3}\.\d{1,3}\.\d{1,3})").ok()?;
    let addrs: Vec<String> = status.get("addrs").and_then(Value::as_array).map(|list| list.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
    addrs.iter().flat_map(|addr| pattern.captures_iter(addr).filter_map(|c| c.get(1).map(|m| m.as_str().to_owned())).collect::<Vec<_>>()).find(|ip| ip.parse::<std::net::Ipv4Addr>().is_ok_and(public))
}

/// Run a script body on this machine (after [`PRELUDE`]), `input` on its standard input; its
/// output, or its last lines when it fails.
async fn local_sh(body: &str, input: Option<String>) -> Result<String, String> {
    let mut command = tokio::process::Command::new("bash");
    command.arg("-c").arg(format!("set -o pipefail\n{PRELUDE}{body}"));
    command.stdin(if input.is_some() { std::process::Stdio::piped() } else { std::process::Stdio::null() });
    command.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    let mut child = command.spawn().map_err(|error| format!("bash could not start: {error}"))?;
    if let Some(input) = input
        && let Some(mut stdin) = child.stdin.take()
    {
        stdin.write_all(input.as_bytes()).await.map_err(|error| format!("the environment could not be passed: {error}"))?;
        drop(stdin);
    }
    let output = child.wait_with_output().await.map_err(|error| error.to_string())?;
    let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    if output.status.success() { Ok(text) } else { Err(crate::jobs::last_lines(&text, 20)) }
}

/// A file only this user reads, written by this process.
fn write_private(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path).map_err(|error| format!("{}: {error}", path.display()))?;
    file.write_all(text.as_bytes()).map_err(|error| format!("{}: {error}", path.display()))
}

fn refused(why: impl Into<String>) -> RpcError {
    RpcError::new(codes::UNAVAILABLE, why)
}

fn valid_site(site: &str) -> bool {
    !site.is_empty() && site.len() <= 60 && site.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// The base, the gate and the site's gate settings.
async fn base(core: &Core, site: &str, access: &NodeAccess) -> Result<(), RpcError> {
    local_sh(&server::setup_body(), None).await.map_err(|lines| refused(format!("Docker or Caddy could not be set up here: {lines}")))?;
    match crate::skills::gate_binary(&core.env, arch()) {
        Some(binary) => {
            let wanted = std::fs::read(&binary).map_err(|error| refused(error.to_string()))?;
            let installed = Path::new("/opt/cortex/bin/cx-gate");
            if std::fs::read(installed).ok().as_deref() != Some(wanted.as_slice()) {
                let next = Path::new("/opt/cortex/bin/cx-gate.new");
                std::fs::write(next, &wanted).map_err(|error| refused(format!("the gate could not be installed: {error}")))?;
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(next, std::fs::Permissions::from_mode(0o755)).map_err(|error| refused(error.to_string()))?;
                std::fs::rename(next, installed).map_err(|error| refused(error.to_string()))?;
                let _ = local_sh("$D rm -f cortex-gate >/dev/null 2>&1 || true", None).await;
            }
            local_sh(&server::gate_run_body(), None).await.map_err(|lines| refused(format!("the gate could not start: {lines}")))?;
        }
        None if access.mode != access::ANYONE => return Err(refused("this server's CortexCode does not carry the gate for passwords and invitations; update it, or show the site to anyone")),
        None => {}
    }
    let mode = if access.mode.is_empty() { access::ANYONE } else { access.mode.as_str() };
    local_sh(&server::gate_settings_body(site, mode, &access.revoked, &[]), None).await.map_err(|lines| refused(format!("the gate's settings could not be written: {lines}")))?;
    let dir = PathBuf::from(server::gate_dir(site));
    if let Some(key) = access.key.as_deref().filter(|key| !key.is_empty()) {
        write_private(&dir.join("key"), key).map_err(refused)?;
    }
    if mode == access::PASSWORD {
        let hash = access.password_hash.as_deref().filter(|hash| !hash.is_empty()).ok_or_else(|| RpcError::invalid_params("a password site needs its password's hash"))?;
        write_private(&dir.join("password"), hash).map_err(refused)?;
    }
    Ok(())
}

/// The Caddyfile written whole from this node's live sites, and Caddy reloaded.
async fn reload(core: &Core, ip: &str) -> Result<(), RpcError> {
    let sites = core.store.node_sites().await?;
    let mut out: Vec<Site> = sites
        .iter()
        .filter(|site| site.status == "live")
        .map(|site| Site {
            site: site.site.clone(),
            address: caddy::site_address(&site.site, ip),
            domains: Vec::new(),
            access_mode: site.access_mode.clone(),
            upstream: if site.image.is_some() { Upstream::Container(caddy::container(&site.site, site.version)) } else { Upstream::Folder(format!("/srv/sites/{}/v{}", site.site, site.version)) },
        })
        .collect();
    out.sort_by(|a, b| a.site.cmp(&b.site));
    local_sh(&server::caddy_reload_body(&caddy::caddyfile(&out)), None).await.map_err(|lines| refused(format!("Caddy did not take the new settings (the sites before stay): {lines}")))?;
    Ok(())
}

/// `NAME=value` lines for `docker run --env-file /dev/stdin`.
fn env_lines(env: &BTreeMap<String, String>) -> Option<String> {
    let lines: String = env.iter().filter(|(name, value)| crate::secrets::env_name(name) && !value.contains('\n')).map(|(name, value)| format!("{name}={value}\n")).collect();
    (!lines.is_empty()).then_some(lines)
}

/// Make `version` of a site live here: started (an app) or unpacked (a static build) before,
/// then recorded, Caddy switched, the old container stopped and old versions pruned.
async fn make_live(core: &Core, p: DeployParams, fresh: bool) -> Result<Value, RpcError> {
    if !valid_site(&p.site) {
        return Err(RpcError::invalid_params("`site` is lowercase letters, digits and dashes"));
    }
    let ip = public_ip(core, p.ip.as_deref()).await.ok_or_else(|| refused("this server's public address is not known; give it as `ip`"))?;
    base(core, &p.site, &p.access).await?;
    let site = p.site.clone();
    let version = p.version;
    let previous = core.store.node_sites().await?.into_iter().find(|known| known.site == site);
    match (&p.image_ref, &p.archive) {
        (Some(_), _) => {
            let container = caddy::container(&site, version);
            let input = env_lines(&p.env);
            let remove = if fresh { format!("$D rm -f {container} >/dev/null 2>&1 || true\n") } else { String::new() };
            let body = format!("{remove}{}", server::start_version(&site, version, input.is_some()));
            if let Err(lines) = local_sh(&body, input).await {
                if fresh {
                    let _ = local_sh(&format!("$D rm -f {container} >/dev/null 2>&1 || true"), None).await;
                }
                return Err(refused(format!("version {version} did not start; the one live before stays live. {lines}")));
            }
        }
        (None, Some(archive)) => {
            let inbox = core.env.home.join(cc_protocol::contracts::mesh::INBOX_DIR);
            let path = PathBuf::from(archive);
            let inside = std::fs::canonicalize(&path).ok().zip(std::fs::canonicalize(&inbox).ok()).is_some_and(|(path, inbox)| path.starts_with(inbox));
            if !inside {
                return Err(RpcError::invalid_params("`archive` is a file the mesh delivered to this server's inbox"));
            }
            let folder = format!("/opt/cortex/sites/{site}/v{version}");
            let body = format!("rm -rf {folder}\nmkdir -p {folder}\ntar -xzf {} -C {folder}", crate::secrets::shell_word(&path.to_string_lossy()));
            let unpacked = local_sh(&body, None).await;
            let _ = std::fs::remove_file(&path);
            unpacked.map_err(|lines| refused(format!("the site could not be unpacked: {lines}")))?;
        }
        (None, None) => {
            let folder = format!("/opt/cortex/sites/{site}/v{version}");
            if !Path::new(&folder).is_dir() {
                return Err(RpcError::not_found(format!("version {version} of {site} is no longer on this server; publish again")));
            }
        }
    }
    let url = format!("https://{}", caddy::site_address(&site, &ip));
    let record = NodeSiteRecord { site: site.clone(), version, image: p.image_ref.clone(), url: url.clone(), access_mode: if p.access.mode.is_empty() { access::ANYONE.to_owned() } else { p.access.mode.clone() }, status: "live".to_owned(), made_ms: now_ms() };
    core.store.put_node_site(&record).await?;
    if let Err(error) = reload(core, &ip).await {
        if let Some(previous) = previous {
            let _ = core.store.put_node_site(&previous).await;
        }
        return Err(error);
    }
    if let Some(previous) = previous.filter(|previous| previous.version != version && previous.image.is_some()) {
        let _ = local_sh(&format!("$D stop {} >/dev/null 2>&1 || true", caddy::container(&site, previous.version)), None).await;
    }
    if fresh {
        let _ = local_sh(&server::prune_body(&site, version), None).await;
    }
    Ok(json!({ "url": url, "version": version }))
}

/// The node's side: `publish.node.*`.
pub async fn serve(core: &Core, method: &str, params: Value) -> Result<Value, RpcError> {
    match method {
        LIST => {
            let docker = local_sh("$D info >/dev/null 2>&1", None).await.is_ok();
            let sites = core.store.node_sites().await.unwrap_or_default().into_iter().map(|site| NodeSiteInfo { site: site.site, version: site.version, url: site.url, status: site.status, image: site.image }).collect();
            let info = NodeInfo { arch: arch().to_owned(), ip: public_ip(core, None).await.unwrap_or_default(), docker, sites };
            serde_json::to_value(info).map_err(|error| RpcError::internal(error.to_string()))
        }
        DEPLOY_RUN => make_live(core, parse_params(params)?, true).await,
        ROLLBACK_RUN => make_live(core, parse_params(params)?, false).await,
        REMOVE_RUN => {
            let p: RemoveParams = parse_params(params)?;
            let Some(mut known) = core.store.node_sites().await?.into_iter().find(|known| known.site == p.site) else {
                return Err(RpcError::not_found(format!("{} is not on this server", p.site)));
            };
            known.status = "unpublished".to_owned();
            core.store.put_node_site(&known).await?;
            let ip = public_ip(core, None).await.unwrap_or_else(|| "127.0.0.1".to_owned());
            reload(core, &ip).await?;
            let site = &known.site;
            let _ = local_sh(&format!("for name in $($D ps --filter label=cortex.site={site} --format '{{{{.Names}}}}'); do $D stop \"$name\" >/dev/null; done"), None).await;
            Ok(json!({}))
        }
        other => Err(RpcError::unknown_method(other)),
    }
}
