//! The plugin's state and its method dispatch, and the flows every target shares: the check, the
//! static build, the records, the live check.
//!
//! One task, the manager, holds the jobs of this run of the plugin (a publish, a roll back, an
//! unpublish, a change of access) and which target has one running: asks come through one
//! channel, in order. No lock. The graph holds the records (`store.rs`).

use crate::access;
use crate::check;
use crate::domains;
use crate::graph::Graph;
use crate::hosts::{self, Host};
use crate::jobs::{Work, run_job};
use crate::phone::{self, PhoneMsg};
use crate::project::{self, App};
use crate::store::{DeploymentRecord, DomainRecord, InviteRecord, Store, TargetRecord, deployment_key, domain_key};
use crate::targets::{self, Adapter, Run, failure};
use cc_protocol::contracts::now_ms;
use cc_protocol::contracts::publish::{
    AccessSetParams, AccessSetResult, Changed, CheckResult, CheckRunParams, Deployment, DeploymentParams, DomainAddParams, DomainAddResult, DomainCheckResult, DomainInfo, DomainParams,
    DomainSetupParams, Failure, Finding, InviteInfo, InviteRevokeParams, JobGetParams, ListParams, ListResult, PhoneParams, PublishJob, RunParams, TargetAddParams, TargetAddResult,
    TargetInfo, TargetRemoveParams, TargetsListParams, TargetsListResult, access as modes, job_state, kinds, methods, needs, severity, shapes, status, topics,
};
use cc_protocol::{BoxFuture, PluginEnv, RpcError, codes, parse_params, to_value};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};

/// The methods a command in the model's shells may call (`cx publish ...`): seeing where the
/// project can go and what is live, and the check. Publishing, rolling back, unpublishing,
/// access, domains and the phone link stay with the person.
pub const COMMANDS: &[&str] = &[methods::TARGETS_LIST, methods::CHECK_RUN, methods::LIST, methods::JOB_GET];

pub const PROVIDES: &[&str] = &[
    methods::TARGETS_LIST,
    methods::TARGET_ADD,
    methods::TARGET_REMOVE,
    methods::CHECK_RUN,
    methods::RUN,
    methods::JOB_GET,
    methods::LIST,
    methods::ROLLBACK_RUN,
    methods::UNPUBLISH_RUN,
    methods::ACCESS_SET,
    methods::INVITE_REVOKE,
    methods::DOMAIN_ADD,
    methods::DOMAIN_CHECK_RUN,
    methods::DOMAIN_SETUP_RUN,
    methods::PHONE,
    methods::PHONE_STOP,
    methods::SKILLS,
    methods::SKILL,
    // Served when this computer is a server node: its members' publishes (`targets/node.rs`).
    crate::targets::node::LIST,
    crate::targets::node::DEPLOY_RUN,
    crate::targets::node::ROLLBACK_RUN,
    crate::targets::node::REMOVE_RUN,
];

/// Built static sites kept per site for Roll back (bytes under `<home>/publish/builds`).
const BUILDS_KEPT: u32 = 5;
/// Jobs held after they end (the newest).
const JOBS_HELD: usize = 200;

/// What the manager is asked.
pub enum Msg {
    /// A job as it is now (from its `Work`).
    Job(Box<PublishJob>),
    JobGet { job_id: String, reply: oneshot::Sender<Option<PublishJob>> },
    /// Claim a target for one job; false when one runs there.
    Claim { target_id: String, reply: oneshot::Sender<bool> },
    Release { target_id: String },
}

pub struct Core {
    pub env: PluginEnv,
    pub frame: crate::frame::Frame,
    pub graph: Arc<Graph>,
    pub store: Store,
    tx: mpsc::UnboundedSender<Msg>,
    phone: mpsc::UnboundedSender<PhoneMsg>,
}

impl Core {
    pub fn new(env: PluginEnv, frame: crate::frame::Frame) -> Arc<Self> {
        let graph = Arc::new(Graph::new(frame.clone()));
        let (tx, rx) = mpsc::unbounded_channel();
        let core = Arc::new(Self { env, frame, store: Store::new(graph.clone()), graph, tx, phone: phone::start() });
        tokio::spawn(manage(rx));
        core
    }

    pub fn tell(&self, msg: Msg) {
        // The manager lives as long as the process.
        let _ = self.tx.send(msg);
    }

    async fn ask<T>(&self, make: impl FnOnce(oneshot::Sender<T>) -> Msg) -> Result<T, RpcError> {
        let (reply, answer) = oneshot::channel();
        self.tx.send(make(reply)).map_err(|_| RpcError::internal("publish: the manager is gone"))?;
        answer.await.map_err(|_| RpcError::internal("publish: the manager did not answer"))
    }

    fn changed(&self, project_id: &str, what: &str, deployment_id: Option<&str>) {
        let change = Changed { project_id: project_id.to_owned(), what: what.to_owned(), deployment_id: deployment_id.map(str::to_owned), ..Changed::default() };
        if let Ok(value) = to_value(&change) {
            self.frame.publish(topics::CHANGED, value);
        }
    }

