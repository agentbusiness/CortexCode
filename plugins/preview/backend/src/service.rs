//! The plugin's state and its method dispatch.
//!
//! One task, the manager, holds what is live: each preview's latest state, its newest events and
//! the channel to its supervisor (`supervisor.rs`, one task per running preview). Methods and
//! supervisors talk to it through one channel, in the order they arrive: no lock. The graph holds
//! the records (`store.rs`); the manager answers from memory and the dispatch merges in the
//! records of previews that are not live.

use crate::frame::Frame;
use crate::graph::Graph;
use crate::sources::{self, Spec};
use crate::store::{CommandRecord, PreviewRecord, Store};
use crate::supervisor::{self, Control, Plan};
use cc_protocol::contracts::now_ms;
use cc_protocol::contracts::preview::{
    Changed, CommandSetParams, EventsReadParams, EventsReadResult, ListParams, ListResult, LogsReadParams, LogsReadResult, Preview, PreviewEvent, PreviewParams, PreviewResult,
    SecretListParams, SecretListResult, SecretSetParams, SecretValuesParams, SecretValuesResult, StartParams, StopParams, methods, status, topics,
};
use cc_protocol::contracts::tools::ArtifactResult;
use cc_protocol::{BoxFuture, PluginEnv, RpcError, codes, parse_params, to_value};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, mpsc, oneshot};

/// The methods a command in the model's shells may call (`cx preview ...`): seeing the running
/// app, starting and restarting it, and keeping the command the person gave. Stopping it, and
/// secrets, stay with the person.
pub const COMMANDS: &[&str] = &[methods::LIST, methods::GET, methods::START_RUN, methods::RESTART_RUN, methods::LOGS_READ, methods::EVENTS_READ, methods::COMMAND_SET];

pub const PROVIDES: &[&str] = &[
    methods::LIST,
    methods::GET,
    methods::START_RUN,
    methods::STOP,
    methods::RESTART_RUN,
    methods::LOGS_READ,
    methods::EVENTS_READ,
    methods::COMMAND_SET,
    methods::SECRET_SET,
    methods::SECRET_LIST,
    methods::SECRET_VALUES,
    methods::SKILLS,
    methods::SKILL,
    crate::remote::SHARE_SET,
    crate::remote::SHARE_GET,
    crate::remote::SHARES,
    crate::remote::FILE_READ,
    crate::remote::REWRITE_EDIT,
    crate::remote::SAVE_EDIT,
];

/// The newest events of a preview the manager holds (the stream keeps them all).
const EVENTS_HELD: usize = 500;
/// How long `preview.start.run {wait: true}` waits for its previews.
const START_WAIT: Duration = Duration::from_secs(180);

/// What the manager is asked, and told by the supervisors.
pub enum Msg {
    List { project_id: String, reply: oneshot::Sender<Vec<PreviewRecord>> },
    Get { preview_id: String, reply: oneshot::Sender<Option<PreviewRecord>> },
    /// Start the plan's preview unless it is starting or ready; answers its state.
    Ensure { plan: Plan, existing: Option<PreviewRecord>, reply: oneshot::Sender<PreviewRecord> },
    /// Start a preview again (with a new plan when one is given).
    Restart { preview_id: String, plan: Option<Plan>, existing: Option<PreviewRecord>, reply: oneshot::Sender<Option<PreviewRecord>> },
    /// Stop a preview; answered once it is stopped.
    Stop { preview_id: String, reply: oneshot::Sender<()> },
    EventsRead { preview_id: String, after: Option<u64>, reply: oneshot::Sender<EventsReadResult> },
    /// A previous run of this plugin left the preview running: watch it again.
    Adopt { record: PreviewRecord },
    /// From a supervisor: the preview's state now.
    Update { record: PreviewRecord },
    /// From a supervisor: something went wrong in the preview.
    Event { preview: Preview, event: PreviewEvent },
    /// From a supervisor: it ended.
    Ended { preview_id: String },
}

struct Entry {
    record: PreviewRecord,
    events: VecDeque<PreviewEvent>,
    seq: u64,
    control: Option<mpsc::UnboundedSender<Control>>,
}

