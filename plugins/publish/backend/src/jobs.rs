//! A publish, a roll back or an unpublish as it goes: its steps in plain words, each step's
//! command run as a background job of the tools plugin (`tools.run {background: true}`), its last
//! printed line shown while it runs, every change told to the manager (which answers
//! `publish.job.get`) and published as `publish.changed`, every step's end appended to stream
//! `publish.events`.
//!
//! A step's command is a shell script. A token reaches it through a lookup line the script makes
//! when it runs (`secrets::export_line`); the script never holds a value. What a step does on a
//! remote machine is said in its `detail`, in plain words a person reads.

use crate::service::{Core, Msg};
use cc_protocol::contracts::now_ms;
use cc_protocol::contracts::publish::{Changed, Failure, Finding, JobStep, PublishJob, job_state, topics};
use cc_protocol::contracts::tools::{ArtifactResult, JobStatus, RunResult};
use cc_protocol::{codes, parse_params, to_value};
use serde_json::{Map, Value, json};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// Between two looks at a running step.
const LOOK: Duration = Duration::from_millis(500);
/// The lines of a failed step's output its failure shows.
const FAILED_LINES: usize = 30;
/// What a step's output keeps in memory at most (its whole output stays the tools plugin's).
const KEPT_BYTES: usize = 8 << 20;

pub struct Work {
    core: Arc<Core>,
    pub job: PublishJob,
}

/// A step that did not end well: why, in plain words, with the lines that say so.
#[derive(Debug, Clone)]
pub struct StepFailed {
    pub text: String,
    pub tail: String,
}

impl Work {
    pub fn new(core: Arc<Core>, action: &str, project_id: &str, target_id: &str, steps: &[(&str, &str)]) -> Self {
        let job = PublishJob {
            id: uuid::Uuid::new_v4().to_string(),
            state: job_state::RUNNING.to_owned(),
            started: now_ms(),
            text: String::new(),
            action: action.to_owned(),
            project_id: project_id.to_owned(),
            target_id: target_id.to_owned(),
            steps: steps
                .iter()
                .map(|(id, title)| JobStep { id: (*id).to_owned(), title: (*title).to_owned(), state: job_state::WAITING.to_owned(), ..JobStep::default() })
                .collect(),
            ..PublishJob::default()
        };
        let work = Self { core, job };
        work.tell();
        work
    }

    pub fn id(&self) -> String {
        self.job.id.clone()
    }

    /// Tell the manager and the window.
    fn tell(&self) {
        self.core.tell(Msg::Job(Box::new(self.job.clone())));
        let change = Changed {
            project_id: self.job.project_id.clone(),
            what: "job".to_owned(),
            job_id: Some(self.job.id.clone()),
            deployment_id: self.job.deployment_id.clone(),
            state: Some(self.job.state.clone()),
        };
        if let Ok(value) = to_value(&change) {
            self.core.frame.publish(topics::CHANGED, value);
        }
    }

    fn step(&mut self, id: &str) -> Option<&mut JobStep> {
        self.job.steps.iter_mut().find(|step| step.id == id)
    }

    /// Append the step's change to the stream (not waited for).
    fn record(&self, id: &str, state: &str, text: &str) {
        let core = self.core.clone();
        let (job, project, target, deployment) = (self.job.id.clone(), self.job.project_id.clone(), self.job.target_id.clone(), self.job.deployment_id.clone());
        let (id, state, text) = (id.to_owned(), state.to_owned(), text.to_owned());
        tokio::spawn(async move {
            if let Err(error) = core.store.event(&job, &project, &target, deployment.as_deref(), "step", &id, &state, &text).await {
                tracing::warn!("publish: a step of {job} was not kept: {}", error.message);
            }
        });
    }

    pub fn set_deployment(&mut self, deployment_id: &str) {
        self.job.deployment_id = Some(deployment_id.to_owned());
        self.tell();
    }

    /// One more step, after the ones planned (a server that needs Docker installed first).
    pub fn add_step(&mut self, id: &str, title: &str, before: Option<&str>) {
        let step = JobStep { id: id.to_owned(), title: title.to_owned(), state: job_state::WAITING.to_owned(), ..JobStep::default() };
        match before.and_then(|before| self.job.steps.iter().position(|s| s.id == before)) {
            Some(at) => self.job.steps.insert(at, step),
            None => self.job.steps.push(step),
        }
        self.tell();
    }

    pub fn start(&mut self, id: &str, detail: Option<String>) {
        if let Some(step) = self.step(id) {
            step.state = job_state::RUNNING.to_owned();
            step.detail = detail;
            step.line = None;
            step.started_ms = Some(now_ms());
        }
        self.tell();
    }

    pub fn line(&mut self, id: &str, line: &str) {
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        if let Some(step) = self.step(id)
            && step.line.as_deref() != Some(line)
        {
            step.line = Some(line.chars().take(240).collect());
            self.tell();
        }
    }

    pub fn done(&mut self, id: &str, line: Option<&str>) {
        if let Some(step) = self.step(id) {
            step.state = job_state::DONE.to_owned();
            step.line = line.map(str::to_owned);
            step.ended_ms = Some(now_ms());
        }
        self.record(id, job_state::DONE, line.unwrap_or(""));
        self.tell();
    }

    pub fn skip(&mut self, id: &str, why: &str) {
        if let Some(step) = self.step(id) {
            step.state = job_state::SKIPPED.to_owned();
            step.line = Some(why.to_owned());
            step.ended_ms = Some(now_ms());
        }
        self.tell();
    }

