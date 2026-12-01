//! The person's account on a host that builds and runs the app itself (`docs/BUILDER-PLAN.md`
//! 8.4.2), through the host's own tool or interface, with the configuration file the template
//! carries when it has one:
//!
//! - **Fly.io**: `fly launch --no-deploy` once when the project has no `fly.toml`, then `fly deploy
//!   --remote-only` (Fly's builders make the image), `FLY_API_TOKEN` read from the Keychain as it
//!   runs. Needs `fly` installed on this computer.
//! - **Render**: the code pushed to GitHub (`vcs.push`), the service made once through Render's
//!   interface (a Docker or Node web service, or a static site), then a deploy, followed until it
//!   is live. Roll back asks Render for an earlier deploy. A `render.yaml` blueprint is applied in
//!   Render's dashboard, not through its interface (NOT CONFIRMED that the interface cannot).
//! - **Railway**: `railway up --ci` with a project token (`RAILWAY_TOKEN`) read from the Keychain
//!   as it runs, then `railway domain` for its address.
//!
//! NOT CONFIRMED (README, "To check first"): every command line's flags and Render's request
//! fields, written from the hosts' documentation.

use super::{Adapter, Outcome, Run, client, failure, push, send, step_failed, token};
use crate::jobs::{Work, run_job};
use crate::project::App;
use crate::secrets::{self, shell_word};
use crate::service::Core;
use crate::store::{DeploymentRecord, TargetRecord};
use cc_protocol::contracts::publish::{DnsRecord, Failure, TargetAddParams, kinds};
use cc_protocol::{BoxFuture, RpcError, codes};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

const RENDER_API: &str = "https://api.render.com/v1";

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

/// The first `https://` address in a tool's output.
fn first_url(output: &str) -> Option<String> {
    output.split_whitespace().map(|word| word.trim_matches(|c: char| !c.is_ascii_graphic() || c == '"' || c == '\'' || c == ',')).find(|word| word.starts_with("https://")).map(str::to_owned)
}

// --------------------------------------------------------------------------------------- Fly

pub struct Fly;

/// The `app = "..."` line of the project's `fly.toml`.
fn fly_app(root: &std::path::Path) -> Option<String> {
    let text = std::fs::read_to_string(root.join("fly.toml")).ok()?;
    text.lines().find_map(|line| {
        let line = line.trim();
        let rest = line.strip_prefix("app")?.trim_start().strip_prefix('=')?;
        Some(rest.trim().trim_matches(['"', '\'']).to_owned()).filter(|app| !app.is_empty())
    })
}

