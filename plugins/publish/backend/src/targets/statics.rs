//! Static sites on the person's own account (`docs/BUILDER-PLAN.md` 8.2): the build here, then
//! the host's own interface with a token kept in the Keychain. A roll back uploads the kept build
//! of that version again (`<home>/publish/builds/<site>/v<n>`), the same way for every host.
//!
//! - **Cloudflare**: Workers static assets, direct upload (an assets-only Worker): an upload
//!   session with the manifest of every file's hash and size, the files Cloudflare lacks uploaded
//!   in its buckets, then the Worker written with the completion token, and its `workers.dev`
//!   address switched on. Access: anyone (Cloudflare Access is not simple to set up for a person).
//! - **GitHub Pages**: the build committed to the `gh-pages` branch through GitHub's git data
//!   interface (no git on this computer, no files written), with the token of the GitHub
//!   connection (`vcs.github.credential`); Pages switched on for that branch.
//! - **Netlify**: the site made once through Netlify's interface, then `netlify deploy --prod
//!   --dir <build> --site <id>` with `NETLIFY_AUTH_TOKEN` read from the Keychain as it runs.
//! - **Vercel**: `vercel deploy --prod` of the build folder (static), or `vercel pull`, `vercel
//!   build`, `vercel deploy --prebuilt --prod` for an app with functions, with `VERCEL_TOKEN` read
//!   from the Keychain as it runs. A token is in a tool's environment only, never on its command
//!   line (which every process on the computer can read).
//!
//! NOT CONFIRMED (README, "To check first"): the exact Cloudflare upload fields (`hash` as the
//! first 32 hex digits of the file's SHA-256, `base64=true` parts named by hash, `metadata.assets.jwt`
//! for an assets-only Worker without a module), the Netlify and Vercel tools' current flags, and
//! that the Vercel tool takes `VERCEL_TOKEN` from its environment without `--token`.

use super::{Adapter, Outcome, Run, client, failure, files_of, mime, send, status_of, step_failed, token};
use crate::jobs::Work;
use crate::project::App;
use crate::secrets::{self, shell_word};
use crate::service::Core;
use crate::store::{DeploymentRecord, TargetRecord};
use base64::Engine;
use cc_protocol::contracts::publish::{DnsRecord, Failure, TargetAddParams, kinds};
use cc_protocol::{BoxFuture, RpcError, codes};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

const CF_API: &str = "https://api.cloudflare.com/client/v4";
const GH_API: &str = "https://api.github.com";
const NETLIFY_API: &str = "https://api.netlify.com/api/v1";
const VERCEL_API: &str = "https://api.vercel.com";

/// Keep a pasted token (when one came) and check it is there.
async fn keep_token(kind: &str, add: &TargetAddParams, target: &mut TargetRecord) -> Result<Option<String>, RpcError> {
    let account = secrets::account::token(kind);
    if let Some(token) = add.token.as_deref().map(str::trim).filter(|token| !token.is_empty()) {
        secrets::set_async(account.clone(), token.to_owned()).await.map_err(|error| RpcError::new(codes::UNAVAILABLE, error))?;
    }
    let kept = secrets::get_async(account).await.map_err(|error| RpcError::new(codes::UNAVAILABLE, error))?.filter(|token| !token.is_empty());
    if kept.is_none() {
        target.ready = false;
        target.note = Some("Paste the token once; it is kept in the Keychain.".to_owned());
    }
    Ok(kept)
}

fn rpc(error: String) -> RpcError {
    RpcError::new(codes::UNAVAILABLE, error)
}

// ---------------------------------------------------------------------------------- Cloudflare

pub struct Cloudflare;