impl Entry {
    fn new(record: PreviewRecord) -> Self {
        Self { record, events: VecDeque::new(), seq: 0, control: None }
    }
}

pub struct Core {
    pub env: PluginEnv,
    pub frame: Frame,
    pub store: Store,
    tx: mpsc::UnboundedSender<Msg>,
    /// Every preview state the manager takes, for callers that wait for one.
    pub changes: broadcast::Sender<Preview>,
}

/// `<project_id>:<name as a slug>`, and `@<8 hex digits>` of the folder for a copy of the tree.
pub fn preview_id(project_id: &str, name: &str, workspace: Option<&str>) -> String {
    let mut slug: String = name.trim().to_ascii_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    while slug.contains("--") {
        slug = slug.replace("--", "-");
    }
    let slug = slug.trim_matches('-');
    let slug = if slug.is_empty() { "app" } else { slug };
    match workspace {
        Some(workspace) => format!("{project_id}:{slug}@{:08x}", fnv(workspace)),
        None => format!("{project_id}:{slug}"),
    }
}

/// FNV-1a, 32 bits: a short stable name for a folder.
fn fnv(text: &str) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in text.bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

fn same_shown(a: &Preview, b: &Preview) -> bool {
    a.status == b.status && a.url == b.url && a.tab_id == b.tab_id && a.note == b.note
}

impl Core {
    pub fn new(env: PluginEnv, frame: Frame) -> Arc<Self> {
        let graph = Arc::new(Graph::new(frame.clone()));
        let (tx, rx) = mpsc::unbounded_channel();
        let (changes, _) = broadcast::channel(256);
        let core = Arc::new(Self { env, frame, store: Store::new(graph), tx, changes });
        tokio::spawn(manage(core.clone(), rx));
        core
    }

    /// Tell the manager something (from a supervisor).
    pub fn tell(&self, msg: Msg) {
        // The manager lives as long as the process.
        let _ = self.tx.send(msg);
    }

    async fn ask<T>(&self, make: impl FnOnce(oneshot::Sender<T>) -> Msg) -> Result<T, RpcError> {
        let (reply, answer) = oneshot::channel();
        self.tx.send(make(reply)).map_err(|_| RpcError::internal("preview: the manager is gone"))?;
        answer.await.map_err(|_| RpcError::internal("preview: the manager did not answer"))
    }

