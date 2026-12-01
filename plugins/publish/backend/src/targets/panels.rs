//! A self-hosted panel the person runs (`docs/BUILDER-PLAN.md` 8.4.3), through its HTTP
//! interface with a token kept in the Keychain (one per panel address). The panel builds the app
//! from the project's GitHub repository (pushed first through `vcs.push`); a public repository is
//! assumed (a private one needs the panel's own GitHub connection, set up in the panel).
//!
//! - **Coolify** (`<panel>/api/v1`, `Authorization: Bearer`): the first project and server it
//!   lists, an application made once from the public repository (`/applications/public`, the
//!   Dockerfile when there is one, else Nixpacks), then `/deploy?uuid=`, followed until finished.
//! - **Dokploy** (`<panel>/api`, `x-api-key`): the first project's first environment, an
//!   application made once (`application.create`), its Git source and build type set, then
//!   `application.deploy`.
//!
//! NOT CONFIRMED (README, "To check first"): every path and field above, written from the
//! panels' documentation of late 2025; both change often.

use super::{Adapter, Outcome, Run, client, failure, push, send};
use crate::jobs::Work;
use crate::project::App;
use crate::secrets;
use crate::service::Core;
use crate::store::{DeploymentRecord, TargetRecord};
use cc_protocol::contracts::publish::{DnsRecord, Failure, TargetAddParams, kinds};
use cc_protocol::{BoxFuture, RpcError, codes};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

pub struct Panel {
    pub kind: &'static str,
}

fn label(kind: &str) -> &'static str {
    if kind == kinds::COOLIFY { "Coolify" } else { "Dokploy" }
}

/// The panel's address, without a trailing slash (`https://panel.example.com`).
fn base(target: &TargetRecord) -> String {
    let host = target.host.clone().unwrap_or_default();
    let host = host.trim().trim_end_matches('/');
    if host.starts_with("http://") || host.starts_with("https://") { host.to_owned() } else { format!("https://{host}") }
}

impl Panel {
    fn request(&self, token: &str, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if self.kind == kinds::COOLIFY { request.bearer_auth(token) } else { request.header("x-api-key", token) }
    }

    async fn token(&self, target: &TargetRecord) -> Result<String, Failure> {
        super::token(secrets::account::panel(self.kind, &base(target)), label(self.kind)).await
    }

    /// Make the application once; its id.
    async fn ensure_app(&self, run: &mut Run, token: &str) -> Result<String, Failure> {
        if let Some(id) = run.target.remote_id.clone() {
            return Ok(id);
        }
        let http = client();
        let api = base(&run.target);
        let repo = format!("https://github.com/{}", run.target.repo.clone().unwrap_or_default());
        let branch = super::branch(&run.app.root).await;
        let build_pack = if run.app.dockerfile { "dockerfile" } else { "nixpacks" };
        let id = if self.kind == kinds::COOLIFY {
            let projects = send(self.request(token, http.get(format!("{api}/api/v1/projects")))).await.map_err(|error| failure(format!("Coolify did not list its projects: {error}."), "Check the panel's address and token."))?;
            let servers = send(self.request(token, http.get(format!("{api}/api/v1/servers")))).await.map_err(|error| failure(format!("Coolify did not list its servers: {error}."), "Check the panel's address and token."))?;
            let project = projects.pointer("/0/uuid").and_then(Value::as_str).ok_or_else(|| failure("Coolify has no project yet.", "Make a project in the Coolify panel once, then publish again."))?;
            let server = servers.pointer("/0/uuid").and_then(Value::as_str).ok_or_else(|| failure("Coolify has no server yet.", "Add a server in the Coolify panel once, then publish again."))?;
            let made = send(self.request(token, http.post(format!("{api}/api/v1/applications/public"))).json(&json!({
                "project_uuid": project, "server_uuid": server, "environment_name": "production",
                "git_repository": repo, "git_branch": branch, "build_pack": build_pack, "ports_exposes": "3000", "name": run.target.site,
            })))
            .await
            .map_err(|error| failure(format!("Coolify did not make the application: {error}."), "Check that the repository is public, then publish again."))?;
            made.get("uuid").and_then(Value::as_str).unwrap_or_default().to_owned()
        } else {
            let projects = send(self.request(token, http.get(format!("{api}/api/project.all")))).await.map_err(|error| failure(format!("Dokploy did not list its projects: {error}."), "Check the panel's address and token."))?;
            let environment = projects.pointer("/0/environments/0/environmentId").and_then(Value::as_str).map(str::to_owned);
            let project = projects.pointer("/0/projectId").and_then(Value::as_str).map(str::to_owned);
            if environment.is_none() && project.is_none() {
                return Err(failure("Dokploy has no project yet.", "Make a project in the Dokploy panel once, then publish again."));
            }
            let made = send(self.request(token, http.post(format!("{api}/api/application.create"))).json(&json!({
                "name": run.target.site, "appName": run.target.site, "environmentId": environment, "projectId": project,
            })))
            .await
            .map_err(|error| failure(format!("Dokploy did not make the application: {error}."), "Publish again."))?;
            let id = made.get("applicationId").and_then(Value::as_str).unwrap_or_default().to_owned();
            send(self.request(token, http.post(format!("{api}/api/application.saveGitProdiver"))).json(&json!({ "applicationId": id, "customGitUrl": repo, "customGitBranch": branch, "customGitBuildPath": "/" })))
                .await
                .map_err(|error| failure(format!("Dokploy did not take the repository: {error}."), "Publish again."))?;
            send(self.request(token, http.post(format!("{api}/api/application.saveBuildType"))).json(&json!({ "applicationId": id, "buildType": build_pack })))
                .await
                .map_err(|error| failure(format!("Dokploy did not take the build type: {error}."), "Publish again."))?;
            id
        };
        if id.is_empty() {
            return Err(failure(format!("{} made no application.", label(self.kind)), "Publish again."));
        }
        run.target.remote_id = Some(id.clone());
        let _ = run.core.store.put_target(&run.target).await;
        Ok(id)
    }