impl Cloudflare {
    async fn upload(&self, run: &Run, work: &mut Work, dir: &Path) -> Result<String, Failure> {
        let token = token(secrets::account::token(kinds::CLOUDFLARE), "Cloudflare").await?;
        let account = run.target.account.clone().ok_or_else(|| failure("The Cloudflare account is not known.", "Add Cloudflare again in Publish."))?;
        let script = run.target.site.clone();
        let http = client();
        work.start("upload", Some(format!("Upload the built site to the Worker {script} on your Cloudflare account")));

        // The manifest: every file's hash and size.
        let files = files_of(dir);
        let mut manifest = serde_json::Map::new();
        let mut by_hash: BTreeMap<String, (String, std::path::PathBuf)> = BTreeMap::new();
        for (rel, path) in &files {
            let bytes = std::fs::read(path).map_err(|error| failure(format!("{rel} could not be read: {error}."), "Publish again."))?;
            let hash = hex::encode(Sha256::digest(&bytes))[..32].to_owned();
            manifest.insert(format!("/{rel}"), json!({ "hash": hash, "size": bytes.len() }));
            by_hash.insert(hash, (rel.clone(), path.clone()));
        }
        let session = send(http.post(format!("{CF_API}/accounts/{account}/workers/scripts/{script}/assets-upload-session")).bearer_auth(&token).json(&json!({ "manifest": manifest })))
            .await
            .map_err(|error| failure(format!("Cloudflare refused the upload: {error}."), "Check that the token may edit Workers, then publish again."))?;
        let mut completion = session.pointer("/result/jwt").and_then(Value::as_str).unwrap_or_default().to_owned();
        let buckets: Vec<Vec<String>> = session
            .pointer("/result/buckets")
            .and_then(Value::as_array)
            .map(|buckets| buckets.iter().map(|bucket| bucket.as_array().map(|hashes| hashes.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default()).collect())
            .unwrap_or_default();
        let total = buckets.len();
        for (at, bucket) in buckets.into_iter().enumerate() {
            work.line("upload", &format!("Sending part {} of {total}", at + 1));
            let mut form = reqwest::multipart::Form::new();
            for hash in &bucket {
                let Some((rel, path)) = by_hash.get(hash) else { continue };
                let bytes = std::fs::read(path).unwrap_or_default();
                let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
                let part = reqwest::multipart::Part::text(encoded).file_name(hash.clone()).mime_str(mime(rel)).map_err(|error| failure(format!("{rel}: {error}"), "Publish again."))?;
                form = form.part(hash.clone(), part);
            }
            let answer = send(http.post(format!("{CF_API}/accounts/{account}/workers/assets/upload?base64=true")).bearer_auth(&completion).multipart(form))
                .await
                .map_err(|error| failure(format!("Cloudflare did not take the files: {error}."), "Publish again."))?;
            if let Some(jwt) = answer.pointer("/result/jwt").and_then(Value::as_str) {
                completion = jwt.to_owned();
            }
        }
        work.done("upload", Some(format!("{} files", files.len()).as_str()));

        work.start("switch", Some(format!("Make the new files the Worker {script}'s, on its workers.dev address")));
        let metadata = json!({
            "assets": { "jwt": completion, "config": { "not_found_handling": "single-page-application" } },
            "compatibility_date": "2025-01-01",
        });
        let form = reqwest::multipart::Form::new().part("metadata", reqwest::multipart::Part::text(metadata.to_string()).mime_str("application/json").map_err(|error| failure(error.to_string(), "Publish again."))?);
        send(http.put(format!("{CF_API}/accounts/{account}/workers/scripts/{script}")).bearer_auth(&token).multipart(form))
            .await
            .map_err(|error| failure(format!("Cloudflare did not make the new version live: {error}."), "Publish again."))?;
        let _ = send(http.post(format!("{CF_API}/accounts/{account}/workers/scripts/{script}/subdomain")).bearer_auth(&token).json(&json!({ "enabled": true, "previews_enabled": false }))).await;
        let subdomain = send(http.get(format!("{CF_API}/accounts/{account}/workers/subdomain")).bearer_auth(&token))
            .await
            .ok()
            .and_then(|value| value.pointer("/result/subdomain").and_then(Value::as_str).map(str::to_owned))
            .ok_or_else(|| failure("The site is up, but your Cloudflare account has no workers.dev name yet.", "Open Workers & Pages in the Cloudflare dashboard once to choose it, then publish again."))?;
        work.done("switch", None);
        Ok(format!("https://{script}.{subdomain}.workers.dev"))
    }
}

impl Adapter for Cloudflare {
    fn kind(&self) -> &'static str {
        kinds::CLOUDFLARE
    }

