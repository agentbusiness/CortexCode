//! The places a project goes live, each an adapter behind one trait ([`Adapter`]). The service
//! runs the parts every target shares (the check, the static build, the records, the live check);
//! an adapter does what is its own: what it needs before it can be used, uploading or starting a
//! version, making an earlier one live again, taking it off line, and the DNS records of a domain.
//!
//! - `server.rs`: the person's own server over SSH, Docker and Caddy, our gate for access.
//! - `statics.rs`: Cloudflare (Workers static assets, direct upload), GitHub Pages (git data
//!   interface), Netlify and Vercel (their command-line tools).
//! - `hosted.rs`: Fly.io, Render and Railway, through their tools and interfaces.
//! - `panels.rs`: Coolify and Dokploy, through their HTTP interfaces.
//!
//! - `gateway.rs`: the share gateway (`mesh.site.publish`): an address for one person.
//! - `quick.rs`: a Cloudflare quick tunnel to the running app, for testing only.
//! - `node.rs`: a server that is a member of the mesh: the image sent over the mesh, run there by
//!   that computer's own publish plugin (`publish.node.*`).

pub mod gateway;
pub mod hosted;
pub mod node;
pub mod panels;
pub mod quick;
pub mod server;
pub mod statics;

/// A Cloudflare quick tunnel to the running app (`cloudflared tunnel --url`), for testing.
pub const QUICK_LINK: &str = "quick-link";

/// Every kind this plugin offers, in the order a person is shown them: the contract's served
/// kinds and the mesh's two (`mesh-node`, `gateway`), and the quick link.
pub const OFFERED: &[&str] = &[
    kinds::SERVER,
    kinds::MESH_NODE,
    kinds::GATEWAY,
    QUICK_LINK,
    kinds::CLOUDFLARE,
    kinds::GITHUB_PAGES,
    kinds::NETLIFY,
    kinds::VERCEL,
    kinds::FLY,
    kinds::RENDER,
    kinds::RAILWAY,
    kinds::COOLIFY,
    kinds::DOKPLOY,
];

use crate::jobs::Work;
use crate::project::App;
use crate::service::Core;
use crate::store::{DeploymentRecord, TargetRecord};
use cc_protocol::contracts::publish::{DnsRecord, Failure, TargetAddParams, kinds};
use cc_protocol::{BoxFuture, RpcError};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// Everything one publish, roll back or unpublish knows.
pub struct Run {
    pub core: Arc<Core>,
    pub app: App,
    pub target: TargetRecord,
    /// The version being made (or made live again).
    pub version: u32,
    pub deployment_key: String,
    /// Who may see it: `anyone`, `password`, `invited`, `mesh`.
    pub access_mode: String,
    /// The site's password's hash, for `password`.
    pub password_hash: Option<String>,
    /// The site's signing key (hex), for the gate.
    pub key: String,
    /// The ids of invitations taken back or past their end.
    pub revoked: Vec<String>,
    /// The person's own domains for the site.
    pub domains: Vec<String>,
    /// The static build to upload (a kept copy, `<home>/publish/builds/<site>/v<n>`).
    pub output: Option<PathBuf>,
    /// What is live now, before this run.
    pub live: Option<DeploymentRecord>,
    /// The project's secrets' names (`preview.secret.list`): a server app gets them as environment
    /// variables, their values asked of the preview plugin when it starts ([`secret_values`]).
    pub secret_names: Vec<String>,
}

/// What a publish or a roll back left live.
#[derive(Debug, Clone, Default)]
pub struct Outcome {
    pub url: String,
    /// The image it runs, on a server.
    pub image: Option<String>,
    /// The tools job that keeps it open (a quick link).
    pub job_id: Option<String>,
}

/// One kind of target.
pub trait Adapter: Send + Sync {
    fn kind(&self) -> &'static str;