impl Adapter for Fly {
    fn kind(&self) -> &'static str {
        kinds::FLY
    }

    fn prepare<'a>(&'a self, core: &'a Arc<Core>, app: &'a App, target: &'a mut TargetRecord, add: &'a TargetAddParams) -> BoxFuture<'a, Result<(), RpcError>> {
        Box::pin(async move {
            target.label = "Fly.io".to_owned();
            if keep_token(kinds::FLY, add, target).await?.is_none() {
                return Ok(());
            }
            let found = run_job(core, &app.root, "command -v fly || command -v flyctl", &[], &mut |_: &str| {}).await;
            if found.is_err() {
                target.ready = false;
                target.note = Some("Fly.io's tool is not installed on this computer. Install it with: curl -L https://fly.io/install.sh | sh".to_owned());
                return Ok(());
            }
            target.ready = true;
            target.note = None;
            Ok(())
        })
    }

    fn steps(&self, _app: &App) -> Vec<(&'static str, &'static str)> {
        vec![("launch", "Making the app on Fly.io"), ("upload", "Building and starting it on Fly.io")]
    }

    fn publish<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<Outcome, Failure>> {
        Box::pin(async move {
            let token_line = secrets::export_line("FLY_API_TOKEN", &secrets::account::token(kinds::FLY));
            let fly = "$(command -v fly || command -v flyctl)";
            if fly_app(&run.app.root).is_none() {
                work.start("launch", Some(format!("fly launch --no-deploy --name {} (writes fly.toml in the project)", run.target.site)));
                let script = format!("{token_line}\n\"{fly}\" launch --no-deploy --yes --name {} --copy-config", shell_word(&run.target.site));
                work.sh("launch", &run.app.root, &script, &[]).await.map_err(|failed| step_failed(work, "launch", failed, "Read the step's lines, then publish again."))?;
                work.done("launch", None);
            } else {
                work.skip("launch", "The project's fly.toml names the app.");
            }
            let app_name = fly_app(&run.app.root).unwrap_or_else(|| run.target.site.clone());
            work.start("upload", Some(format!("fly deploy --remote-only (Fly.io builds the image and starts {app_name})")));
            let script = format!("{token_line}\n\"{fly}\" deploy --remote-only");
            work.sh("upload", &run.app.root, &script, &[]).await.map_err(|failed| step_failed(work, "upload", failed, "Press Fix this: Cortex reads the build's error and fixes it."))?;
            work.done("upload", None);
            Ok(Outcome { url: format!("https://{app_name}.fly.dev"), image: None, job_id: None })
        })
    }

    fn rollback<'a>(&'a self, _run: &'a mut Run, _to: &'a DeploymentRecord, _work: &'a mut Work) -> BoxFuture<'a, Result<Outcome, Failure>> {
        Box::pin(async move { Err(failure("Fly.io keeps its own earlier versions.", "Run fly releases in a terminal, then fly deploy --image with the one you want.")) })
    }

    fn unpublish<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<(), Failure>> {
        Box::pin(async move {
            let app_name = fly_app(&run.app.root).unwrap_or_else(|| run.target.site.clone());
            work.start("stop", Some(format!("fly apps destroy {app_name}")));
            let script = format!("{}\n\"$(command -v fly || command -v flyctl)\" apps destroy {} --yes", secrets::export_line("FLY_API_TOKEN", &secrets::account::token(kinds::FLY)), shell_word(&app_name));
            work.sh("stop", &run.app.root, &script, &[]).await.map_err(|failed| step_failed(work, "stop", failed, "Destroy the app in the Fly.io dashboard."))?;
            work.done("stop", None);
            Ok(())
        })
    }

    fn domain<'a>(&'a self, run: &'a mut Run, domain: &'a str) -> BoxFuture<'a, Result<Vec<DnsRecord>, RpcError>> {
        Box::pin(async move {
            let app_name = fly_app(&run.app.root).unwrap_or_else(|| run.target.site.clone());
            let script = format!(
                "{}\n\"$(command -v fly || command -v flyctl)\" certs add {} -a {}",
                secrets::export_line("FLY_API_TOKEN", &secrets::account::token(kinds::FLY)),
                shell_word(domain),
                shell_word(&app_name)
            );
            run_job(&run.core, &run.app.root, &script, &[], &mut |_: &str| {}).await.map_err(|failed| RpcError::new(codes::UNAVAILABLE, format!("Fly.io did not take the domain: {}", failed.tail.lines().last().unwrap_or(failed.text.as_str()))))?;
            let labels: Vec<&str> = domain.split('.').collect();
            let origin = format!("{app_name}.fly.dev");
            if labels.len() <= 2 {
                let ip = crate::domains::lookup(&origin, "A").await.into_iter().next().unwrap_or_default();
                Ok(vec![DnsRecord { record_type: "A".to_owned(), name: "@".to_owned(), value: ip }])
            } else {
                Ok(vec![DnsRecord { record_type: "CNAME".to_owned(), name: labels[..labels.len() - 2].join("."), value: origin }])
            }
        })
    }

    fn origin(&self, run: &Run) -> Option<String> {
        Some(format!("{}.fly.dev", fly_app(&run.app.root).unwrap_or_else(|| run.target.site.clone())))
    }
}

// ------------------------------------------------------------------------------------ Render

pub struct Render;