    pub fn dispatch(self: &Arc<Self>, method: &str, params: Value) -> BoxFuture<'static, Result<Value, RpcError>> {
        let core = self.clone();
        let method = method.to_owned();
        Box::pin(async move { core.serve(&method, params).await })
    }

    async fn serve(self: &Arc<Self>, method: &str, params: Value) -> Result<Value, RpcError> {
        match method {
            methods::TARGETS_LIST => to_value(&self.targets_list(parse_params(params)?).await?),
            methods::TARGET_ADD => to_value(&self.target_add(parse_params(params)?).await?),
            methods::TARGET_REMOVE => {
                let p: TargetRemoveParams = parse_params(params)?;
                let target = self.target(&p.target_id).await?;
                self.store.retire_target(&p.target_id).await?;
                self.changed(&target.project_id, "targets", None);
                Ok(json!({}))
            }
            methods::CHECK_RUN => to_value(&self.check_run(parse_params(params)?).await?),
            methods::RUN => to_value(&self.publish(parse_params(params)?).await?),
            methods::JOB_GET => {
                let p: JobGetParams = parse_params(params)?;
                let id = p.job_id.clone();
                let job = self.ask(|reply| Msg::JobGet { job_id: id, reply }).await?;
                to_value(&job.ok_or_else(|| RpcError::not_found(format!("no publish job `{}` in this run of the app; read what is live with publish.list", p.job_id)))?)
            }
            methods::LIST => to_value(&self.list(parse_params(params)?).await?),
            methods::ROLLBACK_RUN => to_value(&self.rollback(parse_params(params)?).await?),
            methods::UNPUBLISH_RUN => to_value(&self.unpublish(parse_params(params)?).await?),
            methods::ACCESS_SET => to_value(&self.access_set(parse_params(params)?).await?),
            methods::INVITE_REVOKE => {
                self.invite_revoke(parse_params(params)?).await?;
                Ok(json!({}))
            }
            methods::DOMAIN_ADD => to_value(&self.domain_add(parse_params(params)?).await?),
            methods::DOMAIN_CHECK_RUN => {
                let p: DomainParams = parse_params(params)?;
                to_value(&self.domain_check(&p.domain_id).await?)
            }
            methods::DOMAIN_SETUP_RUN => to_value(&self.domain_setup(parse_params(params)?).await?),
            methods::PHONE => to_value(&self.phone(parse_params(params)?).await?),
            methods::PHONE_STOP => {
                let p: PhoneParams = parse_params(params)?;
                let _ = self.phone.send(PhoneMsg::Stop { project_id: p.project_id.clone() });
                self.changed(&p.project_id, "phone", None);
                Ok(json!({}))
            }
            methods::SKILLS => to_value(&crate::skills::describe(&self.env)?),
            methods::SKILL => to_value(&crate::skills::skill(&self.env, parse_params(params)?)?),
            other if crate::targets::node::METHODS.contains(&other) => crate::targets::node::serve(self, other, params).await,
            other => Err(RpcError::unknown_method(other)),
        }
    }

    // ---- reads ----

    async fn target(&self, target_id: &str) -> Result<TargetRecord, RpcError> {
        self.store.target(target_id).await?.ok_or_else(|| RpcError::not_found(format!("no publish target `{target_id}`; list them with publish.targets.list")))
    }

    async fn deployment(&self, deployment_id: &str) -> Result<DeploymentRecord, RpcError> {
        self.store.deployment(deployment_id).await?.ok_or_else(|| RpcError::not_found(format!("no deployment `{deployment_id}`; list them with publish.list")))
    }

    fn host(&self, kind: &str) -> Host {
        hosts::find(&self.env, kind).unwrap_or_else(|| Host { kind: kind.to_owned(), label: kind.to_owned(), ..Host::default() })
    }

    /// Whether a host fits what the app is.
    fn fits(app: &App, host: &Host) -> bool {
        if app.shape.from == "template" && !app.shape.hosts.is_empty() {
            return host.fits.iter().any(|fit| app.shape.hosts.contains(fit));
        }
        app.shape.kind == shapes::UNKNOWN || host.takes.contains(&app.shape.kind)
    }

    fn info(host: &Host, target: Option<&TargetRecord>) -> TargetInfo {
        let needs = match target {
            Some(target) if target.ready => None,
            Some(target) if target.kind == kinds::SERVER => crate::targets::server::needs_of(target).map(str::to_owned),
            Some(target) if target.kind == kinds::MESH_NODE => crate::targets::node::needs_of(target).map(str::to_owned),
            Some(target) if target.kind == targets::QUICK_LINK => crate::targets::quick::needs_of(target).map(str::to_owned),
            Some(_) if host.kind == kinds::GATEWAY => Some(needs::NOTHING.to_owned()),
            _ => Some(match host.needs.as_str() {
                "server" => needs::SERVER,
                "nothing" => needs::NOTHING,
                "cli" => needs::CLI,
                _ => needs::TOKEN,
            }
            .to_owned()),
        };
        TargetInfo {
            target_id: target.map(|t| t.key.clone()),
            kind: host.kind.clone(),
            label: target.map(|t| t.label.clone()).filter(|label| !label.is_empty()).unwrap_or_else(|| host.label.clone()),
            line: host.line.clone(),
            ready: target.is_some_and(|t| t.ready),
            needs,
            note: target.and_then(|t| t.note.clone()),
            consent: target.and_then(|t| t.consent.clone()),
            // A server on the mesh: where its install files are ("Add a server").
            token_page: if host.kind == kinds::MESH_NODE {
                Some(format!("https://github.com/agentbusiness/CortexCode/releases/download/node-v{}", host.version.trim())).filter(|_| !host.version.trim().is_empty())
            } else {
                Some(host.token_page.clone()).filter(|page| !page.is_empty())
            },
            token_hint: Some(host.token_hint.clone()).filter(|hint| !hint.is_empty()),
            takes: host.takes.clone(),
            // A quick link lets invited people through only with cloudflared's flag for it, once
            // that flag is confirmed in the hosts' data.
            access: if host.kind == targets::QUICK_LINK && !host.invite_flag.trim().is_empty() && !host.access.iter().any(|mode| mode == modes::INVITED) {
                host.access.iter().cloned().chain(std::iter::once(modes::INVITED.to_owned())).collect()
            } else {
                host.access.clone()
            },
            can_rollback: host.rollback,
            can_domain: host.domain,
        }
    }

    async fn targets_list(&self, p: TargetsListParams) -> Result<TargetsListResult, RpcError> {
        let app = project::read(self, &p.project_id).await?;
        let known = hosts::load(&self.env).map_err(|error| RpcError::new(codes::UNAVAILABLE, format!("publish: {error}")))?;
        let added = self.store.targets(&p.project_id).await?;
        let deployments = self.store.deployments(&p.project_id).await.unwrap_or_default();
        let last_used = |key: &str| deployments.iter().filter(|d| d.target_key == key).map(|d| d.made_ms).max().unwrap_or(0);
        let mut mine: Vec<&TargetRecord> = added.iter().collect();
        mine.sort_by(|a, b| last_used(&b.key).cmp(&last_used(&a.key)).then(b.added_ms.cmp(&a.added_ms)));
        let mut targets: Vec<TargetInfo> = mine.iter().map(|target| Self::info(&self.host(&target.kind), Some(*target))).collect();
        for host in known.iter().filter(|host| targets::OFFERED.contains(&host.kind.as_str()) && Self::fits(&app, host)) {
            if added.iter().any(|t| t.kind == host.kind && t.kind != kinds::SERVER && t.kind != kinds::MESH_NODE) || (host.kind == kinds::SERVER && added.iter().any(|t| t.kind == kinds::SERVER)) {
                continue;
            }
            // A server on the mesh: one place per member that can run a site, not added yet;
            // none: the place itself, which asks to add a server.
            if host.kind == kinds::MESH_NODE {
                let members = crate::targets::node::members(self).await;
                let fresh: Vec<&(String, String)> = members.iter().filter(|(node, _)| !added.iter().any(|t| t.kind == kinds::MESH_NODE && t.host.as_deref() == Some(node.as_str()))).collect();
                if members.is_empty() {
                    let mut info = Self::info(host, None);
                    info.note = Some("Add a server to your mesh first: it takes one command on the server.".to_owned());
                    targets.push(info);
                }
                for (_, name) in fresh {
                    let mut info = Self::info(host, None);
                    info.label = format!("My own server {name}");
                    info.needs = Some(needs::NOTHING.to_owned());
                    targets.push(info);
                }
                continue;
            }
            let mut info = Self::info(host, None);
            // A kind whose account token is kept already needs nothing more.
            if host.needs == "token" && crate::secrets::get_async(crate::secrets::account::token(&host.kind)).await.ok().flatten().is_some_and(|token| !token.is_empty()) {
                info.needs = Some(needs::NOTHING.to_owned());
            }
            targets.push(info);
        }
        Ok(TargetsListResult { app: app.shape, targets })
    }

    async fn target_add(self: &Arc<Self>, p: TargetAddParams) -> Result<TargetAddResult, RpcError> {
        let adapter = targets::adapter(&p.kind).ok_or_else(|| RpcError::invalid_params(format!("`{}` is not a place CortexCode can publish to; kinds: {}", p.kind, targets::OFFERED.join(", "))))?;
        let app = project::read(self, &p.project_id).await?;
        let host = self.host(&p.kind);
        let key = if p.kind == kinds::SERVER {
            let raw = p.host.clone().unwrap_or_default();
            let name = raw.trim().trim_start_matches("ssh://").rsplit('@').next().unwrap_or("").trim_end_matches('/').to_ascii_lowercase();
            if name.is_empty() {
                return Err(RpcError::invalid_params("Type the server's address (its IP or name)."));
            }
            format!("{}/server/{name}", p.project_id)
        } else if p.kind == kinds::MESH_NODE {
            // The member, by its node id or its name as the list showed it.
            let given = p.host.clone().unwrap_or_default();
            let given = given.trim().trim_start_matches("My own server ").trim();
            let members = crate::targets::node::members(self).await;
            let node = members.iter().find(|(node, name)| node == given || name == given).or(if given.is_empty() && members.len() == 1 { members.first() } else { None }).map(|(node, _)| node.clone());
            let Some(node) = node else {
                return Err(RpcError::invalid_params("Add a server to your mesh first, then choose it here."));
            };
            format!("{}/mesh-node/{node}", p.project_id)
        } else {
            format!("{}/{}", p.project_id, p.kind)
        };
        let mut target = match self.store.target(&key).await? {
            Some(target) => target,
            None => TargetRecord {
                key: key.clone(),
                project_id: p.project_id.clone(),
                kind: p.kind.clone(),
                label: host.label.clone(),
                site: project::site_name(&p.project_id, &app.name),
                added_ms: now_ms(),
                ..TargetRecord::default()
            },
        };
        let mut add = p.clone();
        if p.kind == kinds::MESH_NODE {
            // The node id the key was made from.
            add.host = key.rsplit('/').next().map(str::to_owned);
        }
        adapter.prepare(self, &app, &mut target, &add).await?;
        self.store.put_target(&target).await?;
        self.changed(&p.project_id, "targets", None);
        Ok(TargetAddResult { target: Self::info(&host, Some(&target)) })
    }

    // ---- the check ----

    async fn check_run(&self, p: CheckRunParams) -> Result<CheckResult, RpcError> {
        let app = project::read(self, &p.project_id).await?;
        let mut output = app.shape.output.as_ref().map(|dir| app.root.join(dir));
        if p.build
            && app.is_static()
            && let Some(build) = app.shape.build.clone()
        {
            if let Err(failed) = run_job(self, &app.root, &build, &[], &mut |_: &str| {}).await {
                return Ok(CheckResult {
                    findings: vec![Finding { severity: severity::BLOCK.to_owned(), text: format!("The build failed. {}", failed.tail), path: None, line: None, fix: Some("Read the build's error, fix its cause in the code, then build again.".to_owned()), check: "build".to_owned() }],
                    blocked: true,
                    skipped: Vec::new(),
                });
            }
            output = project::output_dir(&app.root, app.framework.as_deref()).map(|dir| app.root.join(dir));
        }
        let output = output.filter(|dir| dir != &app.root);
        Ok(check::run(self, &app, output.as_deref()).await)
    }

    // ---- publishing ----

    /// A run's shared parts: the app, the site's key, access, revoked invitations, domains, what
    /// is live.
    async fn run_for(self: &Arc<Self>, target: &TargetRecord, version: u32, mode: &str) -> Result<Run, Failure> {
        let app = project::read(self, &target.project_id).await.map_err(|error| failure(format!("The project could not be read: {}.", error.message), "Open the project again, then publish."))?;
        let deployments = self.store.deployments_of(&target.key).await.unwrap_or_default();
        let live = deployments.iter().find(|d| d.status == status::LIVE).cloned();
        let signs = target.kind == kinds::SERVER || target.kind == kinds::MESH_NODE || target.kind == kinds::GATEWAY;
        let key = if signs { access::site_key(&target.site).await.map_err(|error| failure(format!("The site's key could not be kept: {error}."), "Allow CortexCode in the Keychain prompt, then try again."))? } else { String::new() };
        let password_hash = if mode == modes::PASSWORD { access::password_hash(&target.site, None).await.ok().flatten() } else { None };
        let now = now_ms();
        let revoked = self.store.invites(&target.key).await.unwrap_or_default().into_iter().filter(|invite| invite.revoked || invite.until_ms < now).map(|invite| invite.key).collect();
        let domains = self.store.domains(&target.key).await.unwrap_or_default().into_iter().map(|domain| domain.name).collect();
        // A server app gets the project's secrets as environment variables (names here; values
        // read from the Keychain when it starts).
        let secret_names = if (target.kind == kinds::SERVER || target.kind == kinds::MESH_NODE) && !app.is_static() {
            match self.frame.call("preview.secret.list", json!({ "project_id": target.project_id })).await {
                Ok(answer) => answer.get("names").and_then(Value::as_array).map(|names| names.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default(),
                Err(_) => Vec::new(),
            }
        } else {
            Vec::new()
        };
        Ok(Run {
            core: self.clone(),
            app,
            target: target.clone(),
            version,
            deployment_key: deployment_key(&target.key, version),
            access_mode: mode.to_owned(),
            password_hash,
            key,
            revoked,
            domains,
            output: None,
            live,
            secret_names,
        })
    }

    async fn claim(&self, target_id: &str) -> Result<(), RpcError> {
        let id = target_id.to_owned();
        if self.ask(|reply| Msg::Claim { target_id: id, reply }).await? {
            Ok(())
        } else {
            Err(RpcError::new(codes::UNAVAILABLE, "A publish to this place is already running; wait for it to end."))
        }
    }

    async fn publish(self: &Arc<Self>, p: RunParams) -> Result<PublishJob, RpcError> {
        let target = self.target(&p.target_id).await?;
        if target.project_id != p.project_id {
            return Err(RpcError::invalid_params(format!("`{}` is not a target of this project", p.target_id)));
        }
        if !target.ready {
            return Err(RpcError::invalid_params(target.note.clone().unwrap_or_else(|| "This place is not ready yet: add it again in Publish.".to_owned())));
        }
        let adapter = targets::adapter(&target.kind).ok_or_else(|| RpcError::invalid_params(format!("`{}` cannot be published to", target.kind)))?;
        let host = self.host(&target.kind);
        if let Some(access) = &p.access
            && !host.access.contains(&access.mode)
        {
            return Err(RpcError::invalid_params(format!("{} can only show the site to anyone. Publish on your own server to ask for a password or invite people.", host.label)));
        }
        let app = project::read(self, &p.project_id).await?;
        self.claim(&target.key).await?;
        let mut steps: Vec<(&str, &str)> = Vec::new();
        if app.is_static() {
            steps.push(("build", "Building the app"));
        }
        steps.push(("check", "Checking before it goes out"));
        steps.extend(adapter.steps(&app));
        steps.push(("verify", "Checking the live address"));
        let work = Work::new(self.clone(), "publish", &p.project_id, &target.key, &steps);
        let job = work.job.clone();
        let core = self.clone();
        tokio::spawn(async move {
            let key = target.key.clone();
            core.clone().publish_flow(work, adapter, target, app, p).await;
            core.tell(Msg::Release { target_id: key });
        });
        Ok(job)
    }

    async fn publish_flow(self: Arc<Self>, mut work: Work, adapter: Box<dyn Adapter>, target: TargetRecord, app: App, p: RunParams) {
        let deployments = self.store.deployments_of(&target.key).await.unwrap_or_default();
        let version = deployments.iter().map(|d| d.version).max().unwrap_or(0) + 1;
        let live = deployments.iter().find(|d| d.status == status::LIVE).cloned();
        let mode = p.access.as_ref().map(|a| a.mode.clone()).or_else(|| live.as_ref().map(|l| l.access_mode.clone())).unwrap_or_else(|| modes::ANYONE.to_owned());
        if mode == modes::MESH {
            return work.fail(failure("Showing the site only to your mesh is not ready yet.", "Choose anyone, a password or invited people."));
        }
        if mode == modes::PASSWORD {
            let given = p.access.as_ref().and_then(|a| a.password.clone());
            match access::password_hash(&target.site, given.as_deref()).await {
                Ok(Some(_)) => {}
                Ok(None) => return work.fail(failure("No password is set for this site.", "Type the password once, then publish again.")),
                Err(error) => return work.fail(failure(error, "Then publish again.")),
            }
        }

        // The build (a static site): the project's own command, the folder it writes kept.
        let mut kept: Option<PathBuf> = None;
        let mut check_output: Option<PathBuf> = None;
        if app.is_static() {
            let command = app.shape.build.clone();
            let suffix = adapter.build_suffix(&target, &app);
            match command {
                Some(command) => {
                    let line = match &suffix {
                        Some(suffix) => format!("{command} {suffix}"),
                        None => command,
                    };
                    work.start("build", Some(line.clone()));
                    if let Err(failed) = work.sh("build", &app.root, &line, &[]).await {
                        let tail = failed.tail.clone();
                        work.fail_step("build", &format!("{}\n{tail}", failed.text));
                        let finding = Finding { severity: severity::BLOCK.to_owned(), text: format!("The build failed:\n{tail}"), path: None, line: None, fix: Some("Find the cause of the build's error in the code and fix it, then build again.".to_owned()), check: "build".to_owned() };
                        return work.fail(Failure { text: "The build failed.".to_owned(), next: "Press Fix this: Cortex reads the build's error and fixes it.".to_owned(), findings: vec![finding] });
                    }
                }
                None => work.skip("build", "The site has nothing to build."),
            }
            let Some(dir) = project::output_dir(&app.root, app.framework.as_deref()) else {
                work.fail_step("build", "No index.html was written (looked in dist, build, out, public).");
                return work.fail(failure("The build wrote no page to publish.", "Say in the chat which folder the build writes, or press Fix this."));
            };
            let source = app.root.join(&dir);
            let folder = self.env.home.join("publish").join("builds").join(&target.site).join(format!("v{version}"));
            let copied = {
                let (source, folder) = (source.clone(), folder.clone());
                tokio::task::spawn_blocking(move || copy_tree(&source, &folder)).await.map_err(|error| error.to_string()).and_then(|result| result)
            };
            if let Err(error) = copied {
                work.fail_step("build", &error);
                return work.fail(failure(format!("The built site could not be kept: {error}."), "Check the free disk space, then publish again."));
            }
            prune_builds(&self.env.home.join("publish").join("builds").join(&target.site), version);
            if work.job.steps.iter().any(|s| s.id == "build" && s.state == job_state::RUNNING) {
                work.done("build", Some(format!("Built into {dir}").as_str()));
            }
            kept = Some(folder);
            check_output = Some(source).filter(|dir| dir != &app.root);
        }

        // The check.
        work.start("check", Some("Secrets, settings that reach the browser, known-vulnerable dependencies, exposed files, data rules".to_owned()));
        let result = check::run(&self, &app, check_output.as_deref()).await;
        let warnings: Vec<Finding> = result.findings.iter().filter(|f| f.severity != severity::BLOCK).cloned().collect();
        if result.blocked {
            let blocking: Vec<Finding> = result.findings.into_iter().filter(|f| f.severity == severity::BLOCK).collect();
            let count = blocking.len();
            work.fail_step("check", &format!("{count} thing{} must be fixed first.", if count == 1 { "" } else { "s" }));
            return work.fail(Failure {
                text: format!("{count} thing{} must be fixed before this goes out.", if count == 1 { "" } else { "s" }),
                next: "Press Fix this: Cortex fixes it, then publish again.".to_owned(),
                findings: blocking,
            });
        }
        let said = if warnings.is_empty() { "Nothing found.".to_owned() } else { format!("{} thing{} worth knowing.", warnings.len(), if warnings.len() == 1 { "" } else { "s" }) };
        work.done("check", Some(said.as_str()));

        // An invitation asked with the publish.
        let mut run = match self.run_for(&target, version, &mode).await {
            Ok(run) => run,
            Err(f) => return work.fail(f),
        };
        run.output = kept.clone();
        let mut record = DeploymentRecord {
            key: run.deployment_key.clone(),
            project_id: target.project_id.clone(),
            target_key: target.key.clone(),
            kind: target.kind.clone(),
            site: target.site.clone(),
            version,
            url: String::new(),
            access_mode: mode.clone(),
            status: status::PUBLISHING.to_owned(),
            image: None,
            host: if target.kind == kinds::SERVER { target.host.clone() } else { None },
            build: kept.as_ref().map(|dir| dir.to_string_lossy().into_owned()),
            job_id: None,
            warnings: Vec::new(),
            made_ms: now_ms(),
        };
        if let Err(error) = self.store.put_deployment(&record).await {
            return work.fail(failure(format!("The publish could not be recorded: {}.", error.message), "Try again in a moment."));
        }
        work.set_deployment(&record.key);
        self.changed(&target.project_id, "deployments", Some(&record.key));

        let outcome = match adapter.publish(&mut run, &mut work).await {
            Ok(outcome) => outcome,
            Err(f) => {
                let _ = self.store.set_status(&record, status::FAILED).await;
                self.changed(&target.project_id, "deployments", Some(&record.key));
                return work.fail(f);
            }
        };

        // Live: the records follow.
        record.url = outcome.url.clone();
        record.image = outcome.image.clone();
        record.job_id = outcome.job_id.clone();
        record.status = status::LIVE.to_owned();
        if let Some(live) = &run.live {
            let _ = self.store.set_status(live, status::PREVIOUS).await;
        }
        let _ = self.store.put_deployment(&record).await;
        let mut link = None;
        if let Some(invite) = p.access.as_ref().and_then(|a| a.invite.clone()) {
            link = self.make_invite(&run, &record, &invite.name, invite.until_ms).await.ok().map(|(link, _)| link);
        }

        // The live address, read as a visitor's browser does.
        work.start("verify", Some(format!("Read {} and its security settings", outcome.url)));
        let mut after = if outcome.url.is_empty() { Vec::new() } else { check::headers(&outcome.url).await };
        record.warnings = after.iter().map(|f| f.text.clone()).collect();
        let _ = self.store.put_deployment(&record).await;
        let verified = if after.is_empty() { "All well.".to_owned() } else { format!("{} thing{} worth knowing.", after.len(), if after.len() == 1 { "" } else { "s" }) };
        work.done("verify", Some(verified.as_str()));
        self.changed(&target.project_id, "deployments", Some(&record.key));
        let mut all = warnings;
        all.append(&mut after);
        let text = match (&link, outcome.url.is_empty()) {
            (_, true) => format!("Version {version} is live; the host gave no address yet."),
            (Some(link), false) => format!("Version {version} is live at {}. Invitation link: {link}", outcome.url),
            (None, false) => format!("Version {version} is live at {}.", outcome.url),
        };
        work.finish(Some(outcome.url).filter(|url| !url.is_empty()), &text, all);
    }

    async fn rollback(self: &Arc<Self>, p: DeploymentParams) -> Result<PublishJob, RpcError> {
        let to = self.deployment(&p.deployment_id).await?;
        if to.status == status::LIVE {
            return Err(RpcError::invalid_params("That version is the live one already."));
        }
        let target = self.target(&to.target_key).await?;
        let adapter = targets::adapter(&target.kind).ok_or_else(|| RpcError::invalid_params("this place cannot roll back"))?;
        self.claim(&target.key).await?;
        let steps = if target.kind == kinds::SERVER || target.kind == kinds::RENDER || target.kind == kinds::MESH_NODE {
            vec![("start", "Starting that version again"), ("switch", "Switching to it")]
        } else {
            vec![("upload", "Sending that version again"), ("switch", "Making it live")]
        };
        let mut work = Work::new(self.clone(), "rollback", &target.project_id, &target.key, &steps);
        work.set_deployment(&to.key);
        let job = work.job.clone();
        let core = self.clone();
        tokio::spawn(async move {
            let key = target.key.clone();
            let mode = to.access_mode.clone();
            match core.run_for(&target, to.version, &mode).await {
                Ok(mut run) => match adapter.rollback(&mut run, &to, &mut work).await {
                    Ok(outcome) => {
                        if let Some(live) = &run.live {
                            let _ = core.store.set_status(live, status::PREVIOUS).await;
                        }
                        let mut back = to.clone();
                        back.status = status::LIVE.to_owned();
                        if !outcome.url.is_empty() {
                            back.url = outcome.url.clone();
                        }
                        let _ = core.store.put_deployment(&back).await;
                        core.changed(&target.project_id, "deployments", Some(&to.key));
                        work.finish(Some(back.url.clone()), &format!("Version {} is live again at {}.", to.version, back.url), Vec::new());
                    }
                    Err(f) => work.fail(f),
                },
                Err(f) => work.fail(f),
            }
            core.tell(Msg::Release { target_id: key });
        });
        Ok(job)
    }

    async fn unpublish(self: &Arc<Self>, p: DeploymentParams) -> Result<PublishJob, RpcError> {
        let deployment = self.deployment(&p.deployment_id).await?;
        let target = self.target(&deployment.target_key).await?;
        let adapter = targets::adapter(&target.kind).ok_or_else(|| RpcError::invalid_params("this place cannot be unpublished from here"))?;
        self.claim(&target.key).await?;
        let steps = if target.kind == kinds::SERVER {
            vec![("switch", "Taking the site out of the server's web server"), ("stop", "Stopping it")]
        } else {
            vec![("stop", "Taking the site off line")]
        };
        let work = Work::new(self.clone(), "unpublish", &target.project_id, &target.key, &steps);
        let job = work.job.clone();
        let core = self.clone();
        tokio::spawn(async move {
            let mut work = work;
            work.set_deployment(&deployment.key);
            let key = target.key.clone();
            match core.run_for(&target, deployment.version, &deployment.access_mode).await {
                Ok(mut run) => {
                    // The site leaves the records first, so the server's Caddyfile is written without it.
                    let live: Vec<DeploymentRecord> = core.store.deployments_of(&target.key).await.unwrap_or_default().into_iter().filter(|d| d.status == status::LIVE).collect();
                    for d in &live {
                        let _ = core.store.set_status(d, status::UNPUBLISHED).await;
                    }
                    match adapter.unpublish(&mut run, &mut work).await {
                        Ok(()) => {
                            core.changed(&target.project_id, "deployments", Some(&deployment.key));
                            work.finish(None, "The site is off line. Publish again to bring it back.", Vec::new());
                        }
                        Err(f) => {
                            for d in &live {
                                let _ = core.store.set_status(d, status::LIVE).await;
                            }
                            work.fail(f);
                        }
                    }
                }
                Err(f) => work.fail(f),
            }
            core.tell(Msg::Release { target_id: key });
        });
        Ok(job)
    }

    async fn list(&self, p: ListParams) -> Result<ListResult, RpcError> {
        let mut records = self.store.deployments(&p.project_id).await?;
        // A quick link lives while its tunnel's job runs: one whose job ended is off line.
        for d in records.iter_mut().filter(|d| d.kind == targets::QUICK_LINK && d.status == status::LIVE) {
            let running = match &d.job_id {
                Some(job) => crate::targets::quick::job_running(self, job).await,
                None => false,
            };
            if !running {
                let _ = self.store.set_status(d, status::UNPUBLISHED).await;
                d.status = status::UNPUBLISHED.to_owned();
            }
        }
        let targets = self.store.targets(&p.project_id).await.unwrap_or_default();
        let mut out = Vec::new();
        let mut extras: HashMap<String, (Vec<InviteInfo>, Vec<DomainInfo>)> = HashMap::new();
        for d in &records {
            let target = targets.iter().find(|t| t.key == d.target_key);
            let host = self.host(&d.kind);
            let live_version = records.iter().filter(|r| r.target_key == d.target_key && r.status == status::LIVE).map(|r| r.version).max();
            let can_rollback = host.rollback
                && d.status == status::PREVIOUS
                && match d.kind.as_str() {
                    kinds::SERVER | kinds::MESH_NODE => live_version.is_none_or(|live| d.version + crate::targets::server::KEPT > live),
                    kinds::RENDER => d.image.is_some(),
                    _ => d.build.as_deref().is_some_and(|dir| Path::new(dir).is_dir()),
                };
            let (invites, domains) = if d.status == status::LIVE {
                if !extras.contains_key(&d.target_key) {
                    let invites = self.store.invites(&d.target_key).await.unwrap_or_default().into_iter().map(|i| InviteInfo { invite_id: i.key, name: i.name, until_ms: i.until_ms, revoked: i.revoked }).collect();
                    let domains = self.store.domains(&d.target_key).await.unwrap_or_default().into_iter().map(|dm| DomainInfo { domain_id: dm.key, name: dm.name, verified: dm.verified, records: dm.records }).collect();
                    extras.insert(d.target_key.clone(), (invites, domains));
                }
                extras.get(&d.target_key).cloned().unwrap_or_default()
            } else {
                (Vec::new(), Vec::new())
            };
            out.push(Deployment {
                deployment_id: d.key.clone(),
                project_id: d.project_id.clone(),
                target_id: d.target_key.clone(),
                target_kind: d.kind.clone(),
                target_label: target.map(|t| t.label.clone()).unwrap_or_else(|| host.label.clone()),
                version: d.version,
                url: d.url.clone(),
                access_mode: d.access_mode.clone(),
                status: d.status.clone(),
                image: d.image.clone(),
                made_ms: d.made_ms,
                invites,
                domains,
                warnings: d.warnings.clone(),
                can_rollback,
            });
        }
        Ok(ListResult { deployments: out })
    }

    // ---- who may see it ----

    async fn make_invite(&self, run: &Run, live: &DeploymentRecord, name: &str, until_ms: Option<u64>) -> Result<(String, String), RpcError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(RpcError::invalid_params("Say who the invitation is for."));
        }
        let until_ms = until_ms.unwrap_or_else(|| now_ms() + access::INVITE_DAYS * 86_400_000);
        let id = uuid::Uuid::new_v4().simple().to_string();
        let invite = InviteRecord {
            key: id.clone(),
            project_id: live.project_id.clone(),
            target_key: live.target_key.clone(),
            deployment_key: live.key.clone(),
            name: name.to_owned(),
            until_ms,
            revoked: false,
            made_ms: now_ms(),
        };
        self.store.put_invite(&invite).await?;
        let link = access::invite_link(&live.url, &access::invite_token(&run.key, &id, until_ms));
        Ok((link, id))
    }

    /// Apply the site's access on its target now, as a small job (its steps show in the card).
    async fn apply(self: &Arc<Self>, target: &TargetRecord, live: &DeploymentRecord, mode: &str) -> Result<Run, RpcError> {
        let adapter = targets::adapter(&target.kind).ok_or_else(|| RpcError::invalid_params("this place cannot change who may see it"))?;
        let mut run = self.run_for(target, live.version, mode).await.map_err(|f| RpcError::new(codes::UNAVAILABLE, format!("{} {}", f.text, f.next)))?;
        self.claim(&target.key).await?;
        let mut work = Work::new(self.clone(), "access", &target.project_id, &target.key, &[("access", "Changing who may see it")]);
        work.set_deployment(&live.key);
        let result = adapter.apply_access(&mut run, &mut work).await;
        self.tell(Msg::Release { target_id: target.key.clone() });
        match result {
            Ok(()) => {
                work.finish(Some(live.url.clone()), "Done.", Vec::new());
                Ok(run)
            }
            Err(f) => {
                let message = format!("{} {}", f.text, f.next);
                work.fail(f);
                Err(RpcError::new(codes::UNAVAILABLE, message))
            }
        }
    }

    async fn access_set(self: &Arc<Self>, p: AccessSetParams) -> Result<AccessSetResult, RpcError> {
        let deployment = self.deployment(&p.deployment_id).await?;
        let live = self.store.deployments_of(&deployment.target_key).await?.into_iter().find(|d| d.status == status::LIVE).ok_or_else(|| RpcError::invalid_params("The site is not live. Publish it first."))?;
        let target = self.target(&live.target_key).await?;
        let host = self.host(&target.kind);
        let mode = p.access.mode.clone();
        if !modes::ALL.contains(&mode.as_str()) {
            return Err(RpcError::invalid_params(format!("`{mode}`: choose anyone, password, invited or mesh")));
        }
        if mode == modes::MESH {
            return Err(RpcError::invalid_params("Showing the site only to your mesh is not ready yet. Choose a password or invite people."));
        }
        if !host.access.contains(&mode) {
            return Err(RpcError::invalid_params(format!("{} can only show the site to anyone. Publish on your own server to ask for a password or invite people.", host.label)));
        }
        if mode == modes::PASSWORD {
            match access::password_hash(&target.site, p.access.password.as_deref()).await {
                Ok(Some(_)) => {}
                Ok(None) => return Err(RpcError::invalid_params("Type the password once.")),
                Err(error) => return Err(RpcError::invalid_params(error)),
            }
        }
        // A new invitation exists before the gate is told, so its link works at once.
        let mut made = None;
        if mode == modes::INVITED
            && let Some(invite) = &p.access.invite
        {
            let run = self.run_for(&target, live.version, &mode).await.map_err(|f| RpcError::new(codes::UNAVAILABLE, f.text))?;
            made = Some(self.make_invite(&run, &live, &invite.name, invite.until_ms).await?);
        }
        if mode != live.access_mode || mode == modes::PASSWORD {
            self.apply(&target, &live, &mode).await?;
            let mut changed = live.clone();
            changed.access_mode = mode.clone();
            self.store.put_deployment(&changed).await?;
        }
        self.changed(&target.project_id, "deployments", Some(&live.key));
        Ok(AccessSetResult { access_mode: mode, link: made.as_ref().map(|(link, _)| link.clone()), invite_id: made.map(|(_, id)| id) })
    }

    async fn invite_revoke(self: &Arc<Self>, p: InviteRevokeParams) -> Result<(), RpcError> {
        let mut invite = self.store.invite(&p.invite_id).await?.ok_or_else(|| RpcError::not_found(format!("no invitation `{}`", p.invite_id)))?;
        invite.revoked = true;
        self.store.put_invite(&invite).await?;
        if let Some(live) = self.store.deployments_of(&invite.target_key).await?.into_iter().find(|d| d.status == status::LIVE) {
            let target = self.target(&invite.target_key).await?;
            self.apply(&target, &live, &live.access_mode).await?;
            self.changed(&target.project_id, "deployments", Some(&live.key));
        }
        Ok(())
    }

    // ---- domains ----

    async fn domain_add(self: &Arc<Self>, p: DomainAddParams) -> Result<DomainAddResult, RpcError> {
        let name = domains::clean(&p.domain).ok_or_else(|| RpcError::invalid_params(format!("`{}` is not a domain name, for example shop.example.com", p.domain.trim())))?;
        let deployment = self.deployment(&p.deployment_id).await?;
        let live = self.store.deployments_of(&deployment.target_key).await?.into_iter().find(|d| d.status == status::LIVE).ok_or_else(|| RpcError::invalid_params("The site is not live. Publish it first."))?;
        let target = self.target(&live.target_key).await?;
        if !self.host(&target.kind).domain {
            let adapter = targets::adapter(&target.kind).ok_or_else(|| RpcError::invalid_params("no domains here"))?;
            let mut run = self.run_for(&target, live.version, &live.access_mode).await.map_err(|f| RpcError::new(codes::UNAVAILABLE, f.text))?;
            // The adapter says where the person adds it instead.
            adapter.domain(&mut run, &name).await?;
        }
        let key = domain_key(&target.key, &name);
        let mut record = DomainRecord { key: key.clone(), project_id: target.project_id.clone(), target_key: target.key.clone(), deployment_key: live.key.clone(), name: name.clone(), verified: false, records: Vec::new(), made_ms: now_ms() };
        // Recorded first: the server's Caddyfile is written from the records.
        self.store.put_domain(&record).await?;
        let adapter = targets::adapter(&target.kind).ok_or_else(|| RpcError::invalid_params("no domains here"))?;
        let mut run = self.run_for(&target, live.version, &live.access_mode).await.map_err(|f| RpcError::new(codes::UNAVAILABLE, f.text))?;
        let records = match adapter.domain(&mut run, &name).await {
            Ok(records) => records,
            Err(error) => {
                let _ = self.graph.retire(vec![crate::graph::gref(crate::store::DOMAIN, &key)], "refused").await;
                return Err(error);
            }
        };
        record.records = records.clone();
        self.store.put_domain(&record).await?;
        if target.kind == kinds::SERVER {
            self.apply(&target, &live, &live.access_mode).await?;
        }
        let can_set_up = !records.is_empty() && domains::on_cloudflare(&name).await;
        self.changed(&target.project_id, "domain", Some(&live.key));
        Ok(DomainAddResult { domain_id: key, name, records, verified: false, can_set_up })
    }

    async fn domain_check(self: &Arc<Self>, domain_id: &str) -> Result<DomainCheckResult, RpcError> {
        let mut record = self.store.domain(domain_id).await?.ok_or_else(|| RpcError::not_found(format!("no domain `{domain_id}`")))?;
        let target = self.target(&record.target_key).await?;
        let adapter = targets::adapter(&target.kind).ok_or_else(|| RpcError::invalid_params("no domains here"))?;
        let run = self.run_for(&target, 0, modes::ANYONE).await.map_err(|f| RpcError::new(codes::UNAVAILABLE, f.text))?;
        let origin = adapter.origin(&run);
        let pointing = record.records.is_empty() || domains::points_here(&record.name, origin.as_deref(), &record.records).await;
        let secure = pointing && domains::secure(&record.name).await;
        if pointing != record.verified {
            record.verified = pointing;
            self.store.put_domain(&record).await?;
            self.changed(&target.project_id, "domain", Some(&record.deployment_key));
        }
        let note = match (pointing, secure) {
            (false, _) => Some("Not pointing here yet. A change at the domain's provider can take a few minutes, sometimes an hour.".to_owned()),
            (true, false) => Some("It points here. The secure certificate comes at the first visit; this takes a minute.".to_owned()),
            (true, true) => None,
        };
        Ok(DomainCheckResult { domain_id: domain_id.to_owned(), verified: pointing, secure, note })
    }

    async fn domain_setup(self: &Arc<Self>, p: DomainSetupParams) -> Result<DomainCheckResult, RpcError> {
        let record = self.store.domain(&p.domain_id).await?.ok_or_else(|| RpcError::not_found(format!("no domain `{}`", p.domain_id)))?;
        let account = crate::secrets::account::token(kinds::CLOUDFLARE);
        if let Some(token) = p.token.as_deref().map(str::trim).filter(|token| !token.is_empty()) {
            crate::secrets::set_async(account.clone(), token.to_owned()).await.map_err(|error| RpcError::new(codes::UNAVAILABLE, error))?;
        }
        let token = crate::secrets::get_async(account).await.map_err(|error| RpcError::new(codes::UNAVAILABLE, error))?.filter(|token| !token.is_empty()).ok_or_else(|| RpcError::invalid_params("Paste a Cloudflare token that may edit this domain's DNS."))?;
        domains::set_up_on_cloudflare(&token, &record.name, &record.records).await.map_err(|error| RpcError::new(codes::UNAVAILABLE, format!("Cloudflare did not add the records: {error}")))?;
        self.domain_check(&p.domain_id).await
    }

    // ---- on my phone ----

    async fn phone(&self, p: PhoneParams) -> Result<cc_protocol::contracts::publish::PhoneResult, RpcError> {
        let upstream = phone::upstream(self, &p.project_id).await.map_err(|error| RpcError::new(codes::UNAVAILABLE, error))?;
        let root = project::read(self, &p.project_id).await.map(|app| app.root).ok();
        let secure_note = match root {
            Some(root) => tokio::task::spawn_blocking(move || project::needs_secure_context(&root)).await.unwrap_or(false),
            None => false,
        };
        let (reply, answer) = oneshot::channel();
        self.phone.send(PhoneMsg::Touch { project_id: p.project_id.clone(), upstream, secure_note, reply }).map_err(|_| RpcError::internal("publish: the phone keeper is gone"))?;
        let result = answer.await.map_err(|_| RpcError::internal("publish: the phone keeper did not answer"))?.map_err(|error| RpcError::new(codes::UNAVAILABLE, error))?;
        Ok(result)
    }

    // ---- lifecycle ----

    /// A deleted project: its phone link stops, its records are retired.
    pub async fn project_deleted(&self, project_id: &str) {
        let _ = self.phone.send(PhoneMsg::Stop { project_id: project_id.to_owned() });
        if let Err(error) = self.store.retire_project(project_id).await {
            tracing::warn!("publish: the records of deleted project {project_id} were not retired: {}", error.message);
        }
    }

    /// Publishes this plugin was running when it stopped: recorded as failed (the one live before
    /// stays live).
    pub async fn adopt(&self) {
        let mut attempt = 0;
        let records = loop {
            match self.store.publishing().await {
                Ok(records) => break records,
                Err(error) if attempt >= 5 => {
                    tracing::warn!("publish: the publishes of the last run were not read: {}", error.message);
                    return;
                }
                Err(_) => {
                    attempt += 1;
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                }
            }
        };
        for record in records {
            let _ = self.store.set_status(&record, status::FAILED).await;
        }
    }
}