    pub fn fail_step(&mut self, id: &str, why: &str) {
        if let Some(step) = self.step(id) {
            step.state = job_state::FAILED.to_owned();
            step.line = Some(why.chars().take(400).collect());
            step.ended_ms = Some(now_ms());
        }
        self.record(id, job_state::FAILED, why);
        self.tell();
    }

    /// The job ended well.
    pub fn finish(&mut self, url: Option<String>, text: &str, warnings: Vec<Finding>) {
        self.job.state = job_state::DONE.to_owned();
        self.job.ended = Some(now_ms());
        self.job.url = url;
        self.job.text = text.to_owned();
        self.job.warnings = warnings;
        for step in &mut self.job.steps {
            if step.state == job_state::WAITING {
                step.state = job_state::SKIPPED.to_owned();
            }
        }
        self.record("", job_state::DONE, text);
        self.tell();
    }

    /// The job ended with a failure: what failed and its next step.
    pub fn fail(&mut self, failure: Failure) {
        for step in &mut self.job.steps {
            if step.state == job_state::RUNNING {
                step.state = job_state::FAILED.to_owned();
                step.ended_ms = Some(now_ms());
            }
        }
        self.job.state = job_state::FAILED.to_owned();
        self.job.ended = Some(now_ms());
        self.job.text = format!("{} {}", failure.text, failure.next);
        self.record("", job_state::FAILED, &self.job.text.clone());
        self.job.failure = Some(failure);
        self.tell();
    }

    /// Run `script` in `cwd` as the step `id`'s command; its whole output when it ends with 0,
    /// else why. `env` holds no secret value (a token comes through a lookup line in the script).
    pub async fn sh(&mut self, id: &str, cwd: &Path, script: &str, env: &[(&str, String)]) -> Result<String, StepFailed> {
        let core = self.core.clone();
        run_job(&core, cwd, script, env, &mut |line: &str| self.line(id, line)).await
    }
}

/// Run `script` in `cwd` as a background job of the tools plugin, telling `on_line` the last line
/// it printed as it goes; its whole output when it ends with 0, else why.
pub async fn run_job(core: &Core, cwd: &Path, script: &str, env: &[(&str, String)], on_line: &mut (dyn FnMut(&str) + Send)) -> Result<String, StepFailed> {
    let env: Map<String, Value> = env.iter().map(|(name, value)| ((*name).to_owned(), Value::String(value.clone()))).collect();
    let script = format!("set -eo pipefail\n{script}");
    let params = json!({ "workspace": cwd.to_string_lossy(), "command": script, "background": true, "env": env });
    let started: RunResult = core.frame.call("tools.run", params).await.and_then(parse_params).map_err(|error| StepFailed { text: format!("The command could not start: {}.", error.message.trim_end_matches('.')), tail: String::new() })?;
    let Some(job_id) = started.job_id.filter(|job| !job.is_empty()) else {
        // Answered in the foreground (a quick command).
        return if started.exit_code == Some(0) { Ok(started.output) } else { Err(StepFailed { text: "The command failed.".to_owned(), tail: last_lines(&started.output, FAILED_LINES) }) };
    };
    let mut consumed: u64 = 0;
    let mut output = String::new();
    loop {
        tokio::time::sleep(LOOK).await;
        let state = match core.frame.call("tools.job.status", json!({ "job_id": job_id })).await.and_then(parse_params::<JobStatus>) {
            Ok(state) => Some(state),
            Err(error) if error.code == codes::NOT_FOUND => None,
            // The tools plugin is away for a moment (a swap): look again.
            Err(_) => continue,
        };
        let running = state.as_ref().is_some_and(|state| state.state == "running");
        if let Ok(read) = read_output(core, &job_id, consumed).await {
            let mut lines: Vec<&str> = read.data.split_inclusive('\n').collect();
            if running && lines.last().is_some_and(|line| !line.ends_with('\n')) {
                lines.pop();
            }
            for line in &lines {
                consumed += 1;
                if output.len() < KEPT_BYTES {
                    output.push_str(line);
                }
            }
            if let Some(last) = lines.iter().rev().map(|line| plain(line)).find(|line| !line.trim().is_empty()) {
                on_line(&last);
            }
        }
        if running {
            continue;
        }
        let code = state.as_ref().and_then(|state| state.exit_code);
        return match code {
            Some(0) => Ok(output),
            _ => Err(StepFailed {
                text: match (code, state.is_none()) {
                    (_, true) => "The command was lost (the tools plugin restarted).".to_owned(),
                    (Some(127), _) => "A program this step needs is not installed on this computer.".to_owned(),
                    (Some(code), _) => format!("The command stopped with exit code {code}."),
                    (None, _) => "The command was stopped.".to_owned(),
                },
                tail: last_lines(&output, FAILED_LINES),
            }),
        };
    }
}

pub(crate) async fn read_output(core: &Core, job_id: &str, after: u64) -> Result<ArtifactResult, cc_protocol::RpcError> {
    let answer = core.frame.call("tools.artifact", json!({ "id": job_id, "range": format!("{}-", after + 1) })).await?;
    let mut result: ArtifactResult = parse_params(answer)?;
    if result.encoding != "utf8" {
        result.data = String::new();
    }
    Ok(result)
}

/// A line without colour codes and carriage-return progress (the last frame of it).
pub fn plain(line: &str) -> String {
    let line = line.trim_end_matches(['\n', '\r']);
    let line = line.rsplit('\r').next().unwrap_or(line);
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for next in chars.by_ref() {
                    if next.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// The last `n` lines of `text`, plain.
pub fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<String> = text.lines().map(plain).filter(|line| !line.trim().is_empty()).collect();
    let from = lines.len().saturating_sub(n);
    lines[from..].join("\n")
}