    fn prepare<'a>(&'a self, _core: &'a Arc<Core>, _app: &'a App, target: &'a mut TargetRecord, add: &'a TargetAddParams) -> BoxFuture<'a, Result<(), RpcError>> {
        Box::pin(async move {
            target.label = "Cloudflare".to_owned();
            let Some(token) = keep_token(kinds::CLOUDFLARE, add, target).await? else { return Ok(()) };
            match send(client().get(format!("{CF_API}/accounts")).bearer_auth(&token)).await {
                Ok(answer) => match answer.pointer("/result/0/id").and_then(Value::as_str) {
                    Some(id) => {
                        target.account = Some(id.to_owned());
                        target.ready = true;
                        target.note = None;
                    }
                    None => {
                        target.ready = false;
                        target.note = Some("This token cannot see any Cloudflare account. Make one from the template \"Edit Cloudflare Workers\".".to_owned());
                    }
                },
                Err(error) => {
                    target.ready = false;
                    target.note = Some(format!("Cloudflare did not accept the token: {error}."));
                }
            }
            Ok(())
        })
    }

    fn steps(&self, _app: &App) -> Vec<(&'static str, &'static str)> {
        vec![("upload", "Sending the site to Cloudflare"), ("switch", "Making it live")]
    }

    fn publish<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<Outcome, Failure>> {
        Box::pin(async move {
            let dir = run.output.clone().ok_or_else(|| failure("There is no built site to send.", "Publish again: the build runs first."))?;
            let url = self.upload(run, work, &dir).await?;
            Ok(Outcome { url, image: None, job_id: None })
        })
    }

    fn rollback<'a>(&'a self, run: &'a mut Run, to: &'a DeploymentRecord, work: &'a mut Work) -> BoxFuture<'a, Result<Outcome, Failure>> {
        Box::pin(async move {
            let dir = to.build.clone().map(std::path::PathBuf::from).filter(|dir| dir.is_dir()).ok_or_else(|| failure("That version's files are no longer kept on this computer.", "Publish the current code instead."))?;
            let url = self.upload(run, work, &dir).await?;
            Ok(Outcome { url, image: None, job_id: None })
        })
    }

    fn unpublish<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<(), Failure>> {
        Box::pin(async move {
            let token = token(secrets::account::token(kinds::CLOUDFLARE), "Cloudflare").await?;
            let account = run.target.account.clone().unwrap_or_default();
            let script = run.target.site.clone();
            work.start("stop", Some(format!("Delete the Worker {script} from your Cloudflare account")));
            send(client().delete(format!("{CF_API}/accounts/{account}/workers/scripts/{script}?force=true")).bearer_auth(&token))
                .await
                .map_err(|error| failure(format!("Cloudflare did not delete the site: {error}."), "Try again, or delete the Worker in the Cloudflare dashboard."))?;
            work.done("stop", None);
            Ok(())
        })
    }

    /// A Worker's own domain: Cloudflare adds the records itself when the domain's zone is in the
    /// same account; no record to add by hand.
    fn domain<'a>(&'a self, run: &'a mut Run, domain: &'a str) -> BoxFuture<'a, Result<Vec<DnsRecord>, RpcError>> {
        Box::pin(async move {
            let token = token(secrets::account::token(kinds::CLOUDFLARE), "Cloudflare").await.map_err(|f| rpc(f.text))?;
            let account = run.target.account.clone().unwrap_or_default();
            let http = client();
            let zone = crate::domains::cloudflare_zone(&http, &token, domain).await.map_err(rpc)?;
            let Some(zone) = zone else {
                return Err(RpcError::invalid_params(format!("{domain} is not in your Cloudflare account. Add the domain to Cloudflare first (its nameservers move there), then add it here.")));
            };
            send(http.put(format!("{CF_API}/accounts/{account}/workers/domains")).bearer_auth(&token).json(&json!({ "hostname": domain, "service": run.target.site, "environment": "production", "zone_id": zone })))
                .await
                .map_err(|error| rpc(format!("Cloudflare did not add the domain: {error}")))?;
            Ok(Vec::new())
        })
    }
}

// -------------------------------------------------------------------------------- GitHub Pages

pub struct GithubPages;