impl Render {
    /// Ask for a deploy and follow it until it is live; its id.
    async fn deploy(&self, run: &Run, work: &mut Work, token: &str, service: &str, step: &str) -> Result<String, Failure> {
        let http = client();
        let made = send(http.post(format!("{RENDER_API}/services/{service}/deploys")).bearer_auth(token).json(&json!({}))).await.map_err(|error| failure(format!("Render did not start the deploy: {error}."), "Publish again."))?;
        let deploy = made.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
        self.follow(run, work, token, service, &deploy, step).await?;
        Ok(deploy)
    }

    async fn follow(&self, _run: &Run, work: &mut Work, token: &str, service: &str, deploy: &str, step: &str) -> Result<(), Failure> {
        let http = client();
        for _ in 0..720 {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let Ok(state) = send(http.get(format!("{RENDER_API}/services/{service}/deploys/{deploy}")).bearer_auth(token)).await else { continue };
            let status = state.get("status").and_then(Value::as_str).unwrap_or_default().to_owned();
            work.line(step, &format!("Render: {}", status.replace('_', " ")));
            match status.as_str() {
                "live" => return Ok(()),
                "build_failed" | "update_failed" | "canceled" | "deactivated" | "pre_deploy_failed" => {
                    work.fail_step(step, &format!("Render: {}", status.replace('_', " ")));
                    return Err(failure(format!("Render's deploy ended as {}.", status.replace('_', " ")), "Open the service's logs in the Render dashboard; press Fix this with what they say."));
                }
                _ => {}
            }
        }
        Err(failure("Render's deploy did not finish within an hour.", "Look at it in the Render dashboard."))
    }

    async fn url(&self, token: &str, service: &str) -> String {
        send(client().get(format!("{RENDER_API}/services/{service}")).bearer_auth(token)).await.ok().and_then(|value| value.pointer("/serviceDetails/url").and_then(Value::as_str).map(str::to_owned)).unwrap_or_default()
    }
}

