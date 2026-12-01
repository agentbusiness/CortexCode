//! One task per running preview: it starts the command as a background job of the tools plugin
//! (`tools.run {background: true}`, no session: the job outlives every conversation), reads its
//! output, finds where it answers, keeps it alive, shows it in its tab and reports what goes wrong.
//!
//! - **Starting.** A free port is chosen: the one configured or hinted when it is free, else one
//!   the system gives. A port held by the process this preview recorded the last time it was ready
//!   is freed first; a port held by any other program is never touched. A launch configuration
//!   with `autoPort: false` keeps its port, and a stranger on it is a failure in plain words.
//! - **Ready.** The address the server prints wins; else the address with the given port, and
//!   after a while the configured one. Ready once a request to it gets any HTTP answer.
//! - **Kept alive.** A job that ends by itself is a crash: its last lines are an event, and it
//!   starts again after 1, 2, 4, 8, then 30 seconds. Five quick crashes in a row (each within 30
//!   seconds of its start, or before it was ever ready) stop it as `failed` with a note. A command
//!   that is not installed fails at once. A Vite server that does not start with the stamping
//!   configuration starts again without it, noted.
//! - **Shown.** Once ready, a background tab owned by `preview:<id>` shows it; after a restart the
//!   same tab goes back to its last route. While ready the tab is read every two seconds
//!   (`tab.rs`).
//!
//! The supervisor tells the manager every change (`Msg::Update`, `Msg::Event`) and writes the
//! record through its own writer task, newest wins, in order.

use crate::command::{self, Inputs};
use crate::net;
use crate::output::Reader;
use crate::service::{Core, Msg};
use crate::sources::{Program, Spec};
use crate::store::PreviewRecord;
use crate::tab::Tab;
use cc_protocol::contracts::now_ms;
use cc_protocol::contracts::preview::{Preview, PreviewEvent, event_kinds, status};
use cc_protocol::contracts::tools::{JobStatus, RunResult};
use cc_protocol::{codes, parse_params};
use serde_json::{Map, Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};

/// The pauses before a crashed server starts again, the last one repeated.
const PAUSES: [Duration; 5] = [Duration::from_secs(1), Duration::from_secs(2), Duration::from_secs(4), Duration::from_secs(8), Duration::from_secs(30)];
/// Crashes in a row, each soon after its start, before the preview gives up.
const QUICK_CRASHES: u32 = 5;
/// A run that ends sooner than this after its start was a quick crash.
const QUICK: Duration = Duration::from_secs(30);
/// How long the given port is asked alone before the configured address is asked too.
const CONFIGURED_AFTER: Duration = Duration::from_secs(20);
/// Between two looks while starting, and while ready.
const LOOK_STARTING: Duration = Duration::from_millis(500);
const LOOK_READY: Duration = Duration::from_secs(1);

/// The note of a project whose Vite server did not start with the stamping configuration.
pub const STAMP_OFF: &str = "Exact source places are off for this project.";

/// What a supervisor is told.
pub enum Control {
    /// Stop the server and close its tab; answered once stopped.
    Stop(oneshot::Sender<()>),
    /// Start again (with a new plan when one is given); the count of crashes starts over.
    Restart(Option<Plan>),
}

/// One service of a project, as it is to be run.
#[derive(Debug, Clone)]
pub struct Plan {
    pub preview_id: String,
    pub project_id: String,
    /// The folder it runs in: the project's root or a copy of its tree.
    pub root: PathBuf,
    /// Set for a copy of the tree.
    pub workspace: Option<String>,
    pub spec: Spec,
    pub position: u32,
    /// Shown in a tab (the project's root only).
    pub show: bool,
}

/// The record of a preview that never ran.
pub fn fresh(plan: &Plan) -> PreviewRecord {
    PreviewRecord {
        preview: Preview {
            preview_id: plan.preview_id.clone(),
            project_id: plan.project_id.clone(),
            name: plan.spec.name.clone(),
            status: status::STOPPED.to_owned(),
            source: plan.spec.source.clone(),
            command: plan.spec.program.display(),
            workspace: plan.workspace.clone(),
            updated_ms: now_ms(),
            ..Preview::default()
        },
        position: plan.position,
        ..PreviewRecord::default()
    }
}