async fn github_token(core: &Core) -> Result<(String, String), Failure> {
    let answer = core.frame.call("vcs.github.credential", json!({})).await.map_err(|error| failure(format!("GitHub is not connected: {}.", error.message.trim_end_matches('.')), "Connect GitHub in Settings, then publish again."))?;
    let token = answer.get("token").and_then(Value::as_str).unwrap_or_default().to_owned();
    let login = answer.get("login").and_then(Value::as_str).unwrap_or_default().to_owned();
    if token.is_empty() {
        return Err(failure("GitHub is not connected.", "Connect GitHub in Settings, then publish again."));
    }
    Ok((login, token))
}

impl GithubPages {
    async fn upload(&self, run: &Run, work: &mut Work, dir: &Path, version: u32) -> Result<String, Failure> {
        let (_, token) = github_token(&run.core).await?;
        let repo = run.target.repo.clone().ok_or_else(|| failure("This project is not on GitHub yet.", "Put it on GitHub from the Git section, then publish again."))?;
        let http = client();
        let gh = |request: reqwest::RequestBuilder| request.bearer_auth(&token).header("Accept", "application/vnd.github+json").header("X-GitHub-Api-Version", "2022-11-28");
        work.start("upload", Some(format!("Commit the built site to the gh-pages branch of {repo}")));
        let mut tree = Vec::new();
        let mut files = files_of(dir);
        files.push((".nojekyll".to_owned(), std::path::PathBuf::new()));
        let total = files.len();
        for (at, (rel, path)) in files.iter().enumerate() {
            if at % 10 == 0 {
                work.line("upload", &format!("{} of {total} files", at + 1));
            }
            let bytes = if path.as_os_str().is_empty() { Vec::new() } else { std::fs::read(path).map_err(|error| failure(format!("{rel}: {error}"), "Publish again."))? };
            let blob = send(gh(http.post(format!("{GH_API}/repos/{repo}/git/blobs"))).json(&json!({ "content": base64::engine::general_purpose::STANDARD.encode(bytes), "encoding": "base64" })))
                .await
                .map_err(|error| failure(format!("GitHub did not take {rel}: {error}."), "Check the GitHub connection's rights (repo), then publish again."))?;
            let sha = blob.get("sha").and_then(Value::as_str).unwrap_or_default();
            tree.push(json!({ "path": rel, "mode": "100644", "type": "blob", "sha": sha }));
        }
        let made = send(gh(http.post(format!("{GH_API}/repos/{repo}/git/trees"))).json(&json!({ "tree": tree }))).await.map_err(|error| failure(format!("GitHub did not take the site: {error}."), "Publish again."))?;
        let tree_sha = made.get("sha").and_then(Value::as_str).unwrap_or_default().to_owned();
        let (status, current) = status_of(gh(http.get(format!("{GH_API}/repos/{repo}/git/ref/heads/gh-pages")))).await.map_err(|error| failure(error, "Publish again."))?;
        let parent = (status == 200).then(|| current.pointer("/object/sha").and_then(Value::as_str).map(str::to_owned)).flatten();
        let commit = send(gh(http.post(format!("{GH_API}/repos/{repo}/git/commits"))).json(&json!({ "message": format!("Publish version {version}"), "tree": tree_sha, "parents": parent.iter().collect::<Vec<_>>() })))
            .await
            .map_err(|error| failure(format!("GitHub did not take the commit: {error}."), "Publish again."))?;
        let commit_sha = commit.get("sha").and_then(Value::as_str).unwrap_or_default().to_owned();
        let moved = if parent.is_some() {
            send(gh(http.patch(format!("{GH_API}/repos/{repo}/git/refs/heads/gh-pages"))).json(&json!({ "sha": commit_sha, "force": true }))).await
        } else {
            send(gh(http.post(format!("{GH_API}/repos/{repo}/git/refs"))).json(&json!({ "ref": "refs/heads/gh-pages", "sha": commit_sha }))).await
        };
        moved.map_err(|error| failure(format!("GitHub did not move the gh-pages branch: {error}."), "Publish again."))?;
        work.done("upload", Some(format!("{total} files").as_str()));

        work.start("switch", Some(format!("Switch on GitHub Pages for the gh-pages branch of {repo}")));
        let (status, pages) = status_of(gh(http.get(format!("{GH_API}/repos/{repo}/pages")))).await.map_err(|error| failure(error, "Publish again."))?;
        let pages = if status == 404 {
            send(gh(http.post(format!("{GH_API}/repos/{repo}/pages"))).json(&json!({ "source": { "branch": "gh-pages", "path": "/" } })))
                .await
                .map_err(|error| failure(format!("GitHub Pages could not be switched on: {error}."), "A private repository needs a paid GitHub plan for Pages: make the repository public, or choose another place."))?
        } else {
            pages
        };
        work.done("switch", None);
        let (owner, name) = repo.split_once('/').unwrap_or((repo.as_str(), ""));
        let fallback = if name.eq_ignore_ascii_case(&format!("{owner}.github.io")) { format!("https://{}", name.to_ascii_lowercase()) } else { format!("https://{}.github.io/{name}/", owner.to_ascii_lowercase()) };
        Ok(pages.get("html_url").and_then(Value::as_str).map(str::to_owned).unwrap_or(fallback))
    }
}