    /// Start a deploy and follow it.
    async fn deploy(&self, run: &Run, work: &mut Work, token: &str, app: &str) -> Result<String, Failure> {
        let http = client();
        let api = base(&run.target);
        if self.kind == kinds::COOLIFY {
            let started = send(self.request(token, http.get(format!("{api}/api/v1/deploy?uuid={app}&force=false")))).await.map_err(|error| failure(format!("Coolify did not start the deploy: {error}."), "Publish again."))?;
            let deployment = started.pointer("/deployments/0/deployment_uuid").and_then(Value::as_str).unwrap_or_default().to_owned();
            for _ in 0..720 {
                tokio::time::sleep(Duration::from_secs(5)).await;
                let Ok(state) = send(self.request(token, http.get(format!("{api}/api/v1/deployments/{deployment}")))).await else { continue };
                let status = state.get("status").and_then(Value::as_str).unwrap_or_default().to_owned();
                work.line("upload", &format!("Coolify: {status}"));
                match status.as_str() {
                    "finished" => break,
                    "failed" | "cancelled-by-user" | "error" => return Err(failure(format!("Coolify's deploy ended as {status}."), "Open the deploy's logs in the Coolify panel; press Fix this with what they say.")),
                    _ => {}
                }
            }
            let details = send(self.request(token, http.get(format!("{api}/api/v1/applications/{app}")))).await.unwrap_or(Value::Null);
            Ok(details.get("fqdn").and_then(Value::as_str).and_then(|fqdn| fqdn.split(',').next()).unwrap_or_default().to_owned())
        } else {
            send(self.request(token, http.post(format!("{api}/api/application.deploy"))).json(&json!({ "applicationId": app }))).await.map_err(|error| failure(format!("Dokploy did not start the deploy: {error}."), "Publish again."))?;
            work.line("upload", "Dokploy builds and starts it; its progress is in the panel.");
            let details = send(self.request(token, http.get(format!("{api}/api/application.one?applicationId={app}")))).await.unwrap_or(Value::Null);
            Ok(details.pointer("/domains/0/host").and_then(Value::as_str).map(|host| format!("https://{host}")).unwrap_or_default())
        }
    }
}