/// Start the supervisor of `record`: with `adopt`, it watches that job (left by an earlier run of
/// the plugin); else it starts the plan (the project's current one when none is given).
pub fn spawn(core: Arc<Core>, record: PreviewRecord, plan: Option<Plan>, adopt: Option<String>) -> mpsc::UnboundedSender<Control> {
    spawn_as(core, record, plan, adopt, false)
}

/// Look again after an app the person runs (left ready by an earlier run of the plugin). Nothing
/// is started: when the project now gives it a command, it says so and waits to be run.
pub fn spawn_attached(core: Arc<Core>, record: PreviewRecord) -> mpsc::UnboundedSender<Control> {
    spawn_as(core, record, None, None, true)
}

fn spawn_as(core: Arc<Core>, record: PreviewRecord, plan: Option<Plan>, adopt: Option<String>, attach_only: bool) -> mpsc::UnboundedSender<Control> {
    let (control_tx, control) = mpsc::unbounded_channel();
    let (writer, records) = mpsc::unbounded_channel();
    tokio::spawn(write(core.clone(), records));
    let tab = Tab::kept(record.preview.tab_id.clone(), record.route.clone());
    let supervisor = Supervisor { core, record, plan, control, writer, reader: Reader::default(), tab, quick: 0, stamping: true, stamp_off: false, port_used: false, configured_free: false, attach_only };
    tokio::spawn(supervisor.run(adopt));
    control_tx
}

/// The record writer: the newest record waiting is written, one write after another.
async fn write(core: Arc<Core>, mut records: mpsc::UnboundedReceiver<PreviewRecord>) {
    while let Some(mut record) = records.recv().await {
        while let Ok(newer) = records.try_recv() {
            record = newer;
        }
        if let Err(error) = core.store.put_preview(&record).await {
            tracing::warn!("preview: {} was not recorded: {}", record.preview.preview_id, error.message);
        }
    }
}

/// How a watched run ended.
enum Watch {
    Stop(Option<oneshot::Sender<()>>),
    Restart,
    Ended(Ending),
}

struct Ending {
    exit_code: Option<i32>,
    ran: Duration,
    was_ready: bool,
    /// The tools plugin does not know the job (an adopted one that is gone).
    gone: bool,
}

/// What a start gave.
enum Launched {
    /// The tools plugin's job that runs the command.
    Job(String),
    /// Nothing was started: the person runs the app, and it answers at this address.
    Attached(String),
}

/// Looks in a row without an answer before a shown app counts as no longer answering.
const MISSES: u32 = 3;

/// What comes after.
enum Next {
    Again,
    Stop(Option<oneshot::Sender<()>>),
}

struct Supervisor {
    core: Arc<Core>,
    record: PreviewRecord,
    plan: Option<Plan>,
    control: mpsc::UnboundedReceiver<Control>,
    writer: mpsc::UnboundedSender<PreviewRecord>,
    reader: Reader,
    tab: Tab,
    /// Quick crashes in a row.
    quick: u32,
    /// Start Vite with the stamping configuration.
    stamping: bool,
    /// Stamping was turned off for this project: said in the note.
    stamp_off: bool,
    /// The given port is passed in a way the command is known to use.
    port_used: bool,
    /// The configured address's port was free when the run started (what answers there is ours).
    configured_free: bool,
    /// The next start may only look after an app the person runs, never run a command.
    attach_only: bool,
}

fn event(kind: &str, text: String, url: Option<String>, source: Option<String>) -> PreviewEvent {
    PreviewEvent { seq: 0, at_ms: now_ms(), kind: kind.to_owned(), text, url, source }
}

impl Supervisor {
    fn id(&self) -> String {
        self.record.preview.preview_id.clone()
    }

    /// Whether the preview is shown in a tab.
    fn shown(&self) -> bool {
        match &self.plan {
            Some(plan) => plan.show,
            None => self.record.preview.workspace.is_none(),
        }
    }

    /// Tell the manager and the writer the record as it is now.
    fn publish(&mut self) {
        self.record.preview.updated_ms = now_ms();
        self.core.tell(Msg::Update { record: self.record.clone() });
        let _ = self.writer.send(self.record.clone());
    }

    fn set(&mut self, state: &str, note: Option<String>) {
        self.record.preview.status = state.to_owned();
        self.record.preview.note = note;
        self.publish();
    }