    pub fn dispatch(self: &Arc<Self>, method: &str, params: Value) -> BoxFuture<'static, Result<Value, RpcError>> {
        let core = self.clone();
        let method = method.to_owned();
        Box::pin(async move { core.serve(&method, params).await })
    }

    async fn serve(self: &Arc<Self>, method: &str, params: Value) -> Result<Value, RpcError> {
        match method {
            methods::LIST => {
                let p: ListParams = parse_params(params)?;
                to_value(&ListResult { previews: self.list(&p.project_id).await?.into_iter().map(|record| record.preview).collect() })
            }
            methods::GET => {
                let p: PreviewParams = parse_params(params)?;
                to_value(&PreviewResult { preview: self.record(&p.preview_id).await?.preview })
            }
            methods::START_RUN => to_value(&self.start(parse_params(params)?).await?),
            methods::STOP => {
                self.stop(parse_params(params)?).await?;
                Ok(json!({}))
            }
            methods::RESTART_RUN => to_value(&self.restart(parse_params(params)?).await?),
            methods::LOGS_READ => to_value(&self.logs(parse_params(params)?).await?),
            methods::EVENTS_READ => {
                let p: EventsReadParams = parse_params(params)?;
                // A preview the plugin does not know is an error the caller can act on.
                self.record(&p.preview_id).await?;
                to_value(&self.ask(|reply| Msg::EventsRead { preview_id: p.preview_id, after: p.after, reply }).await?)
            }
            methods::COMMAND_SET => to_value(&self.command_set(parse_params(params)?).await?),
            methods::SECRET_SET => {
                self.secret_set(parse_params(params)?).await?;
                Ok(json!({}))
            }
            methods::SECRET_LIST => {
                let p: SecretListParams = parse_params(params)?;
                to_value(&SecretListResult { names: self.store.secrets(&p.project_id).await? })
            }
            methods::SECRET_VALUES => {
                // A host step on this computer only: a call the mesh stamped as another
                // computer's is refused (the method is not shared, so the mesh refuses it first).
                if params.get("caller").is_some_and(|caller| caller.get("local").and_then(Value::as_bool) != Some(true)) {
                    return Err(RpcError::new(codes::CONTRACT_VIOLATION, "a project's secrets stay on its computer"));
                }
                to_value(&self.secret_values(parse_params(params)?).await?)
            }
            methods::SKILLS => to_value(&crate::skills::describe(&self.env)?),
            methods::SKILL => to_value(&crate::skills::skill(&self.env, parse_params(params)?)?),
            // Sharing with the mesh, and changes from a member's view (`remote.rs`).
            other => self.serve_remote(other, params).await,
        }
    }

    // ---- reads ----

    /// The project's previews: the live ones as the manager holds them, the others as recorded.
    async fn list(&self, project_id: &str) -> Result<Vec<PreviewRecord>, RpcError> {
        let project = project_id.to_owned();
        let live = self.ask(|reply| Msg::List { project_id: project, reply }).await?;
        let mut records = self.store.previews(project_id).await?;
        for record in live {
            match records.iter_mut().find(|known| known.preview.preview_id == record.preview.preview_id) {
                Some(known) => *known = record,
                None => records.push(record),
            }
        }
        records.sort_by(|a, b| a.preview.workspace.is_some().cmp(&b.preview.workspace.is_some()).then(a.position.cmp(&b.position)).then_with(|| a.preview.preview_id.cmp(&b.preview.preview_id)));
        Ok(records)
    }

    /// One preview, live or recorded.
    pub async fn record(&self, preview_id: &str) -> Result<PreviewRecord, RpcError> {
        let id = preview_id.to_owned();
        if let Some(record) = self.ask(|reply| Msg::Get { preview_id: id, reply }).await? {
            return Ok(record);
        }
        self.store.preview(preview_id).await?.ok_or_else(|| RpcError::not_found(format!("no preview `{preview_id}`. List the project's previews with `cx preview list`.")))
    }

    async fn logs(&self, p: LogsReadParams) -> Result<LogsReadResult, RpcError> {
        let record = self.record(&p.preview_id).await?;
        let Some(job_id) = record.preview.job_id.clone() else { return Ok(LogsReadResult::default()) };
        let mut after = p.after.unwrap_or(0);
        let mut read = self.read_output(&job_id, after).await?;
        // A number past the current run's end: the server was started again since; read the new run.
        if after > read.total_lines {
            after = 0;
            read = self.read_output(&job_id, 0).await?;
        }
        let lines: Vec<String> = read.data.split_inclusive('\n').map(|line| crate::output::plain(line.trim_end_matches(['\n', '\r']))).collect();
        Ok(LogsReadResult { next: after + lines.len() as u64, lines })
    }

    /// The output of a job after line `after` (`tools.artifact`: the job's output is the artifact
    /// named by its id).
    pub async fn read_output(&self, job_id: &str, after: u64) -> Result<ArtifactResult, RpcError> {
        let answer = self.frame.call("tools.artifact", json!({ "id": job_id, "range": format!("{}-", after + 1) })).await?;
        let mut result: ArtifactResult = parse_params(answer)?;
        if result.encoding != "utf8" {
            result.data = String::new();
        }
        Ok(result)
    }

    // ---- what to run ----

    /// The project's root folder.
    pub async fn project_root(&self, project_id: &str) -> Result<PathBuf, RpcError> {
        let project = self.frame.call("frame.project.get", json!({ "id": project_id })).await?;
        project
            .get("root")
            .and_then(Value::as_str)
            .filter(|root| !root.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| RpcError::internal(format!("frame.project.get gave no root for {project_id}")))
    }

    /// Where a project's previews run: its root, or a copy of its tree (None when that is the root).
    async fn place(&self, project_id: &str, workspace: Option<&str>) -> Result<(PathBuf, Option<String>), RpcError> {
        let root = self.project_root(project_id).await?;
        let Some(workspace) = workspace.map(str::trim).filter(|workspace| !workspace.is_empty()) else { return Ok((root, None)) };
        let canonical = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let folder = canonical(Path::new(workspace));
        if folder == canonical(&root) {
            return Ok((root, None));
        }
        if !folder.is_dir() {
            return Err(RpcError::invalid_params(format!("{workspace} is not a folder on this computer")));
        }
        let text = folder.to_string_lossy().into_owned();
        Ok((folder, Some(text)))
    }

    /// The plans for a project's services, in order.
    async fn plans(&self, project_id: &str, workspace: Option<&str>) -> Result<Vec<Plan>, RpcError> {
        let (root, workspace) = self.place(project_id, workspace).await?;
        let specs: Vec<Spec> = sources::resolve(self, project_id, &root).await?;
        Ok(specs
            .into_iter()
            .enumerate()
            .map(|(position, spec)| Plan {
                preview_id: preview_id(project_id, &spec.name, workspace.as_deref()),
                project_id: project_id.to_owned(),
                root: root.clone(),
                show: workspace.is_none(),
                workspace: workspace.clone(),
                position: position as u32,
                spec,
            })
            .collect())
    }

    /// The plan of one known preview, as the project declares it now.
    pub async fn plan_of(&self, record: &PreviewRecord) -> Option<Plan> {
        let plans = self.plans(&record.preview.project_id, record.preview.workspace.as_deref()).await.ok()?;
        plans.into_iter().find(|plan| plan.preview_id == record.preview.preview_id)
    }

    // ---- changes ----

    async fn start(&self, p: StartParams) -> Result<ListResult, RpcError> {
        let mut plans = self.plans(&p.project_id, p.workspace.as_deref()).await?;
        if plans.is_empty() {
            return Err(RpcError::not_found(
                "Nothing says how to run this app yet. Ask the person once how they start it, then keep their answer with `cx preview command <name> -- <command>`.",
            ));
        }
        if let Some(name) = p.name.as_deref().map(str::trim).filter(|name| !name.is_empty()) {
            let known: Vec<String> = plans.iter().map(|plan| plan.spec.name.clone()).collect();
            plans.retain(|plan| plan.spec.name == name);
            if plans.is_empty() {
                return Err(RpcError::not_found(format!("no service named `{name}`; this project's services are {}.", known.join(", "))));
            }
        }
        let mut changes = self.changes.subscribe();
        let mut started = Vec::new();
        for plan in plans {
            let existing = self.store.preview(&plan.preview_id).await.ok().flatten();
            started.push(self.ask(|reply| Msg::Ensure { plan, existing, reply }).await?.preview);
        }
        if p.wait {
            let waiting = |previews: &[Preview]| previews.iter().any(|preview| preview.status == status::STARTING);
            let settle = async {
                while waiting(started.as_slice()) {
                    match changes.recv().await {
                        Ok(preview) => {
                            if let Some(known) = started.iter_mut().find(|known| known.preview_id == preview.preview_id) {
                                *known = preview;
                            }
                        }
                        // Fell behind: read each again.
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            for known in started.iter_mut() {
                                if let Ok(record) = self.record(&known.preview_id).await {
                                    *known = record.preview;
                                }
                            }
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            };
            // Past the wait the previews are answered as they are; they go on starting.
            let _ = tokio::time::timeout(START_WAIT, settle).await;
        }
        Ok(ListResult { previews: started })
    }

    /// The previews `p` names: of the root or of one copy, all or the one named.
    async fn named(&self, project_id: &str, name: Option<&str>, workspace: Option<&str>) -> Result<Vec<PreviewRecord>, RpcError> {
        let (_, workspace) = self.place(project_id, workspace).await?;
        let name = name.map(str::trim).filter(|name| !name.is_empty());
        Ok(self
            .list(project_id)
            .await?
            .into_iter()
            .filter(|record| record.preview.workspace == workspace && name.is_none_or(|name| record.preview.name == name))
            .collect())
    }

    async fn stop_one(&self, preview_id: &str) -> Result<(), RpcError> {
        let id = preview_id.to_owned();
        self.ask(|reply| Msg::Stop { preview_id: id, reply }).await
    }

    async fn stop(&self, p: StopParams) -> Result<(), RpcError> {
        let records = self.named(&p.project_id, p.name.as_deref(), p.workspace.as_deref()).await?;
        for record in &records {
            self.stop_one(&record.preview.preview_id).await?;
        }
        // A copy of the tree is checked and gone: its previews are not kept.
        let copies: Vec<String> = records.iter().filter(|record| record.preview.workspace.is_some()).map(|record| record.preview.preview_id.clone()).collect();
        self.store.retire_previews(&copies, "stopped").await
    }

    async fn restart(&self, p: PreviewParams) -> Result<PreviewResult, RpcError> {
        let record = self.record(&p.preview_id).await?;
        let plan = self.plan_of(&record).await;
        if plan.is_none() {
            return Err(RpcError::not_found(format!(
                "the project no longer says how to run `{}`. Ask the person how they start it, then keep their answer with `cx preview command {} -- <command>`.",
                record.preview.name, record.preview.name
            )));
        }
        let id = p.preview_id.clone();
        let restarted = self.ask(|reply| Msg::Restart { preview_id: id, plan, existing: Some(record), reply }).await?;
        restarted.map(|record| PreviewResult { preview: record.preview }).ok_or_else(|| RpcError::not_found(format!("no preview `{}`", p.preview_id)))
    }

    async fn command_set(&self, p: CommandSetParams) -> Result<PreviewResult, RpcError> {
        let name = p.name.trim().to_owned();
        let mut command = p.command.trim().to_owned();
        let mut url = p.url.map(|url| url.trim().to_owned()).filter(|url| !url.is_empty());
        // Only an address (`http://127.0.0.1:8080/`): an app the person runs themself, shown from
        // there and never started here.
        if !command.contains(char::is_whitespace) && crate::net::parse(&command).is_some() {
            url = Some(std::mem::take(&mut command));
        }
        if name.is_empty() || (command.is_empty() && url.is_none()) {
            return Err(RpcError::invalid_params(
                "give the service's name and the command that starts it (web, npm run dev), or the address of an app the person starts themself (web, http://127.0.0.1:8080/)",
            ));
        }
        if let Some(url) = &url
            && crate::net::parse(url).is_none()
        {
            return Err(RpcError::invalid_params(format!("`{url}` is not an http or https address")));
        }
        self.store.put_command(&p.project_id, &CommandRecord { name: name.clone(), command, url, set_ms: now_ms() }).await?;
        let plan = self
            .plans(&p.project_id, None)
            .await?
            .into_iter()
            .find(|plan| plan.spec.name == name)
            .ok_or_else(|| RpcError::internal(format!("the command for `{name}` was kept but is not among the project's services")))?;
        let preview_id = plan.preview_id.clone();
        let existing = self.store.preview(&preview_id).await.ok().flatten();
        let restarted = self.ask(|reply| Msg::Restart { preview_id, plan: Some(plan), existing, reply }).await?;
        restarted.map(|record| PreviewResult { preview: record.preview }).ok_or_else(|| RpcError::internal("the preview did not start"))
    }

    async fn secret_set(&self, p: SecretSetParams) -> Result<(), RpcError> {
        let name = p.name.trim().to_owned();
        if !crate::secrets::valid_name(&name) {
            return Err(RpcError::invalid_params(format!("`{name}` cannot be an environment variable's name: use letters, digits and _, not starting with a digit")));
        }
        let (project, secret, value) = (p.project_id.clone(), name.clone(), p.value);
        let removing = value.is_empty();
        tokio::task::spawn_blocking(move || if removing { crate::secrets::delete(&project, &secret) } else { crate::secrets::set(&project, &secret, &value) })
            .await
            .map_err(|error| RpcError::internal(error.to_string()))?
            .map_err(|error| RpcError::new(codes::UNAVAILABLE, error))?;
        if removing { self.store.retire_secret(&p.project_id, &name).await } else { self.store.put_secret(&p.project_id, &name).await }
    }

    /// The values of the named secrets the project keeps, for a host step that starts a process
    /// with them (never a shell command: not in [`COMMANDS`]).
    async fn secret_values(&self, p: SecretValuesParams) -> Result<SecretValuesResult, RpcError> {
        let kept = self.store.secrets(&p.project_id).await?;
        let names: Vec<String> = p.names.into_iter().map(|name| name.trim().to_owned()).filter(|name| crate::secrets::valid_name(name) && kept.contains(name)).collect();
        let project = p.project_id.clone();
        let read = tokio::task::spawn_blocking(move || -> Result<Vec<(String, Option<String>)>, (String, String)> {
            names.into_iter().map(|name| crate::secrets::get(&project, &name).map(|value| (name.clone(), value)).map_err(|error| (name, error))).collect()
        })
        .await
        .map_err(|error| RpcError::internal(error.to_string()))?;
        match read {
            Ok(pairs) => Ok(SecretValuesResult { values: pairs.into_iter().filter_map(|(name, value)| value.map(|value| (name, value))).collect() }),
            Err((name, error)) => Err(RpcError::new(codes::UNAVAILABLE, format!("the secret {name} could not be read: {error}; allow CortexCode in the prompt, then try again"))),
        }
    }

    /// A deleted project: its previews stop, its records are retired, its secrets leave the store.
    pub async fn project_deleted(&self, project_id: &str) {
        if let Ok(records) = self.list(project_id).await {
            for record in records {
                let _ = self.stop_one(&record.preview.preview_id).await;
            }
        }
        let names = self.store.secrets(project_id).await.unwrap_or_default();
        let project = project_id.to_owned();
        let _ = tokio::task::spawn_blocking(move || {
            for name in names {
                if let Err(error) = crate::secrets::delete(&project, &name) {
                    tracing::warn!("preview: the secret {name} of a deleted project stayed in the store: {error}");
                }
            }
        })
        .await;
        if let Err(error) = self.store.retire_project(project_id).await {
            tracing::warn!("preview: the records of deleted project {project_id} were not retired: {}", error.message);
        }
    }

    /// The previews a previous run of this plugin left starting or ready: watched again when their
    /// job still runs, else recorded as stopped.
    pub async fn adopt(&self) {
        // Memory may come up after this plugin: asked again for half a minute.
        let mut attempt = 0;
        let records = loop {
            match self.store.running().await {
                Ok(records) => break records,
                Err(error) if attempt >= 5 => {
                    tracing::warn!("preview: the previews of the last run were not read: {}", error.message);
                    return;
                }
                Err(_) => attempt += 1,
            }
        };
        for record in records {
            self.tell(Msg::Adopt { record });
        }
    }
}

/// The manager: answers from what it holds, starts and steers supervisors, publishes changes.
async fn manage(core: Arc<Core>, mut rx: mpsc::UnboundedReceiver<Msg>) {
    let mut entries: HashMap<String, Entry> = HashMap::new();
    while let Some(msg) = rx.recv().await {
        match msg {
            Msg::List { project_id, reply } => {
                let records = entries.values().filter(|entry| entry.record.preview.project_id == project_id).map(|entry| entry.record.clone()).collect();
                let _ = reply.send(records);
            }
            Msg::Get { preview_id, reply } => {
                let _ = reply.send(entries.get(&preview_id).map(|entry| entry.record.clone()));
            }
            Msg::Ensure { plan, existing, reply } => {
                let entry = entries.entry(plan.preview_id.clone()).or_insert_with(|| Entry::new(existing.unwrap_or_else(|| supervisor::fresh(&plan))));
                let live = matches!(entry.record.preview.status.as_str(), status::STARTING | status::READY);
                match entry.control.clone() {
                    Some(_) if live => {}
                    Some(control) => {
                        entry.record.preview.status = status::STARTING.to_owned();
                        let _ = control.send(Control::Restart(Some(plan)));
                    }
                    None => {
                        entry.record.preview.status = status::STARTING.to_owned();
                        entry.control = Some(supervisor::spawn(core.clone(), entry.record.clone(), Some(plan), None));
                    }
                }
                let _ = reply.send(entry.record.clone());
            }
            Msg::Restart { preview_id, plan, existing, reply } => {
                let entry = match (entries.contains_key(&preview_id), existing, &plan) {
                    (true, _, _) => entries.get_mut(&preview_id),
                    (false, Some(record), _) => Some(entries.entry(preview_id.clone()).or_insert_with(|| Entry::new(record))),
                    (false, None, Some(plan)) => Some(entries.entry(preview_id.clone()).or_insert_with(|| Entry::new(supervisor::fresh(plan)))),
                    (false, None, None) => None,
                };
                let Some(entry) = entry else {
                    let _ = reply.send(None);
                    continue;
                };
                entry.record.preview.status = status::STARTING.to_owned();
                entry.record.preview.note = None;
                match entry.control.clone() {
                    Some(control) => {
                        let _ = control.send(Control::Restart(plan));
                    }
                    None => entry.control = Some(supervisor::spawn(core.clone(), entry.record.clone(), plan, None)),
                }
                let _ = reply.send(Some(entry.record.clone()));
            }
            Msg::Stop { preview_id, reply } => match entries.get(&preview_id).and_then(|entry| entry.control.clone()) {
                Some(control) => {
                    if let Err(mpsc::error::SendError(Control::Stop(reply))) = control.send(Control::Stop(reply)) {
                        let _ = reply.send(());
                    }
                }
                None => {
                    let _ = reply.send(());
                }
            },
            Msg::EventsRead { preview_id, after, reply } => {
                let result = match entries.get(&preview_id) {
                    // An `after` past the newest number was read before this plugin started again
                    // (numbers start over): everything held is new.
                    Some(entry) => EventsReadResult { events: entry.events.iter().filter(|event| after.is_none_or(|after| after > entry.seq || event.seq > after)).cloned().collect(), next: entry.seq },
                    None => EventsReadResult::default(),
                };
                let _ = reply.send(result);
            }
            Msg::Adopt { mut record } => {
                if entries.contains_key(&record.preview.preview_id) {
                    continue;
                }
                match record.preview.job_id.clone() {
                    Some(job) => {
                        let mut entry = Entry::new(record.clone());
                        entry.control = Some(supervisor::spawn(core.clone(), record, None, Some(job)));
                        entries.insert(entry.record.preview.preview_id.clone(), entry);
                    }
                    // An app the person runs (no command, an address): looked after again.
                    None if record.preview.command.is_empty() && !record.preview.url.is_empty() => {
                        let mut entry = Entry::new(record.clone());
                        entry.control = Some(supervisor::spawn_attached(core.clone(), record));
                        entries.insert(entry.record.preview.preview_id.clone(), entry);
                    }
                    // Nothing runs it: it is stopped, and says so.
                    None => {
                        record.preview.status = status::STOPPED.to_owned();
                        record.preview.updated_ms = now_ms();
                        let (core, kept) = (core.clone(), record.clone());
                        tokio::spawn(async move {
                            let _ = core.store.put_preview(&kept).await;
                        });
                        entries.insert(record.preview.preview_id.clone(), Entry::new(record));
                    }
                }
            }
            Msg::Update { record } => {
                let entry = entries.entry(record.preview.preview_id.clone()).or_insert_with(|| Entry::new(record.clone()));
                let shown_before = entry.record.preview.clone();
                entry.record = record;
                let now = &entry.record.preview;
                let _ = core.changes.send(now.clone());
                if !same_shown(&shown_before, now) {
                    let change = Changed {
                        project_id: now.project_id.clone(),
                        preview_id: now.preview_id.clone(),
                        status: now.status.clone(),
                        url: Some(now.url.clone()).filter(|url| !url.is_empty()),
                        tab_id: now.tab_id.clone(),
                        note: now.note.clone(),
                    };
                    if let Ok(value) = to_value(&change) {
                        core.frame.publish(topics::CHANGED, value);
                    }
                }
            }
            Msg::Event { preview, mut event } => {
                let entry = entries.entry(preview.preview_id.clone()).or_insert_with(|| Entry::new(PreviewRecord { preview: preview.clone(), ..PreviewRecord::default() }));
                entry.seq += 1;
                event.seq = entry.seq;
                entry.events.push_back(event.clone());
                while entry.events.len() > EVENTS_HELD {
                    entry.events.pop_front();
                }
                let core = core.clone();
                tokio::spawn(async move {
                    if let Err(error) = core.store.append_event(&preview, &event).await {
                        tracing::warn!("preview: an event of {} was not kept: {}", preview.preview_id, error.message);
                    }
                });
            }
            Msg::Ended { preview_id } => {
                if let Some(entry) = entries.get_mut(&preview_id) {
                    entry.control = None;
                }
            }
        }
    }
}