impl Adapter for Panel {
    fn kind(&self) -> &'static str {
        self.kind
    }

    fn prepare<'a>(&'a self, _core: &'a Arc<Core>, app: &'a App, target: &'a mut TargetRecord, add: &'a TargetAddParams) -> BoxFuture<'a, Result<(), RpcError>> {
        Box::pin(async move {
            if let Some(host) = add.host.as_deref().map(str::trim).filter(|host| !host.is_empty()) {
                target.host = Some(host.to_owned());
            }
            let Some(_) = target.host.clone() else {
                target.ready = false;
                target.note = Some(format!("Type your {} panel's address.", label(self.kind)));
                return Ok(());
            };
            let api = base(target);
            target.label = format!("{} {}", label(self.kind), api.trim_start_matches("https://").trim_start_matches("http://"));
            let account = secrets::account::panel(self.kind, &api);
            if let Some(token) = add.token.as_deref().map(str::trim).filter(|token| !token.is_empty()) {
                secrets::set_async(account.clone(), token.to_owned()).await.map_err(|error| RpcError::new(codes::UNAVAILABLE, error))?;
            }
            let Some(token) = secrets::get_async(account).await.map_err(|error| RpcError::new(codes::UNAVAILABLE, error))?.filter(|token| !token.is_empty()) else {
                target.ready = false;
                target.note = Some("Paste the panel's token once; it is kept in the Keychain.".to_owned());
                return Ok(());
            };
            let probe = if self.kind == kinds::COOLIFY { format!("{api}/api/v1/projects") } else { format!("{api}/api/project.all") };
            if let Err(error) = send(self.request(&token, client().get(probe))).await {
                target.ready = false;
                target.note = Some(format!("The panel did not accept the token: {error}."));
                return Ok(());
            }
            target.repo = super::github_repo(&app.root).await;
            target.ready = target.repo.is_some();
            target.note = (!target.ready).then(|| "The panel builds from GitHub: put this project on GitHub from the Git section first.".to_owned());
            Ok(())
        })
    }

    fn steps(&self, _app: &App) -> Vec<(&'static str, &'static str)> {
        vec![("push", "Sending the code to GitHub"), ("service", "Making the app in the panel"), ("upload", "Building and starting it")]
    }

    fn publish<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<Outcome, Failure>> {
        Box::pin(async move {
            let token = self.token(&run.target).await?;
            push(&run.core, &run.app.root, work, "push").await?;
            work.start("service", Some(format!("Make the app {} in the panel, from GitHub, once", run.target.site)));
            let app = match self.ensure_app(run, &token).await {
                Ok(app) => app,
                Err(f) => {
                    work.fail_step("service", &f.text);
                    return Err(f);
                }
            };
            work.done("service", None);
            work.start("upload", Some(format!("The panel builds and starts {}", run.target.site)));
            let url = match self.deploy(run, work, &token, &app).await {
                Ok(url) => url,
                Err(f) => {
                    work.fail_step("upload", &f.text);
                    return Err(f);
                }
            };
            work.done("upload", url.is_empty().then_some("No address yet: give the app a domain in the panel."));
            Ok(Outcome { url, image: None, job_id: None })
        })
    }

    fn rollback<'a>(&'a self, _run: &'a mut Run, _to: &'a DeploymentRecord, _work: &'a mut Work) -> BoxFuture<'a, Result<Outcome, Failure>> {
        Box::pin(async move { Err(failure(format!("{} keeps its own earlier versions.", label(self.kind)), "Redeploy the one you want from the panel.")) })
    }

    fn unpublish<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<(), Failure>> {
        Box::pin(async move {
            let token = self.token(&run.target).await?;
            let app = run.target.remote_id.clone().unwrap_or_default();
            let api = base(&run.target);
            work.start("stop", Some(format!("Stop the app {} in the panel", run.target.site)));
            let request = if self.kind == kinds::COOLIFY {
                self.request(&token, client().get(format!("{api}/api/v1/applications/{app}/stop")))
            } else {
                self.request(&token, client().post(format!("{api}/api/application.stop"))).json(&json!({ "applicationId": app }))
            };
            send(request).await.map_err(|error| failure(format!("The panel did not stop the app: {error}."), "Stop it in the panel."))?;
            work.done("stop", None);
            Ok(())
        })
    }

    fn domain<'a>(&'a self, _run: &'a mut Run, _domain: &'a str) -> BoxFuture<'a, Result<Vec<DnsRecord>, RpcError>> {
        Box::pin(async move { Err(RpcError::invalid_params(format!("Add the domain in the {} panel; it shows the record to add.", label(self.kind)))) })
    }
}