    fn report(&self, event: PreviewEvent) {
        self.core.tell(Msg::Event { preview: self.record.preview.clone(), event });
    }

    /// The note a ready preview carries.
    fn ready_note(&self) -> Option<String> {
        self.stamp_off.then(|| STAMP_OFF.to_owned())
    }

    async fn run(mut self, adopt: Option<String>) {
        let mut job = adopt;
        if let Some(job_id) = &job {
            // What it printed before this plugin started is not read again.
            if let Ok(read) = self.core.read_output(job_id, 1 << 40).await {
                self.reader.consumed = read.total_lines;
            }
        }
        loop {
            let job_id = match job.take() {
                Some(job_id) => job_id,
                None => {
                    self.set(status::STARTING, self.ready_note());
                    match self.launch().await {
                        Ok(Launched::Job(job_id)) => job_id,
                        Ok(Launched::Attached(url)) => match self.attend(url).await {
                            Next::Again => continue,
                            Next::Stop(done) => return self.stopped(None, done).await,
                        },
                        Err(note) => {
                            self.set(status::FAILED, Some(note));
                            match self.idle().await {
                                Next::Again => continue,
                                Next::Stop(done) => return self.stopped(None, done).await,
                            }
                        }
                    }
                }
            };
            let next = match self.watch(&job_id).await {
                Watch::Stop(done) => return self.stopped(Some(&job_id), done).await,
                Watch::Restart => {
                    self.kill(&job_id).await;
                    self.quick = 0;
                    Next::Again
                }
                Watch::Ended(ending) => self.after_end(ending).await,
            };
            match next {
                Next::Again => continue,
                Next::Stop(done) => return self.stopped(None, done).await,
            }
        }
    }

    /// Wait for the person (or the model) after a failure or a stop.
    async fn idle(&mut self) -> Next {
        match self.control.recv().await {
            Some(Control::Restart(plan)) => {
                if plan.is_some() {
                    self.plan = plan;
                }
                self.quick = 0;
                Next::Again
            }
            Some(Control::Stop(done)) => Next::Stop(Some(done)),
            None => Next::Stop(None),
        }
    }

    async fn kill(&self, job_id: &str) {
        if let Err(error) = self.core.frame.call("tools.job.kill", json!({ "job_id": job_id })).await
            && error.code != codes::NOT_FOUND
        {
            tracing::warn!("preview: the job {job_id} of {} was not stopped: {}", self.record.preview.preview_id, error.message);
        }
    }

    /// Stopped for good: the job ends, the tab closes, the manager forgets the supervisor.
    async fn stopped(mut self, job_id: Option<&str>, done: Option<oneshot::Sender<()>>) {
        if let Some(job_id) = job_id.map(str::to_owned).or_else(|| self.record.preview.job_id.clone()) {
            self.kill(&job_id).await;
        }
        self.tab.close(&self.core.frame).await;
        self.record.preview.tab_id = None;
        self.set(status::STOPPED, None);
        self.core.tell(Msg::Ended { preview_id: self.id() });
        if let Some(done) = done {
            let _ = done.send(());
        }
    }