    /// Make the target usable: keep the token, look at the server, find the account. Sets
    /// `target.ready`, `note`, `consent`, `label` and what it learned (`arch`, `account`,
    /// `remote_id`, `repo`).
    fn prepare<'a>(&'a self, core: &'a Arc<Core>, app: &'a App, target: &'a mut TargetRecord, add: &'a TargetAddParams) -> BoxFuture<'a, Result<(), RpcError>>;

    /// The steps of a publish after the shared check and build, in order: `(id, title)`.
    fn steps(&self, app: &App) -> Vec<(&'static str, &'static str)>;

    /// Words added to the project's build command for this target (a base path).
    fn build_suffix(&self, _target: &TargetRecord, _app: &App) -> Option<String> {
        None
    }

    /// Put `run.version` live.
    fn publish<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<Outcome, Failure>>;

    /// Make the earlier deployment `to` live again (`run.version` is its version).
    fn rollback<'a>(&'a self, run: &'a mut Run, to: &'a DeploymentRecord, work: &'a mut Work) -> BoxFuture<'a, Result<Outcome, Failure>>;

    /// Take the site off line.
    fn unpublish<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<(), Failure>>;

    /// Apply a new access setting or list of taken-back invitations without a new version.
    fn apply_access<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<(), Failure>> {
        let mode = run.access_mode.clone();
        Box::pin(async move {
            let _ = work;
            if mode == "anyone" {
                Ok(())
            } else {
                Err(Failure { text: "This host can only show the site to anyone.".to_owned(), next: "Publish on your own server to ask for a password or invite people.".to_owned(), findings: Vec::new() })
            }
        })
    }

    /// The DNS records that point `domain` at the site, and tell the host about the domain.
    fn domain<'a>(&'a self, run: &'a mut Run, domain: &'a str) -> BoxFuture<'a, Result<Vec<DnsRecord>, RpcError>>;

    /// The names the site answers on before the domain (what a pointing domain resolves to).
    fn origin(&self, run: &Run) -> Option<String> {
        let _ = run;
        None
    }
}

/// The adapter of a kind.
pub fn adapter(kind: &str) -> Option<Box<dyn Adapter>> {
    Some(match kind {
        kinds::SERVER => Box::new(server::Server),
        kinds::CLOUDFLARE => Box::new(statics::Cloudflare),
        kinds::GITHUB_PAGES => Box::new(statics::GithubPages),
        kinds::NETLIFY => Box::new(statics::Netlify),
        kinds::VERCEL => Box::new(statics::Vercel),
        kinds::FLY => Box::new(hosted::Fly),
        kinds::RENDER => Box::new(hosted::Render),
        kinds::RAILWAY => Box::new(hosted::Railway),
        kinds::COOLIFY => Box::new(panels::Panel { kind: kinds::COOLIFY }),
        kinds::DOKPLOY => Box::new(panels::Panel { kind: kinds::DOKPLOY }),
        kinds::GATEWAY => Box::new(gateway::Gateway),
        kinds::MESH_NODE => Box::new(node::MeshNode),
        QUICK_LINK => Box::new(quick::QuickLink),
        _ => return None,
    })
}

// ---- shared helpers ----

pub fn failure(text: impl Into<String>, next: impl Into<String>) -> Failure {
    Failure { text: text.into(), next: next.into(), findings: Vec::new() }
}

/// A step's command failed: the step shows why, the job's failure says what next.
pub fn step_failed(work: &mut Work, step: &str, failed: crate::jobs::StepFailed, next: &str) -> Failure {
    let shown = if failed.tail.is_empty() { failed.text.clone() } else { format!("{}\n{}", failed.text, failed.tail) };
    work.fail_step(step, &shown);
    let last = failed.tail.lines().last().unwrap_or("").trim();
    let text = if last.is_empty() { failed.text } else { format!("{} {last}", failed.text) };
    failure(text, next)
}

/// The values of the project's secrets a server app gets, `(name, value)` in `run.secret_names`
/// order, asked of the preview plugin that keeps them (`preview.secret.values`: a host call, not a
/// shell command) when the step starts. A name it no longer keeps is left out.
pub async fn secret_values(run: &Run) -> Result<Vec<(String, String)>, Failure> {
    use cc_protocol::contracts::preview::{SecretValuesParams, SecretValuesResult, methods as preview_methods};
    let names: Vec<String> = run.secret_names.iter().filter(|name| crate::secrets::env_name(name)).cloned().collect();
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let params = SecretValuesParams { project_id: run.target.project_id.clone(), names: names.clone() };
    let answer = match cc_protocol::to_value(&params) {
        Ok(params) => run.core.frame.call(preview_methods::SECRET_VALUES, params).await.and_then(cc_protocol::parse_params::<SecretValuesResult>),
        Err(error) => Err(error),
    };
    let values = answer.map_err(|error| failure(format!("The app's secrets could not be read: {}.", error.message.trim_end_matches('.')), "Allow CortexCode in the Keychain prompt, then publish again."))?.values;
    Ok(names.into_iter().filter_map(|name| values.get(&name).map(|value| (name.clone(), value.clone()))).collect())
}

/// Owned `(name, value)` pairs as [`crate::jobs::run_job`]'s environment takes them.
pub fn env_refs(env: &[(String, String)]) -> Vec<(&str, String)> {
    env.iter().map(|(name, value)| (name.as_str(), value.clone())).collect()
}