impl Adapter for GithubPages {
    fn kind(&self) -> &'static str {
        kinds::GITHUB_PAGES
    }

    fn prepare<'a>(&'a self, core: &'a Arc<Core>, app: &'a App, target: &'a mut TargetRecord, _add: &'a TargetAddParams) -> BoxFuture<'a, Result<(), RpcError>> {
        Box::pin(async move {
            target.label = "GitHub Pages".to_owned();
            if let Err(f) = github_token(core).await {
                target.ready = false;
                target.note = Some(format!("{} {}", f.text, f.next));
                return Ok(());
            }
            match super::github_repo(&app.root).await {
                Some(repo) => {
                    target.repo = Some(repo);
                    target.ready = true;
                    target.note = None;
                }
                None => {
                    target.ready = false;
                    target.note = Some("This project is not on GitHub yet. Put it there from the Git section first.".to_owned());
                }
            }
            Ok(())
        })
    }

    fn steps(&self, _app: &App) -> Vec<(&'static str, &'static str)> {
        vec![("upload", "Sending the site to GitHub"), ("switch", "Switching on GitHub Pages")]
    }

    /// A project site lives under `/<repository>/`: a Vite build is told its base.
    fn build_suffix(&self, target: &TargetRecord, app: &App) -> Option<String> {
        let repo = target.repo.as_deref()?;
        let (owner, name) = repo.split_once('/')?;
        if name.eq_ignore_ascii_case(&format!("{owner}.github.io")) || app.framework.as_deref() != Some("vite") {
            return None;
        }
        Some(format!("-- --base=/{name}/"))
    }

    fn publish<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<Outcome, Failure>> {
        Box::pin(async move {
            let dir = run.output.clone().ok_or_else(|| failure("There is no built site to send.", "Publish again: the build runs first."))?;
            let url = self.upload(run, work, &dir, run.version).await?;
            Ok(Outcome { url, image: None, job_id: None })
        })
    }

    fn rollback<'a>(&'a self, run: &'a mut Run, to: &'a DeploymentRecord, work: &'a mut Work) -> BoxFuture<'a, Result<Outcome, Failure>> {
        Box::pin(async move {
            let dir = to.build.clone().map(std::path::PathBuf::from).filter(|dir| dir.is_dir()).ok_or_else(|| failure("That version's files are no longer kept on this computer.", "Publish the current code instead."))?;
            let url = self.upload(run, work, &dir, to.version).await?;
            Ok(Outcome { url, image: None, job_id: None })
        })
    }

    fn unpublish<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<(), Failure>> {
        Box::pin(async move {
            let (_, token) = github_token(&run.core).await?;
            let repo = run.target.repo.clone().unwrap_or_default();
            work.start("stop", Some(format!("Switch off GitHub Pages for {repo} (the gh-pages branch stays)")));
            send(client().delete(format!("{GH_API}/repos/{repo}/pages")).bearer_auth(&token).header("Accept", "application/vnd.github+json"))
                .await
                .map_err(|error| failure(format!("GitHub did not switch Pages off: {error}."), "Switch it off in the repository's settings, Pages."))?;
            work.done("stop", None);
            Ok(())
        })
    }

    fn domain<'a>(&'a self, run: &'a mut Run, domain: &'a str) -> BoxFuture<'a, Result<Vec<DnsRecord>, RpcError>> {
        Box::pin(async move {
            let (login, token) = github_token(&run.core).await.map_err(|f| rpc(f.text))?;
            let repo = run.target.repo.clone().unwrap_or_default();
            let owner = repo.split('/').next().filter(|owner| !owner.is_empty()).unwrap_or(&login).to_ascii_lowercase();
            send(client().put(format!("{GH_API}/repos/{repo}/pages")).bearer_auth(&token).header("Accept", "application/vnd.github+json").json(&json!({ "cname": domain, "source": { "branch": "gh-pages", "path": "/" } })))
                .await
                .map_err(|error| rpc(format!("GitHub did not take the domain: {error}")))?;
            let labels: Vec<&str> = domain.split('.').collect();
            if labels.len() <= 2 {
                // GitHub's published addresses for an apex domain.
                Ok(["185.199.108.153", "185.199.109.153"].iter().map(|ip| DnsRecord { record_type: "A".to_owned(), name: "@".to_owned(), value: (*ip).to_owned() }).collect())
            } else {
                Ok(vec![DnsRecord { record_type: "CNAME".to_owned(), name: labels[..labels.len() - 2].join("."), value: format!("{owner}.github.io") }])
            }
        })
    }

    fn origin(&self, run: &Run) -> Option<String> {
        run.target.repo.as_deref().and_then(|repo| repo.split('/').next()).map(|owner| format!("{}.github.io", owner.to_ascii_lowercase()))
    }
}