impl Adapter for Render {
    fn kind(&self) -> &'static str {
        kinds::RENDER
    }

    fn prepare<'a>(&'a self, _core: &'a Arc<Core>, app: &'a App, target: &'a mut TargetRecord, add: &'a TargetAddParams) -> BoxFuture<'a, Result<(), RpcError>> {
        Box::pin(async move {
            target.label = "Render".to_owned();
            let Some(token) = keep_token(kinds::RENDER, add, target).await? else { return Ok(()) };
            match send(client().get(format!("{RENDER_API}/owners?limit=1")).bearer_auth(&token)).await {
                Ok(owners) => target.account = owners.pointer("/0/owner/id").and_then(Value::as_str).map(str::to_owned),
                Err(error) => {
                    target.ready = false;
                    target.note = Some(format!("Render did not accept the key: {error}."));
                    return Ok(());
                }
            }
            target.repo = super::github_repo(&app.root).await;
            if target.repo.is_none() {
                target.ready = false;
                target.note = Some("Render builds from GitHub: put this project on GitHub from the Git section first.".to_owned());
                return Ok(());
            }
            target.ready = target.account.is_some();
            target.note = (!target.ready).then(|| "This key sees no Render workspace.".to_owned());
            Ok(())
        })
    }

    fn steps(&self, _app: &App) -> Vec<(&'static str, &'static str)> {
        vec![("push", "Sending the code to GitHub"), ("service", "Making the service on Render"), ("upload", "Building and starting it on Render")]
    }

    fn publish<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<Outcome, Failure>> {
        Box::pin(async move {
            let token = token(secrets::account::token(kinds::RENDER), "Render").await?;
            push(&run.core, &run.app.root, work, "push").await?;
            let service = match run.target.remote_id.clone() {
                Some(service) => {
                    work.skip("service", "The service is there.");
                    service
                }
                None => {
                    work.start("service", Some(format!("Make the Render service {} from {}", run.target.site, run.target.repo.clone().unwrap_or_default())));
                    let repo = format!("https://github.com/{}", run.target.repo.clone().unwrap_or_default());
                    let branch = super::branch(&run.app.root).await;
                    let build = run.app.shape.build.clone().unwrap_or_default();
                    let node_build = if build.is_empty() { "npm install".to_owned() } else { format!("npm install && {build}") };
                    let publish_path = run.app.shape.output.clone().unwrap_or_else(|| "dist".to_owned());
                    let body = if run.app.is_static() {
                        json!({ "type": "static_site", "name": run.target.site, "ownerId": run.target.account, "repo": repo, "branch": branch, "autoDeploy": "no",
                            "serviceDetails": { "buildCommand": build, "publishPath": publish_path } })
                    } else if run.app.dockerfile {
                        json!({ "type": "web_service", "name": run.target.site, "ownerId": run.target.account, "repo": repo, "branch": branch, "autoDeploy": "no",
                            "serviceDetails": { "runtime": "docker", "plan": "free" } })
                    } else {
                        json!({ "type": "web_service", "name": run.target.site, "ownerId": run.target.account, "repo": repo, "branch": branch, "autoDeploy": "no",
                            "serviceDetails": { "runtime": "node", "plan": "free", "envSpecificDetails": { "buildCommand": node_build, "startCommand": "npm start" } } })
                    };
                    let made = send(client().post(format!("{RENDER_API}/services")).bearer_auth(&token).json(&body))
                        .await
                        .map_err(|error| failure(format!("Render did not make the service: {error}."), "Connect your GitHub account to Render once (Render dashboard, Account settings), then publish again."))?;
                    let id = made.pointer("/service/id").or_else(|| made.get("id")).and_then(Value::as_str).unwrap_or_default().to_owned();
                    run.target.remote_id = Some(id.clone());
                    let _ = run.core.store.put_target(&run.target).await;
                    work.done("service", None);
                    id
                }
            };
            work.start("upload", Some("Render builds the code from GitHub and starts it".to_owned()));
            let deploy = self.deploy(run, work, &token, &service, "upload").await?;
            work.done("upload", None);
            Ok(Outcome { url: self.url(&token, &service).await, image: Some(deploy), job_id: None })
        })
    }

    fn rollback<'a>(&'a self, run: &'a mut Run, to: &'a DeploymentRecord, work: &'a mut Work) -> BoxFuture<'a, Result<Outcome, Failure>> {
        Box::pin(async move {
            let token = token(secrets::account::token(kinds::RENDER), "Render").await?;
            let service = run.target.remote_id.clone().unwrap_or_default();
            let deploy = to.image.clone().ok_or_else(|| failure("Render's id of that version is not known.", "Roll back in the Render dashboard."))?;
            work.start("start", Some(format!("Ask Render to make version {} live again", to.version)));
            let made = send(client().post(format!("{RENDER_API}/services/{service}/rollback")).bearer_auth(&token).json(&json!({ "deployId": deploy })))
                .await
                .map_err(|error| failure(format!("Render did not roll back: {error}."), "Roll back in the Render dashboard."))?;
            let new = made.get("id").and_then(Value::as_str).unwrap_or(&deploy).to_owned();
            self.follow(run, work, &token, &service, &new, "start").await?;
            work.done("start", None);
            work.skip("switch", "Render switches by itself.");
            Ok(Outcome { url: self.url(&token, &service).await, image: Some(deploy), job_id: None })
        })
    }

    fn unpublish<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<(), Failure>> {
        Box::pin(async move {
            let token = token(secrets::account::token(kinds::RENDER), "Render").await?;
            let service = run.target.remote_id.clone().unwrap_or_default();
            work.start("stop", Some("Suspend the service on Render (it can be resumed there)".to_owned()));
            send(client().post(format!("{RENDER_API}/services/{service}/suspend")).bearer_auth(&token).json(&json!({}))).await.map_err(|error| failure(format!("Render did not suspend it: {error}."), "Suspend it in the Render dashboard."))?;
            work.done("stop", None);
            Ok(())
        })
    }

    fn domain<'a>(&'a self, _run: &'a mut Run, _domain: &'a str) -> BoxFuture<'a, Result<Vec<DnsRecord>, RpcError>> {
        Box::pin(async move { Err(RpcError::invalid_params("Add the domain in the Render dashboard (Settings, Custom Domains); it shows the record to add.")) })
    }
}