/// A provider's token from the Keychain.
pub async fn token(account: String, label: &str) -> Result<String, Failure> {
    match crate::secrets::get_async(account).await {
        Ok(Some(token)) if !token.is_empty() => Ok(token),
        Ok(_) => Err(failure(format!("The {label} token is not kept on this computer."), format!("Open Publish, choose {label} and paste the token once."))),
        Err(error) => Err(failure(format!("The {label} token could not be read from {}: {error}.", crate::secrets::store_name()), "Allow CortexCode in the Keychain prompt, then publish again.")),
    }
}

pub fn client() -> reqwest::Client {
    reqwest::Client::builder().timeout(Duration::from_secs(120)).user_agent("CortexCode-publish").build().unwrap_or_default()
}

/// The message of a host's JSON error answer, or its text.
fn error_text(status: reqwest::StatusCode, body: &str) -> String {
    let value: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let message = value
        .pointer("/errors/0/message")
        .or_else(|| value.get("message"))
        .or_else(|| value.get("error"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| body.chars().take(300).collect());
    format!("{} ({})", message.trim(), status.as_u16())
}

/// Send a request and read its JSON answer; a status of 400 or more is an error in words.
pub async fn send(request: reqwest::RequestBuilder) -> Result<Value, String> {
    let answer = request.send().await.map_err(|error| format!("no answer: {error}"))?;
    let status = answer.status();
    let body = answer.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(error_text(status, &body));
    }
    if body.trim().is_empty() {
        return Ok(Value::Null);
    }
    Ok(serde_json::from_str(&body).unwrap_or(Value::String(body)))
}

/// The status of an answer, without reading it as an error (a lookup that may be missing).
pub async fn status_of(request: reqwest::RequestBuilder) -> Result<(u16, Value), String> {
    let answer = request.send().await.map_err(|error| format!("no answer: {error}"))?;
    let status = answer.status().as_u16();
    let body = answer.text().await.unwrap_or_default();
    Ok((status, serde_json::from_str(&body).unwrap_or(Value::Null)))
}

/// The files of a folder, as paths relative to it with `/`.
pub fn files_of(dir: &std::path::Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(folder) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() {
                stack.push(path);
            } else if kind.is_file() {
                let rel = path.strip_prefix(dir).map(|rel| rel.to_string_lossy().replace('\\', "/")).unwrap_or_default();
                out.push((rel, path));
            }
        }
    }
    out.sort();
    out
}

/// The media type of a file, from its extension.
pub fn mime(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" | "cjs" => "application/javascript",
        "json" | "map" | "webmanifest" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "txt" => "text/plain",
        "xml" => "application/xml",
        "wasm" => "application/wasm",
        "pdf" => "application/pdf",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        _ => "application/octet-stream",
    }
}

/// `owner/name` of the project's GitHub repository, from its `origin` remote.
pub async fn github_repo(root: &std::path::Path) -> Option<String> {
    let output = tokio::process::Command::new("git").arg("-C").arg(root).args(["remote", "get-url", "origin"]).stdin(std::process::Stdio::null()).output().await.ok()?;
    let url = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let rest = url.strip_prefix("https://github.com/").or_else(|| url.strip_prefix("git@github.com:")).or_else(|| url.strip_prefix("ssh://git@github.com/"))?;
    let rest = rest.trim_end_matches('/').trim_end_matches(".git");
    let mut parts = rest.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    (!owner.is_empty() && !name.is_empty()).then(|| format!("{owner}/{name}"))
}

/// The current branch of the project (`main` when it cannot be read).
pub async fn branch(root: &std::path::Path) -> String {
    let output = tokio::process::Command::new("git").arg("-C").arg(root).args(["rev-parse", "--abbrev-ref", "HEAD"]).stdin(std::process::Stdio::null()).output().await;
    output.ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned()).filter(|b| !b.is_empty() && b != "HEAD").unwrap_or_else(|| "main".to_owned())
}

/// Push the project's branch to GitHub (`vcs.push`), for the hosts that build from the repository.
pub async fn push(core: &Core, root: &std::path::Path, work: &mut Work, step: &str) -> Result<(), Failure> {
    work.start(step, Some("git push to GitHub".to_owned()));
    let answer = core.frame.call("vcs.push", serde_json::json!({ "root": root.to_string_lossy() })).await.map_err(|error| failure(format!("The code was not pushed: {}.", error.message.trim_end_matches('.')), "Commit your changes and connect GitHub in Settings, then publish again."))?;
    let ok = answer.get("ok").and_then(Value::as_bool).unwrap_or(false);
    if !ok {
        let detail = answer.get("detail").and_then(Value::as_str).unwrap_or("the remote refused it").to_owned();
        work.fail_step(step, &detail);
        return Err(failure(format!("The code was not pushed to GitHub: {detail}."), "Commit your changes and check the GitHub connection in Settings, then publish again."));
    }
    work.done(step, None);
    Ok(())
}