// ------------------------------------------------------------------------------------ Netlify

pub struct Netlify;

impl Netlify {
    async fn deploy(&self, run: &Run, work: &mut Work, dir: &Path) -> Result<String, Failure> {
        let site_id = run.target.remote_id.clone().ok_or_else(|| failure("The Netlify site is not known.", "Add Netlify again in Publish."))?;
        let host = crate::hosts::find(&run.core.env, kinds::NETLIFY).unwrap_or_default();
        let npx = if host.cli.is_empty() { "npx --yes netlify-cli@latest".to_owned() } else { host.npx() };
        work.start("upload", Some(format!("netlify deploy --prod --dir {} --site {site_id}", dir.display())));
        let script = format!(
            "{}\n{npx} deploy --prod --dir {} --site {} --json",
            secrets::export_line("NETLIFY_AUTH_TOKEN", &secrets::account::token(kinds::NETLIFY)),
            shell_word(&dir.to_string_lossy()),
            shell_word(&site_id)
        );
        let output = work.sh("upload", &run.app.root, &script, &[]).await.map_err(|failed| step_failed(work, "upload", failed, "Read the step's lines, then publish again."))?;
        work.done("upload", None);
        let answer: Value = output.find('{').and_then(|at| serde_json::from_str(&output[at..]).ok()).unwrap_or(Value::Null);
        let url = answer.get("url").and_then(Value::as_str).map(str::to_owned).or_else(|| run.live.as_ref().map(|live| live.url.clone())).unwrap_or_default();
        Ok(url)
    }
}