// ----------------------------------------------------------------------------------- Railway

pub struct Railway;

impl Adapter for Railway {
    fn kind(&self) -> &'static str {
        kinds::RAILWAY
    }

    fn prepare<'a>(&'a self, _core: &'a Arc<Core>, _app: &'a App, target: &'a mut TargetRecord, add: &'a TargetAddParams) -> BoxFuture<'a, Result<(), RpcError>> {
        Box::pin(async move {
            target.label = "Railway".to_owned();
            if keep_token(kinds::RAILWAY, add, target).await?.is_some() {
                target.ready = true;
                target.note = None;
            }
            Ok(())
        })
    }

    fn steps(&self, _app: &App) -> Vec<(&'static str, &'static str)> {
        vec![("upload", "Building and starting it on Railway"), ("switch", "Getting its address")]
    }

    fn publish<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<Outcome, Failure>> {
        Box::pin(async move {
            let host = crate::hosts::find(&run.core.env, kinds::RAILWAY).unwrap_or_default();
            let npx = if host.cli.is_empty() { "npx --yes @railway/cli@latest".to_owned() } else { host.npx() };
            let token_line = secrets::export_line("RAILWAY_TOKEN", &secrets::account::token(kinds::RAILWAY));
            work.start("upload", Some("railway up --ci (Railway builds the code and starts it)".to_owned()));
            work.sh("upload", &run.app.root, &format!("{token_line}\n{npx} up --ci"), &[]).await.map_err(|failed| step_failed(work, "upload", failed, "Press Fix this: Cortex reads the build's error and fixes it."))?;
            work.done("upload", None);
            work.start("switch", Some("railway domain (the service's address on Railway)".to_owned()));
            let output = work.sh("switch", &run.app.root, &format!("{token_line}\n{npx} domain"), &[]).await.unwrap_or_default();
            let url = first_url(&output).or_else(|| run.live.as_ref().map(|live| live.url.clone())).unwrap_or_default();
            if url.is_empty() {
                work.done("switch", Some("No address yet: add one in the Railway dashboard (Settings, Networking)."));
            } else {
                work.done("switch", None);
            }
            Ok(Outcome { url, image: None, job_id: None })
        })
    }

    fn rollback<'a>(&'a self, _run: &'a mut Run, _to: &'a DeploymentRecord, _work: &'a mut Work) -> BoxFuture<'a, Result<Outcome, Failure>> {
        Box::pin(async move { Err(failure("Railway keeps its own earlier versions.", "Open the service's Deployments in the Railway dashboard and choose Redeploy on the one you want.")) })
    }

    fn unpublish<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<(), Failure>> {
        Box::pin(async move {
            let host = crate::hosts::find(&run.core.env, kinds::RAILWAY).unwrap_or_default();
            let npx = if host.cli.is_empty() { "npx --yes @railway/cli@latest".to_owned() } else { host.npx() };
            work.start("stop", Some("railway down (removes the newest deployment)".to_owned()));
            let script = format!("{}\n{npx} down --yes", secrets::export_line("RAILWAY_TOKEN", &secrets::account::token(kinds::RAILWAY)));
            work.sh("stop", &run.app.root, &script, &[]).await.map_err(|failed| step_failed(work, "stop", failed, "Remove the deployment in the Railway dashboard."))?;
            work.done("stop", None);
            Ok(())
        })
    }

    fn domain<'a>(&'a self, _run: &'a mut Run, _domain: &'a str) -> BoxFuture<'a, Result<Vec<DnsRecord>, RpcError>> {
        Box::pin(async move { Err(RpcError::invalid_params("Add the domain in the Railway dashboard (Settings, Networking); it shows the record to add.")) })
    }
}