/// Copy a folder (a build's output) into `to`, replacing what was there; `.git` and
/// `node_modules` are left out.
fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    if to.exists() {
        std::fs::remove_dir_all(to).map_err(|error| format!("{}: {error}", to.display()))?;
    }
    let mut stack = vec![(from.to_path_buf(), to.to_path_buf())];
    while let Some((source, target)) = stack.pop() {
        std::fs::create_dir_all(&target).map_err(|error| format!("{}: {error}", target.display()))?;
        for entry in std::fs::read_dir(&source).map_err(|error| format!("{}: {error}", source.display()))?.flatten() {
            let name = entry.file_name();
            if name == ".git" || name == "node_modules" {
                continue;
            }
            let Ok(kind) = entry.file_type() else { continue };
            let path = entry.path();
            if kind.is_dir() {
                stack.push((path, target.join(&name)));
            } else if kind.is_file() {
                std::fs::copy(&path, target.join(&name)).map_err(|error| format!("{}: {error}", path.display()))?;
            }
        }
    }
    Ok(())
}

/// Keep only the newest builds of a site.
fn prune_builds(dir: &Path, newest: u32) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(version) = name.strip_prefix('v').and_then(|v| v.parse::<u32>().ok())
            && version + BUILDS_KEPT <= newest
        {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// The manager: the jobs of this run, and which target has one running.
async fn manage(mut rx: mpsc::UnboundedReceiver<Msg>) {
    let mut jobs: HashMap<String, PublishJob> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut busy: std::collections::HashSet<String> = std::collections::HashSet::new();
    while let Some(msg) = rx.recv().await {
        match msg {
            Msg::Job(job) => {
                if !jobs.contains_key(&job.id) {
                    order.push(job.id.clone());
                }
                jobs.insert(job.id.clone(), *job);
                while order.len() > JOBS_HELD {
                    let old = order.remove(0);
                    jobs.remove(&old);
                }
            }
            Msg::JobGet { job_id, reply } => {
                let _ = reply.send(jobs.get(&job_id).cloned());
            }
            Msg::Claim { target_id, reply } => {
                let _ = reply.send(busy.insert(target_id));
            }
            Msg::Release { target_id } => {
                busy.remove(&target_id);
            }
        }
    }
}