impl Adapter for Netlify {
    fn kind(&self) -> &'static str {
        kinds::NETLIFY
    }

    fn prepare<'a>(&'a self, _core: &'a Arc<Core>, _app: &'a App, target: &'a mut TargetRecord, add: &'a TargetAddParams) -> BoxFuture<'a, Result<(), RpcError>> {
        Box::pin(async move {
            target.label = "Netlify".to_owned();
            let Some(token) = keep_token(kinds::NETLIFY, add, target).await? else { return Ok(()) };
            if target.remote_id.is_some() {
                target.ready = true;
                target.note = None;
                return Ok(());
            }
            match send(client().post(format!("{NETLIFY_API}/sites")).bearer_auth(&token).json(&json!({ "name": target.site }))).await {
                Ok(site) => {
                    target.remote_id = site.get("id").and_then(Value::as_str).map(str::to_owned);
                    target.ready = target.remote_id.is_some();
                    target.note = (!target.ready).then(|| "Netlify made no site.".to_owned());
                }
                Err(error) => {
                    target.ready = false;
                    target.note = Some(format!("Netlify did not accept the token or the site: {error}."));
                }
            }
            Ok(())
        })
    }

    fn steps(&self, _app: &App) -> Vec<(&'static str, &'static str)> {
        vec![("upload", "Sending the site to Netlify")]
    }

    fn publish<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<Outcome, Failure>> {
        Box::pin(async move {
            let dir = run.output.clone().ok_or_else(|| failure("There is no built site to send.", "Publish again: the build runs first."))?;
            let url = self.deploy(run, work, &dir).await?;
            Ok(Outcome { url, image: None, job_id: None })
        })
    }

    fn rollback<'a>(&'a self, run: &'a mut Run, to: &'a DeploymentRecord, work: &'a mut Work) -> BoxFuture<'a, Result<Outcome, Failure>> {
        Box::pin(async move {
            let dir = to.build.clone().map(std::path::PathBuf::from).filter(|dir| dir.is_dir()).ok_or_else(|| failure("That version's files are no longer kept on this computer.", "Publish the current code instead."))?;
            let url = self.deploy(run, work, &dir).await?;
            Ok(Outcome { url, image: None, job_id: None })
        })
    }

    fn unpublish<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<(), Failure>> {
        Box::pin(async move {
            let token = token(secrets::account::token(kinds::NETLIFY), "Netlify").await?;
            let site = run.target.remote_id.clone().unwrap_or_default();
            work.start("stop", Some("Delete the site from your Netlify account".to_owned()));
            send(client().delete(format!("{NETLIFY_API}/sites/{site}")).bearer_auth(&token)).await.map_err(|error| failure(format!("Netlify did not delete the site: {error}."), "Delete it in the Netlify dashboard."))?;
            work.done("stop", None);
            Ok(())
        })
    }

    fn domain<'a>(&'a self, run: &'a mut Run, domain: &'a str) -> BoxFuture<'a, Result<Vec<DnsRecord>, RpcError>> {
        Box::pin(async move {
            let token = token(secrets::account::token(kinds::NETLIFY), "Netlify").await.map_err(|f| rpc(f.text))?;
            let site = run.target.remote_id.clone().unwrap_or_default();
            send(client().patch(format!("{NETLIFY_API}/sites/{site}")).bearer_auth(&token).json(&json!({ "custom_domain": domain }))).await.map_err(|error| rpc(format!("Netlify did not take the domain: {error}")))?;
            let labels: Vec<&str> = domain.split('.').collect();
            let target = format!("{}.netlify.app", run.target.site);
            if labels.len() <= 2 {
                // Netlify's published load balancer address for an apex domain.
                Ok(vec![DnsRecord { record_type: "A".to_owned(), name: "@".to_owned(), value: "75.2.60.5".to_owned() }])
            } else {
                Ok(vec![DnsRecord { record_type: "CNAME".to_owned(), name: labels[..labels.len() - 2].join("."), value: target }])
            }
        })
    }

    fn origin(&self, run: &Run) -> Option<String> {
        Some(format!("{}.netlify.app", run.target.site))
    }
}

// ------------------------------------------------------------------------------------- Vercel

pub struct Vercel;