    /// Free `port` from the process this preview recorded; whether it is free now. Any other
    /// program on it is left alone.
    async fn free_ours(&self, port: u16) -> bool {
        let Some(pid) = self.record.pid else { return false };
        if !net::listeners(port).await.contains(&pid) {
            return false;
        }
        net::end(pid).await;
        for _ in 0..20 {
            if net::free(port).await {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        false
    }

    /// Look after an app the person runs: wait for its address, show it while it answers. It is
    /// never started, restarted or ended from here; a stop only closes its tab.
    async fn attend(&mut self, url: String) -> Next {
        let silent = format!("Nothing answers at {url}. This app is not started from here: the person starts it, and it shows here as soon as it answers.");
        let mut ready = false;
        let mut misses = 0;
        loop {
            if net::answers(&url).await {
                misses = 0;
                if ready {
                    self.look_after_tab().await;
                } else {
                    ready = true;
                    self.show_ready(net::reachable_url(&url)).await;
                }
            } else {
                misses += 1;
                // Not answering yet, or no longer (one slow answer is not that).
                if (ready && misses >= MISSES) || (!ready && self.record.preview.status != status::FAILED) {
                    ready = false;
                    self.set(status::FAILED, Some(silent.clone()));
                }
            }
            let pause = if ready { LOOK_READY } else { LOOK_STARTING };
            tokio::select! {
                control = self.control.recv() => match control {
                    Some(Control::Stop(done)) => return Next::Stop(Some(done)),
                    Some(Control::Restart(plan)) => {
                        if plan.is_some() {
                            self.plan = plan;
                        }
                        return Next::Again;
                    }
                    None => return Next::Stop(None),
                },
                _ = tokio::time::sleep(pause) => {}
            }
        }
    }

    /// Start one run: the job that runs it (or the address of an app the person runs), or why it
    /// cannot run, in plain words.
    async fn launch(&mut self) -> Result<Launched, String> {
        let plan = match self.plan.clone() {
            Some(plan) => plan,
            None => match self.core.plan_of(&self.record).await {
                Some(plan) => {
                    self.plan = Some(plan.clone());
                    plan
                }
                None => return Err(format!("This project no longer says how to run {}. Say once in the chat how you start it.", self.record.preview.name)),
            },
        };
        self.record.preview.name = plan.spec.name.clone();
        self.record.preview.source = plan.spec.source.clone();
        self.record.preview.project_id = plan.project_id.clone();
        self.record.preview.workspace = plan.workspace.clone();
        self.record.position = plan.position;

        if plan.spec.program == Program::Attach {
            let url = plan.spec.url.clone().ok_or_else(|| format!("This project gives no address for {}. Say once in the chat where it answers.", plan.spec.name))?;
            // Not ours: nothing kept here may ever be used to end it ([`Supervisor::free_ours`]).
            self.record.pid = None;
            self.record.preview.job_id = None;
            self.record.preview.command = String::new();
            self.record.preview.port = net::parse(&url).map(|address| address.port);
            self.record.preview.stamped = false;
            self.reader.reset();
            self.attach_only = false;
            return Ok(Launched::Attached(url));
        }
        if std::mem::take(&mut self.attach_only) {
            return Err(format!("How {} is run changed while the app was closed. Run it again to start it.", plan.spec.name));
        }

        // A process of ours that still holds the last port (a server left from an earlier run).
        if let (Some(pid), Some(port)) = (self.record.pid, self.record.preview.port)
            && net::listeners(port).await.contains(&pid)
        {
            net::end(pid).await;
        }

        let spec = &plan.spec;
        let configured = spec.url.as_deref().and_then(net::parse).map(|address| address.port);
        let preferred = spec.port.or(configured);
        let port = if spec.auto_port {
            match preferred {
                Some(port) if net::free(port).await => Some(port),
                Some(port) if self.free_ours(port).await => Some(port),
                _ => net::any_free().await,
            }
        } else {
            match preferred {
                Some(port) if net::free(port).await || self.free_ours(port).await => Some(port),
                Some(port) => {
                    return Err(format!(
                        "Port {port} is used by another program, and this project's launch settings ask for that port. Close that program, then run the app again."
                    ));
                }
                None => None,
            }
        };
        self.configured_free = match configured {
            Some(configured) => Some(configured) == port || net::free(configured).await,
            None => false,
        };

        let secrets = self.core.store.secrets(&plan.project_id).await.unwrap_or_default();
        let stamp_file = crate::skills::stamp_file(&self.core.env);
        let tag: String = plan.preview_id.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let built = command::build(
            spec,
            &Inputs { root: &plan.root, project_id: &plan.project_id, port, stamping: self.stamping, stamp_file: stamp_file.as_deref(), home: &self.core.env.home, tag: &tag, secrets: &secrets },
        );
        let env: Map<String, Value> = built.env.iter().map(|(name, value)| (name.clone(), Value::String(value.clone()))).collect();
        let params = json!({ "workspace": plan.root.to_string_lossy(), "command": built.script, "background": true, "env": env, "project_id": plan.project_id });
        let started: RunResult = self
            .core
            .frame
            .call("tools.run", params)
            .await
            .and_then(parse_params)
            .map_err(|error| format!("The app could not be started: {}.", error.message.trim().trim_end_matches('.')))?;
        let job_id = started.job_id.filter(|job_id| !job_id.is_empty()).ok_or_else(|| "The app did not start as a background job.".to_owned())?;

        self.record.preview.command = built.shown;
        self.record.preview.port = port;
        self.record.preview.stamped = built.stamped;
        self.record.preview.job_id = Some(job_id.clone());
        self.port_used = built.port_used;
        self.reader.reset();
        self.set(status::STARTING, self.ready_note());
        Ok(Launched::Job(job_id))
    }

    /// Read what the job printed since the last read; whether there was anything new.
    async fn read_new(&mut self, job_id: &str, all: bool) -> bool {
        let Ok(read) = self.core.read_output(job_id, self.reader.consumed).await else { return false };
        let mut lines: Vec<&str> = read.data.split_inclusive('\n').collect();
        // A line still being written is read when it is whole.
        if !all && lines.last().is_some_and(|line| !line.ends_with('\n')) {
            lines.pop();
        }
        if lines.is_empty() {
            return false;
        }
        // Ready is when the address answers ([`Supervisor::answering`]), not a printed line.
        for line in lines {
            self.reader.consumed += 1;
            let plain = crate::output::plain(line.trim_end_matches(['\n', '\r']));
            if let Some(error) = self.reader.line(plain) {
                self.report(event(event_kinds::BUILD_ERROR, error, None, None));
            }
        }
        true
    }

    /// The address that answers now, if any.
    async fn answering(&self, since_start: Duration) -> Option<String> {
        let mut candidates: Vec<String> = Vec::new();
        if let Some(printed) = &self.reader.printed {
            candidates.push(printed.clone());
        } else {
            let configured = self.plan.as_ref().and_then(|plan| plan.spec.url.clone());
            if let Some(port) = self.record.preview.port {
                let path = configured.as_deref().and_then(net::parse).map(|address| address.path).unwrap_or_else(|| "/".to_owned());
                candidates.push(format!("http://localhost:{port}{path}"));
            }
            if let Some(configured) = configured
                && !candidates.contains(&configured)
                && (self.record.preview.port.is_none() || (self.configured_free && (!self.port_used || since_start >= CONFIGURED_AFTER)))
            {
                candidates.push(configured);
            }
            // Adopted without a plan: the address it had.
            if self.plan.is_none() && !self.record.preview.url.is_empty() && !candidates.contains(&self.record.preview.url) {
                candidates.push(self.record.preview.url.clone());
            }
        }
        for candidate in candidates {
            if net::answers(&candidate).await {
                return Some(net::reachable_url(&candidate));
            }
        }
        None
    }

    async fn become_ready(&mut self, url: String) {
        if let Some(address) = net::parse(&url)
            && let Some(pid) = net::listeners(address.port).await.first().copied()
        {
            self.record.pid = Some(pid);
        }
        self.show_ready(url).await;
    }

    /// The preview answers at `url`: said, and shown in its tab.
    async fn show_ready(&mut self, url: String) {
        self.record.preview.url = url.clone();
        self.set(status::READY, self.ready_note());
        if self.shown() {
            // A tab kept from an earlier run goes back to the route it showed.
            let keep_route = self.tab.tab_id.is_some();
            let id = self.id();
            if self.tab.show(&self.core.frame, &id, &url, keep_route).await {
                self.record.preview.tab_id = self.tab.tab_id.clone();
                self.publish();
            }
        }
    }

    /// Look after the tab of a ready preview: open it when it is not there, read it when due.
    async fn look_after_tab(&mut self) {
        if !self.shown() {
            return;
        }
        let frame = self.core.frame.clone();
        if self.tab.tab_id.is_none() {
            let (id, url) = (self.id(), self.record.preview.url.clone());
            if self.tab.show(&frame, &id, &url, false).await {
                self.record.preview.tab_id = self.tab.tab_id.clone();
                self.publish();
            }
            return;
        }
        if !self.tab.due() {
            return;
        }
        for found in self.tab.read(&frame).await {
            self.report(found);
        }
        let (tab_id, route) = (self.tab.tab_id.clone(), self.tab.route.clone());
        if tab_id != self.record.preview.tab_id || route != self.record.route {
            self.record.preview.tab_id = tab_id;
            self.record.route = route;
            self.publish();
        }
    }

    /// Watch one run until it ends or is stopped or restarted.
    async fn watch(&mut self, job_id: &str) -> Watch {
        let started = Instant::now();
        let mut ready = self.record.preview.status == status::READY;
        loop {
            let pause = if ready { LOOK_READY } else { LOOK_STARTING };
            tokio::select! {
                control = self.control.recv() => match control {
                    Some(Control::Stop(done)) => return Watch::Stop(Some(done)),
                    Some(Control::Restart(plan)) => {
                        if plan.is_some() {
                            self.plan = plan;
                        }
                        return Watch::Restart;
                    }
                    None => return Watch::Stop(None),
                },
                _ = tokio::time::sleep(pause) => {}
            }
            let state = match self.core.frame.call("tools.job.status", json!({ "job_id": job_id })).await.and_then(parse_params::<JobStatus>) {
                Ok(state) => Some(state),
                Err(error) if error.code == codes::NOT_FOUND => None,
                // The tools plugin is away for a moment (a swap): look again.
                Err(_) => continue,
            };
            let running = state.as_ref().is_some_and(|state| state.state == "running");
            let fresh = self.read_new(job_id, !running).await;
            if !running {
                if let Some(error) = self.reader.flush() {
                    self.report(event(event_kinds::BUILD_ERROR, error, None, None));
                }
                return Watch::Ended(Ending { exit_code: state.as_ref().and_then(|state| state.exit_code), ran: started.elapsed(), was_ready: ready, gone: state.is_none() });
            }
            if !fresh && let Some(error) = self.reader.flush() {
                self.report(event(event_kinds::BUILD_ERROR, error, None, None));
            }
            if ready {
                self.look_after_tab().await;
            } else if let Some(url) = self.answering(started.elapsed()).await {
                self.become_ready(url).await;
                ready = true;
            }
        }
    }

    /// After a run ended by itself: start again, or give up with a note.
    async fn after_end(&mut self, ending: Ending) -> Next {
        if ending.gone {
            // An adopted job the tools plugin no longer has: nothing runs it.
            self.set(status::STOPPED, None);
            return self.idle().await;
        }
        let tail = self.reader.tail();
        if self.record.preview.stamped && !ending.was_ready {
            // The stamping configuration may be what stopped it: once more, as the project wrote it.
            self.stamping = false;
            self.stamp_off = true;
            return Next::Again;
        }
        if ending.exit_code == Some(127) {
            // The program the shell named; the command's own only when the output names none.
            let own = self.record.preview.command.split_whitespace().find(|word| !word.contains('=')).unwrap_or("the command").to_owned();
            let note = match self.reader.not_found().filter(|program| *program != own) {
                Some(program) => format!(
                    "`{}` needs the program `{program}`, which was not found. Install what the project needs (its packages), or say once in the chat how you start the app.",
                    self.record.preview.command
                ),
                None => format!("The program `{own}` is not installed on this computer. Install it, or say once in the chat how you start the app."),
            };
            self.set(status::FAILED, Some(note));
            return self.idle().await;
        }
        let code = ending.exit_code.map(|code| format!(" (exit code {code})")).unwrap_or_default();
        self.report(event(event_kinds::CRASH, format!("The server stopped by itself{code}. Its last lines:\n{tail}"), None, None));
        self.quick = if ending.was_ready && ending.ran >= QUICK { 1 } else { self.quick + 1 };
        if self.quick >= QUICK_CRASHES {
            let note = format!("It stops soon after it starts ({} times in a row). The last lines it printed:\n{tail}", self.quick);
            self.set(status::FAILED, Some(note));
            return self.idle().await;
        }
        let pause = PAUSES[(self.quick.saturating_sub(1) as usize).min(PAUSES.len() - 1)];
        self.set(status::STARTING, Some(format!("It stopped; it starts again in {} s.", pause.as_secs())));
        tokio::select! {
            _ = tokio::time::sleep(pause) => {}
            control = self.control.recv() => match control {
                Some(Control::Restart(plan)) => {
                    if plan.is_some() {
                        self.plan = plan;
                    }
                    self.quick = 0;
                    return Next::Again;
                }
                Some(Control::Stop(done)) => return Next::Stop(Some(done)),
                None => return Next::Stop(None),
            },
        }
        self.report(event(event_kinds::RESTART, format!("Started again after it stopped ({} in a row).", self.quick), None, None));
        Next::Again
    }
}