impl Adapter for Vercel {
    fn kind(&self) -> &'static str {
        kinds::VERCEL
    }

    fn prepare<'a>(&'a self, _core: &'a Arc<Core>, _app: &'a App, target: &'a mut TargetRecord, add: &'a TargetAddParams) -> BoxFuture<'a, Result<(), RpcError>> {
        Box::pin(async move {
            target.label = "Vercel".to_owned();
            let Some(token) = keep_token(kinds::VERCEL, add, target).await? else { return Ok(()) };
            match send(client().get(format!("{VERCEL_API}/v2/user")).bearer_auth(&token)).await {
                Ok(_) => {
                    target.ready = true;
                    target.note = None;
                }
                Err(error) => {
                    target.ready = false;
                    target.note = Some(format!("Vercel did not accept the token: {error}."));
                }
            }
            Ok(())
        })
    }

    fn steps(&self, app: &App) -> Vec<(&'static str, &'static str)> {
        if app.is_static() { vec![("upload", "Sending the site to Vercel")] } else { vec![("link", "Linking the project to Vercel"), ("upload", "Building and sending the app to Vercel")] }
    }

    fn publish<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<Outcome, Failure>> {
        Box::pin(async move {
            let host = crate::hosts::find(&run.core.env, kinds::VERCEL).unwrap_or_default();
            let npx = if host.cli.is_empty() { "npx --yes vercel@latest".to_owned() } else { host.npx() };
            // The token reaches the tool in its environment (`VERCEL_TOKEN`, read from the Keychain
            // when the step runs), never on its command line, where any process could read it.
            let token_line = secrets::export_line("VERCEL_TOKEN", &secrets::account::token(kinds::VERCEL));
            let project = shell_word(&run.target.site);
            let output = if run.app.is_static() {
                let dir = run.output.clone().ok_or_else(|| failure("There is no built site to send.", "Publish again: the build runs first."))?;
                work.start("upload", Some(format!("vercel deploy {} --prod --yes", dir.display())));
                let script = format!("{token_line}\ncd {}\n{npx} deploy --prod --yes --name {project}", shell_word(&dir.to_string_lossy()));
                work.sh("upload", &run.app.root, &script, &[]).await.map_err(|failed| step_failed(work, "upload", failed, "Read the step's lines, then publish again."))?
            } else {
                work.start("link", Some(format!("vercel link --project {} and vercel pull (production settings)", run.target.site)));
                let script = format!("{token_line}\n{npx} link --yes --project {project}\n{npx} pull --yes --environment=production");
                work.sh("link", &run.app.root, &script, &[]).await.map_err(|failed| step_failed(work, "link", failed, "Read the step's lines, then publish again."))?;
                work.done("link", None);
                work.start("upload", Some("vercel build --prod, then vercel deploy --prebuilt --prod".to_owned()));
                let script = format!("{token_line}\n{npx} build --prod\n{npx} deploy --prebuilt --prod --yes");
                work.sh("upload", &run.app.root, &script, &[]).await.map_err(|failed| step_failed(work, "upload", failed, "Press Fix this: Cortex reads the build's error and fixes it."))?
            };
            work.done("upload", None);
            let url = format!("https://{}.vercel.app", run.target.site);
            let _ = output;
            Ok(Outcome { url, image: None, job_id: None })
        })
    }

    fn rollback<'a>(&'a self, _run: &'a mut Run, _to: &'a DeploymentRecord, _work: &'a mut Work) -> BoxFuture<'a, Result<Outcome, Failure>> {
        Box::pin(async move { Err(failure("Vercel keeps its own earlier versions.", "Open the project's Deployments in the Vercel dashboard and choose Promote on the one you want.")) })
    }

    fn unpublish<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<(), Failure>> {
        Box::pin(async move {
            let token = token(secrets::account::token(kinds::VERCEL), "Vercel").await?;
            work.start("stop", Some(format!("Delete the project {} from your Vercel account", run.target.site)));
            send(client().delete(format!("{VERCEL_API}/v9/projects/{}", run.target.site)).bearer_auth(&token)).await.map_err(|error| failure(format!("Vercel did not delete the project: {error}."), "Delete it in the Vercel dashboard."))?;
            work.done("stop", None);
            Ok(())
        })
    }

    fn domain<'a>(&'a self, run: &'a mut Run, domain: &'a str) -> BoxFuture<'a, Result<Vec<DnsRecord>, RpcError>> {
        Box::pin(async move {
            let token = token(secrets::account::token(kinds::VERCEL), "Vercel").await.map_err(|f| rpc(f.text))?;
            send(client().post(format!("{VERCEL_API}/v10/projects/{}/domains", run.target.site)).bearer_auth(&token).json(&json!({ "name": domain })))
                .await
                .map_err(|error| rpc(format!("Vercel did not take the domain: {error}")))?;
            let labels: Vec<&str> = domain.split('.').collect();
            if labels.len() <= 2 {
                // Vercel's published address for an apex domain.
                Ok(vec![DnsRecord { record_type: "A".to_owned(), name: "@".to_owned(), value: "76.76.21.21".to_owned() }])
            } else {
                Ok(vec![DnsRecord { record_type: "CNAME".to_owned(), name: labels[..labels.len() - 2].join("."), value: "cname.vercel-dns.com".to_owned() }])
            }
        })
    }

    fn origin(&self, _run: &Run) -> Option<String> {
        Some("cname.vercel-dns.com".to_owned())
    }
}
