//! Comparisons (docs/FRONTIER-COMPARE.md): a frontier agent's task done again by the local model
//! from the same start, and a report that puts the two runs side by side, so the place where the
//! local model went another way, and the text it saw last before it, can be found and the cue
//! fixed (the lens in AGENTS.md).
//!
//! - **Capture.** A frontier agent's run on a task starts and ends with a checkpoint of the
//!   project folder (`vcs.checkpoint`: a shadow repository, the person's `.git` is not touched).
//!   A `Capture` node keeps both, and whether another session or the person changed files while
//!   it ran (`alone`).
//! - **A try.** The start checkpoint is exported as a repository of its own into
//!   `<home>/compare/<id>/try-<n>/<project folder name>` and opened as a project; the task is
//!   copied there (title, brief, plan, touches, checks) and a local agent of the same name does
//!   it. Its session carries the replay note (`purpose: replay`, `arm: compare`): it is never
//!   learned from, nothing in it waits for an approval, and every prompt it sends the model is
//!   written to `prompts/try-<n>/` (the chat flow's `llm.rs`).
//! - **The report.** When the try's agent ends, `compare.md` is written in the comparison's folder
//!   from both journals, both tasks and both diffs: the outcome, then structural facts, then both
//!   runs step by step with a link to the prompt before each local step.
//! - **The judge.** On request, a frontier agent that only reads takes the report and the prompts
//!   and answers in [`judge_schema`]; its answer is added to the report.
//!
//! ```text
//! (:Capture {key: <agent session>, project_id, agent, task_id, worker, root, start_checkpoint,
//!     end_checkpoint, started_ms, ended_ms, outcome, alone})-[:OF]->(:Session)
//! (:Comparison {key: id, project_id, agent, session_id, worker, title, status, detail, folder,
//!     report, tries, judge, local_sessions, created_ms})-[:OF]->(:Session)   -[:BY]->(:Session)
//! ```
//!
//! The folders, the prompts and the report are files (bytes); the nodes name them.

use crate::host::Host;
use cc_protocol::RpcError;
use cc_protocol::contracts::agents::Comparison;
use cc_protocol::contracts::frame::{JournalEntry, Project, kinds, methods as frame_methods};
use cc_protocol::contracts::memory::{AgentRecord, GraphEdge, GraphLayer, GraphNode, GraphPutParams, GraphQueryResult, GraphRef, GraphRetireParams, MachineInfo, Task, check_kinds, methods as memory_methods};
use cc_protocol::contracts::now_ms;
use cc_protocol::contracts::tools::{TimelineResult, methods as tools_methods};
use cc_protocol::contracts::vcs::{Checkpoint, CheckpointExportResult, Diff, methods as vcs_methods};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

const CAPTURE: &str = "Capture";
const COMPARISON: &str = "Comparison";
/// The replay note's arm that marks a comparison's local session (the chat flow reads it).
pub const ARM: &str = "compare";
/// The report's file name in a comparison's folder.
pub const REPORT: &str = "compare.md";
/// The judge's answer, as text, in a comparison's folder.
const JUDGE: &str = "judge.md";

// ---- the graph ---------------------------------------------------------------------------------

fn node(label: &str, key: &str, props: Map<String, Value>) -> GraphNode {
    GraphNode { label: label.to_owned(), key: key.to_owned(), props, temporal: Map::new() }
}

fn edge(from: &GraphNode, rel: &str, label: &str, key: &str) -> GraphEdge {
    GraphEdge { from: GraphRef { label: from.label.clone(), key: from.key.clone() }, rel: rel.to_owned(), to: GraphRef { label: label.to_owned(), key: key.to_owned() }, props: Map::new(), temporal: Map::new() }
}

fn props(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

async fn put(host: &Host, nodes: Vec<GraphNode>, edges: Vec<GraphEdge>) -> Result<(), RpcError> {
    let params = GraphPutParams { nodes, edges, layer: GraphLayer::Workspace, at_ms: None };
    host.call(memory_methods::GRAPH_PUT, serde_json::to_value(params).map_err(|error| RpcError::internal(error.to_string()))?).await.map(|_| ())
}

/// The memory plugin's refusal of an edge whose end is not stored (its `graphapi.rs`).
fn names_unstored(error: &RpcError, label: &str, key: &str) -> bool {
    error.code == cc_protocol::codes::INVALID_PARAMS && error.message.contains(&format!("names {label}:{key}, which is neither in this batch nor stored"))
}

/// Put `node` with an edge to a session; a session the graph does not hold puts it on this Mac.
async fn put_on_session(host: &Host, node: GraphNode, rel: &str, session_id: &str) -> Result<(), RpcError> {
    match put(host, vec![node.clone()], vec![edge(&node, rel, "Session", session_id)]).await {
        Ok(()) => Ok(()),
        Err(error) if names_unstored(&error, "Session", session_id) => {
            let machine: MachineInfo = host.get(memory_methods::GRAPH_MACHINE, json!({})).await?;
            let on = edge(&node, "ON", "Machine", &machine.key);
            put(host, vec![self::node("Machine", &machine.key, Map::new()), node], vec![on]).await
        }
        Err(error) => Err(error),
    }
}

/// A link from a stored node to a session; a session the graph does not hold is left out.
async fn link_session(host: &Host, from: &GraphNode, rel: &str, session_id: &str) {
    match put(host, Vec::new(), vec![edge(from, rel, "Session", session_id)]).await {
        Err(error) if !names_unstored(&error, "Session", session_id) => tracing::debug!(error = %error.message, "the comparison's link was not stored"),
        _ => {}
    }
}

async fn nodes(host: &Host, cypher: &str, params: Value) -> Result<Vec<Map<String, Value>>, RpcError> {
    let result: GraphQueryResult = host.get(memory_methods::GRAPH_QUERY, json!({"cypher": cypher, "params": params, "limit": 5000})).await?;
    Ok(result.rows.into_iter().filter_map(|row| row.into_iter().next()?.get("properties").and_then(Value::as_object).cloned()).collect())
}

fn text_prop<'a>(props: &'a Map<String, Value>, name: &str) -> &'a str {
    props.get(name).and_then(Value::as_str).unwrap_or("")
}

fn u64_prop(props: &Map<String, Value>, name: &str) -> u64 {
    props.get(name).and_then(|value| value.as_u64().or_else(|| value.as_f64().map(|f| f.max(0.0) as u64))).unwrap_or(0)
}

fn str_field<'a>(data: &'a Value, field: &str) -> &'a str {
    data.get(field).and_then(Value::as_str).unwrap_or("")
}

// ---- capture -----------------------------------------------------------------------------------

/// A frontier agent's capture: its live `Capture` node.
pub async fn capture(host: &Host, session_id: &str) -> Option<Map<String, Value>> {
    nodes(host, "MATCH (c:Capture {key: $key}) WHERE c.ended_ms IS NULL RETURN c", json!({"key": session_id})).await.ok()?.into_iter().next()
}

/// Before a frontier agent's run on its task: the start of the files, once per agent (a run that
/// goes on after a question keeps the first start). Returns when this run started.
pub async fn capture_start(host: &Host, record: &AgentRecord, task: &Task, root: &str) -> u64 {
    let started_ms = now_ms();
    let Some(session_id) = record.session_id.as_deref() else { return started_ms };
    if capture(host, session_id).await.is_some_and(|found| !text_prop(&found, "start_checkpoint").is_empty()) {
        return started_ms;
    }
    let label = format!("frontier start: {} (@{})", task.title, record.name);
    let checkpoint: Checkpoint = match host.get(vcs_methods::CHECKPOINT, json!({"root": root, "label": label})).await {
        Ok(checkpoint) => checkpoint,
        Err(error) => {
            tracing::warn!(error = %error.message, agent = %record.name, "the frontier run's start was not captured; it cannot be compared");
            return started_ms;
        }
    };
    let capture = node(
        CAPTURE,
        session_id,
        props(json!({
            "project_id": record.project_id, "agent": record.name, "task_id": task.id, "worker": record.worker, "root": root,
            "start_checkpoint": checkpoint.id, "started_ms": started_ms, "alone": true,
        })),
    );
    if let Err(error) = put_on_session(host, capture, "OF", session_id).await {
        tracing::warn!(error = %error.message, agent = %record.name, "the frontier run's start was not recorded");
    }
    started_ms
}

/// After a frontier agent's run: the files as it left them, how it ended, and whether anyone
/// else changed files in the folder while it ran.
pub async fn capture_end(host: &Host, record: &AgentRecord, root: &str, outcome: &str, run_started_ms: u64) {
    let Some(session_id) = record.session_id.as_deref() else { return };
    let Some(found) = capture(host, session_id).await else { return };
    let label = format!("frontier end: @{} ({outcome})", record.name);
    let checkpoint: Checkpoint = match host.get(vcs_methods::CHECKPOINT, json!({"root": root, "label": label})).await {
        Ok(checkpoint) => checkpoint,
        Err(error) => {
            tracing::warn!(error = %error.message, agent = %record.name, "the frontier run's end was not captured");
            return;
        }
    };
    let others = match host.get::<TimelineResult>(tools_methods::TIMELINE, json!({"workspace": root, "since_ms": run_started_ms})).await {
        Ok(timeline) => timeline.records.iter().any(|step| !step.files.is_empty() && step.session_id.as_deref() != Some(session_id) && step.label != "baseline"),
        Err(_) => false,
    };
    let alone = found.get("alone").and_then(Value::as_bool).unwrap_or(true) && !others;
    let update = node(CAPTURE, session_id, props(json!({"end_checkpoint": checkpoint.id, "ended_at_ms": now_ms(), "outcome": outcome, "alone": alone})));
    if let Err(error) = put(host, vec![update], Vec::new()).await {
        tracing::warn!(error = %error.message, agent = %record.name, "the frontier run's end was not recorded");
    }
}

// ---- comparisons -------------------------------------------------------------------------------

fn comparison_of(props: &Map<String, Value>) -> Comparison {
    Comparison {
        id: text_prop(props, "key").to_owned(),
        project_id: text_prop(props, "project_id").to_owned(),
        agent: text_prop(props, "agent").to_owned(),
        session_id: text_prop(props, "session_id").to_owned(),
        worker: text_prop(props, "worker").to_owned(),
        title: text_prop(props, "title").to_owned(),
        status: text_prop(props, "status").to_owned(),
        detail: text_prop(props, "detail").to_owned(),
        folder: text_prop(props, "folder").to_owned(),
        report: text_prop(props, "report").to_owned(),
        tries: u64_prop(props, "tries") as u32,
        judge: { let judge = text_prop(props, "judge"); if judge.is_empty() { "none".to_owned() } else { judge.to_owned() } },
        created_ms: u64_prop(props, "created_ms"),
        updated_ms: u64_prop(props, "last_ms").max(u64_prop(props, "created_ms")),
    }
}

/// The live comparisons, newest first (of one project of frontier agents, or all).
pub async fn list(host: &Host, project_id: Option<&str>) -> Result<Vec<Comparison>, RpcError> {
    let found = match project_id {
        Some(project) => nodes(host, "MATCH (c:Comparison) WHERE c.ended_ms IS NULL AND c.project_id = $project RETURN c ORDER BY c.created_ms DESC", json!({"project": project})).await?,
        None => nodes(host, "MATCH (c:Comparison) WHERE c.ended_ms IS NULL RETURN c ORDER BY c.created_ms DESC", json!({})).await?,
    };
    Ok(found.iter().map(comparison_of).collect())
}

async fn props_of(host: &Host, id: &str) -> Result<Map<String, Value>, RpcError> {
    nodes(host, "MATCH (c:Comparison {key: $key}) WHERE c.ended_ms IS NULL RETURN c", json!({"key": id}))
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| RpcError::not_found(format!("no comparison `{id}`")))
}

pub async fn get(host: &Host, id: &str) -> Result<Comparison, RpcError> {
    Ok(comparison_of(&props_of(host, id).await?))
}

/// Change a comparison's properties; the comparison as it is now.
pub async fn set(host: &Host, id: &str, fields: Value) -> Result<Comparison, RpcError> {
    put(host, vec![node(COMPARISON, id, props(fields))], Vec::new()).await?;
    get(host, id).await
}

/// The comparison a local try's session belongs to.
pub async fn of_local_session(host: &Host, session_id: &str) -> Option<Comparison> {
    let found = nodes(host, "MATCH (c:Comparison) WHERE c.ended_ms IS NULL AND $session IN c.local_sessions RETURN c", json!({"session": session_id})).await.ok()?;
    found.first().map(comparison_of)
}

/// A new comparison of a finished frontier agent: checked, its folder made with the frontier's
/// start and end (`frontier/`, one commit each), recorded. The first try is the caller's.
pub async fn begin(host: &Host, home: &Path, record: &AgentRecord) -> Result<Comparison, RpcError> {
    if !cc_protocol::contracts::agents::workers::frontier(&record.worker) {
        return Err(RpcError::invalid_params(format!("@{} is the local model's agent; only a frontier agent's run is compared", record.name)));
    }
    if matches!(record.status.as_str(), "working" | "waiting") {
        return Err(RpcError::invalid_params(format!("@{} is still working; compare it when it has ended", record.name)));
    }
    let session_id = record.session_id.clone().ok_or_else(|| RpcError::invalid_params(format!("@{} has no session", record.name)))?;
    let task_id = record.task_id.clone().ok_or_else(|| RpcError::invalid_params(format!("@{} has no task", record.name)))?;
    let captured = capture(host, &session_id).await.ok_or_else(|| RpcError::invalid_params(format!("@{}'s start was not captured (its run began before captures, or the checkpoint failed)", record.name)))?;
    let start = text_prop(&captured, "start_checkpoint").to_owned();
    if start.is_empty() {
        return Err(RpcError::invalid_params(format!("@{}'s start was not captured", record.name)));
    }
    let root = text_prop(&captured, "root").to_owned();
    let task: Task = host.get(memory_methods::TASK_GET, json!({"id": task_id})).await?;
    let id = format!("cmp-{}-{}", now_ms(), &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let folder = home.join("compare").join(&id);
    std::fs::create_dir_all(&folder).map_err(|error| RpcError::internal(format!("cannot create {}: {error}", folder.display())))?;
    let mut checkpoints = vec![json!({"root": root, "id": start})];
    let end = text_prop(&captured, "end_checkpoint").to_owned();
    if !end.is_empty() {
        checkpoints.push(json!({"root": root, "id": end}));
    }
    let exported: CheckpointExportResult = host
        .get(vcs_methods::CHECKPOINT_EXPORT, json!({"into": folder.join("frontier"), "checkpoints": checkpoints}))
        .await
        .inspect_err(|_| {
            let _ = std::fs::remove_dir_all(&folder);
        })?;
    let created_ms = now_ms();
    let comparison = node(
        COMPARISON,
        &id,
        props(json!({
            "project_id": record.project_id, "agent": record.name, "session_id": session_id, "worker": record.worker, "title": task.title,
            "task_id": task.id, "root": root, "start_checkpoint": start, "end_checkpoint": end, "alone": captured.get("alone").cloned().unwrap_or(json!(true)),
            "frontier_commits": exported.commits, "status": "running", "detail": "", "folder": folder.to_string_lossy(), "report": "",
            "tries": 0, "judge": "none", "created_ms": created_ms,
        })),
    );
    put_on_session(host, comparison, "OF", &session_id).await?;
    get(host, &id).await
}

/// What a new try is made of: its folder (a project now), the task copied there, where its
/// prompts go, and its number.
pub struct TryPlan {
    pub number: u32,
    pub project: Project,
    pub task_id: String,
    pub dump: PathBuf,
}

/// The next try's folder and project, and the frontier agent's task copied into it.
pub async fn prepare_try(host: &Host, id: &str) -> Result<TryPlan, RpcError> {
    let found = props_of(host, id).await?;
    let number = u64_prop(&found, "tries") as u32 + 1;
    let folder = PathBuf::from(text_prop(&found, "folder"));
    let root = text_prop(&found, "root").to_owned();
    // The project's own folder name, so the try reads as the same project to the model.
    let name = Path::new(&root).file_name().map(|name| name.to_string_lossy().into_owned()).filter(|name| !name.is_empty()).unwrap_or_else(|| "project".to_owned());
    let dir = folder.join(format!("try-{number}")).join(name);
    let exported: CheckpointExportResult = host.get(vcs_methods::CHECKPOINT_EXPORT, json!({"into": dir, "checkpoints": [{"root": root, "id": text_prop(&found, "start_checkpoint")}]})).await?;
    let project: Project = host.get(frame_methods::PROJECT_OPEN, json!({"root": exported.path})).await?;
    let original: Task = host.get(memory_methods::TASK_GET, json!({"id": text_prop(&found, "task_id")})).await?;
    // The checks run from the try's folder: a path in them into the person's folder is turned
    // into one into the copy, so a check never reads or changes the person's files.
    let mut contract = original.contract.clone();
    for check in contract.checks.iter_mut().filter(|check| check.kind == "command") {
        let rooted = cc_protocol::checks::rooted(&check.spec, &[root.as_str()]);
        check.spec = rooted.replace(root.as_str(), &exported.path);
    }
    contract.checks.retain(|check| check.kind != check_kinds::SCREEN);
    let task: Task = host
        .get(
            memory_methods::TASK_CREATE,
            json!({
                "project_id": project.id, "title": original.title, "brief": original.brief, "plan": original.plan, "contract": contract,
                "touches": original.touches, "effort": original.effort, "worker": "local",
            }),
        )
        .await?;
    let dump = folder.join("prompts").join(format!("try-{number}"));
    std::fs::create_dir_all(&dump).map_err(|error| RpcError::internal(format!("cannot create {}: {error}", dump.display())))?;
    let _ = set(host, id, json!({"start_commit": exported.commits.first().cloned().unwrap_or_default()})).await;
    Ok(TryPlan { number, project, task_id: task.id, dump })
}

/// The replay note a try's session starts with (the chat flow reads `arm` and `dump`).
pub fn note(id: &str, plan: &TryPlan) -> Value {
    json!({"text": "", "purpose": "replay", "host_message": false, "arm": ARM, "lesson": "", "lesson_text": "", "comparison": id, "try": plan.number, "dump": plan.dump.to_string_lossy()})
}

/// A try's agent has started: the comparison counts it and knows its session.
pub async fn tried(host: &Host, id: &str, number: u32, session_id: &str, project_id: &str) -> Result<Comparison, RpcError> {
    let found = props_of(host, id).await?;
    let mut sessions: Vec<String> = found.get("local_sessions").and_then(Value::as_array).map(|list| list.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
    sessions.push(session_id.to_owned());
    let mut projects: Vec<String> = found.get("try_projects").and_then(Value::as_array).map(|list| list.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
    projects.push(project_id.to_owned());
    let compared = set(host, id, json!({"tries": number, "status": "running", "detail": "", "local_sessions": sessions, "try_projects": projects})).await?;
    link_session(host, &node(COMPARISON, id, Map::new()), "BY", session_id).await;
    Ok(compared)
}

/// The projects a comparison opened (its tries' folders, and its judge's).
pub async fn projects(host: &Host, id: &str) -> Vec<String> {
    let Ok(found) = props_of(host, id).await else { return Vec::new() };
    let mut out: Vec<String> = found.get("try_projects").and_then(Value::as_array).map(|list| list.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
    let judge = text_prop(&found, "judge_project");
    if !judge.is_empty() {
        out.push(judge.to_owned());
    }
    out
}

/// Retire a comparison (its folder is the caller's to remove).
pub async fn retire(host: &Host, id: &str) -> Result<(), RpcError> {
    let params = GraphRetireParams { refs: vec![GraphRef { label: COMPARISON.to_owned(), key: id.to_owned() }], reason: Some("deleted".to_owned()), at_ms: None };
    host.call(memory_methods::GRAPH_RETIRE, serde_json::to_value(params).map_err(|error| RpcError::internal(error.to_string()))?).await.map(|_| ())
}

// ---- the report --------------------------------------------------------------------------------

/// One side's run, read from its journal.
struct Side {
    first_message: String,
    steps: Vec<Step>,
    /// The run's own report: its outcome and summary (the last status with a result).
    outcome: String,
    summary: String,
    tool_calls: u32,
    /// Files it read, edited (by any tool's path argument).
    read: BTreeSet<String>,
    questions: Vec<String>,
    steers: Vec<String>,
}

struct Step {
    /// The model call's step (the local side's prompt files are named by it).
    step: Option<u64>,
    line: String,
}

/// The first sentence of a text, on one line.
fn first_sentence(text: &str) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let end = flat.char_indices().find(|(index, c)| matches!(c, '.' | '?' | '!') && flat[index + c.len_utf8()..].starts_with(' ')).map(|(index, c)| index + c.len_utf8());
    match end {
        Some(end) => flat[..end].to_owned(),
        None => flat,
    }
}

fn first_line(text: &str) -> String {
    text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("").to_owned()
}

/// What a tool call acts on, from its arguments.
fn target(args: &Value) -> String {
    for field in ["path", "file", "command", "cmd", "query", "q", "pattern", "symbol", "name", "url", "text", "question"] {
        if let Some(value) = args.get(field) {
            let text = match value {
                Value::String(text) => text.clone(),
                Value::Array(items) => items.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "),
                other => other.to_string(),
            };
            if !text.trim().is_empty() {
                return first_line(&text);
            }
        }
    }
    if let Some(paths) = args.get("paths").and_then(Value::as_array) {
        return paths.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ");
    }
    match args {
        Value::Object(map) if !map.is_empty() => map.keys().cloned().collect::<Vec<_>>().join(", "),
        Value::String(text) => first_line(text),
        _ => String::new(),
    }
}

/// The paths a tool call names.
fn paths(args: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for field in ["path", "file"] {
        if let Some(path) = args.get(field).and_then(Value::as_str).filter(|path| !path.trim().is_empty()) {
            out.push(path.trim().trim_start_matches("./").to_owned());
        }
    }
    if let Some(list) = args.get("paths").and_then(Value::as_array) {
        out.extend(list.iter().filter_map(Value::as_str).map(|path| path.trim().trim_start_matches("./").to_owned()));
    }
    out
}

fn side(entries: &[JournalEntry]) -> Side {
    let mut out = Side { first_message: String::new(), steps: Vec::new(), outcome: String::new(), summary: String::new(), tool_calls: 0, read: BTreeSet::new(), questions: Vec::new(), steers: Vec::new() };
    let results: BTreeMap<&str, &JournalEntry> = entries.iter().filter(|entry| entry.kind == kinds::TOOL_RESULT).map(|entry| (str_field(&entry.data, "call_id"), entry)).collect();
    let mut thought = String::new();
    let mut seen_first = false;
    for entry in entries {
        let data = &entry.data;
        match entry.kind.as_str() {
            kind if kind == kinds::USER_MESSAGE => {
                let text = str_field(data, "text").trim().to_owned();
                if !seen_first {
                    out.first_message = text;
                    seen_first = true;
                } else if !text.is_empty() {
                    out.steers.push(text.clone());
                    out.steps.push(Step { step: None, line: format!("message in: {}", first_sentence(&text)) });
                }
            }
            kind if kind == kinds::REASONING => {
                let text = str_field(data, "text");
                if !text.trim().is_empty() {
                    thought = first_sentence(text);
                }
            }
            kind if kind == kinds::ASSISTANT_MESSAGE => {
                let text = str_field(data, "text");
                if !text.trim().is_empty() {
                    out.steps.push(Step { step: data.get("step").and_then(Value::as_u64), line: format!("says: {}", first_sentence(text)) });
                }
            }
            kind if kind == kinds::ROUTE => {
                let route = str_field(data, "route");
                let stage = str_field(data, "stage");
                out.steps.push(Step { step: data.get("step").and_then(Value::as_u64), line: format!("decides ({stage}): {route}") });
            }
            kind if kind == kinds::NOTE && data.get("host_message").and_then(Value::as_bool) == Some(true) => {
                let text = str_field(data, "text");
                if !text.trim().is_empty() {
                    out.steps.push(Step { step: None, line: format!("host note ({}): {}", str_field(data, "purpose"), first_sentence(text)) });
                }
            }
            kind if kind == kinds::TOOL_CALL && data.get("host").and_then(Value::as_bool) != Some(true) => {
                out.tool_calls += 1;
                let tool = str_field(data, "tool");
                let args = data.get("args").cloned().unwrap_or(Value::Null);
                for path in paths(&args) {
                    out.read.insert(path);
                }
                if matches!(tool, "ask_lead") {
                    out.questions.push(target(&args));
                }
                let result = results.get(str_field(data, "call_id"));
                let verdict = match result {
                    Some(result) if result.data.get("ok").and_then(Value::as_bool) == Some(false) => format!("failed: {}", first_line(str_field(&result.data, "output"))),
                    Some(_) => "ok".to_owned(),
                    None => "no result".to_owned(),
                };
                let intent = str_field(data, "intent").trim();
                let why = if !intent.is_empty() { intent.to_owned() } else { std::mem::take(&mut thought) };
                thought.clear();
                let mut line = format!("{tool} `{}` — {verdict}", target(&args));
                if !why.is_empty() {
                    let _ = write!(line, " — {why}");
                }
                out.steps.push(Step { step: data.get("step").and_then(Value::as_u64), line });
            }
            kind if kind == kinds::STATUS => {
                if let Some(result) = data.get("result").filter(|result| result.is_object()) {
                    out.outcome = str_field(result, "outcome").to_owned();
                    out.summary = str_field(result, "summary").trim().to_owned();
                } else if matches!(str_field(data, "state"), "done" | "failed" | "blocked" | "stopped" | "cancelled") {
                    out.outcome = str_field(data, "state").to_owned();
                    let detail = str_field(data, "detail").trim();
                    if !detail.is_empty() {
                        out.summary = detail.to_owned();
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// A diff as unified text.
fn diff_text(diff: &Diff) -> String {
    let mut text = String::new();
    for file in &diff.files {
        let _ = writeln!(text, "--- {} ({}, +{} -{})", file.old_path.as_deref().unwrap_or(&file.path), file.status, file.added, file.removed);
        let _ = writeln!(text, "+++ {}", file.path);
        if file.binary {
            text.push_str("(binary)\n");
            continue;
        }
        if file.truncated {
            text.push_str("(too large to show)\n");
            continue;
        }
        for hunk in &file.hunks {
            let _ = writeln!(text, "{}", hunk.header);
            for line in &hunk.lines {
                let _ = writeln!(text, "{}{}", line.kind, line.text);
            }
        }
    }
    text
}

fn changed(diff: &Option<Diff>) -> Vec<String> {
    diff.as_ref().map(|diff| diff.files.iter().map(|file| file.path.clone()).collect()).unwrap_or_default()
}

fn named_list(items: &[String]) -> String {
    if items.is_empty() { "none".to_owned() } else { items.iter().map(|item| format!("`{item}`")).collect::<Vec<_>>().join(", ") }
}

/// The prompt files of one model step of a try.
fn prompt_files(dump: &Path, step: u64) -> Vec<String> {
    let prefix = format!("{step:04}-");
    let mut found: Vec<String> = std::fs::read_dir(dump)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(&prefix))
        .collect();
    found.sort();
    found
}

/// A try's agent has ended: the report, written over the earlier one (it shows every try's end
/// and the newest try step by step), and the comparison ready.
pub async fn try_ended(host: &Host, local_session: &str) -> Option<Comparison> {
    let compared = of_local_session(host, local_session).await?;
    match write_report(host, &compared.id).await {
        Ok(path) => set(host, &compared.id, json!({"status": "ready", "detail": "", "report": path.to_string_lossy()})).await.ok(),
        Err(error) => {
            tracing::warn!(error = %error.message, comparison = %compared.id, "the comparison's report was not written");
            set(host, &compared.id, json!({"status": "failed", "detail": format!("the report was not written: {}", error.message)})).await.ok()
        }
    }
}

/// One try's end, for the report's outcome table.
struct TryEnd {
    number: usize,
    side: Side,
    task: Option<Task>,
    diff: Option<Diff>,
    dump: PathBuf,
}

/// Write `compare.md` (and add the judge's answer when there is one).
pub async fn write_report(host: &Host, id: &str) -> Result<PathBuf, RpcError> {
    let found = props_of(host, id).await?;
    let folder = PathBuf::from(text_prop(&found, "folder"));
    let frontier_session = text_prop(&found, "session_id").to_owned();
    let frontier_entries = host.journal_read(&frontier_session, 1).await?;
    let frontier = side(&frontier_entries);
    let original: Option<Task> = host.get(memory_methods::TASK_GET, json!({"id": text_prop(&found, "task_id")})).await.ok();
    let commits: Vec<String> = found.get("frontier_commits").and_then(Value::as_array).map(|list| list.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
    let frontier_dir = folder.join("frontier");
    let frontier_diff: Option<Diff> = match commits.get(1) {
        Some(end) => host.get(vcs_methods::DIFF, json!({"root": frontier_dir, "scope": format!("commit:{end}")})).await.ok(),
        None => None,
    };
    let sessions: Vec<String> = found.get("local_sessions").and_then(Value::as_array).map(|list| list.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
    let mut tries: Vec<TryEnd> = Vec::new();
    for (index, session_id) in sessions.iter().enumerate() {
        let number = index + 1;
        let entries = host.journal_read(session_id, 1).await.unwrap_or_default();
        let session = host.session_get(session_id).await.ok();
        let task: Option<Task> = match session.as_ref().and_then(|session| session.task_id.clone()) {
            Some(task_id) => host.get(memory_methods::TASK_GET, json!({"id": task_id})).await.ok(),
            None => None,
        };
        let workspace = session.as_ref().map(|session| session.workspace.clone()).unwrap_or_default();
        let diff: Option<Diff> = if workspace.is_empty() {
            None
        } else {
            // The try's folder is a repository whose one commit is the start.
            let start = host.get::<Value>(vcs_methods::REV, json!({"root": workspace, "rev": "HEAD"})).await.ok().and_then(|rev| rev.get("sha").and_then(Value::as_str).map(str::to_owned));
            match start {
                Some(start) => host.get(vcs_methods::DIFF, json!({"root": workspace, "scope": format!("since:{start}")})).await.ok(),
                None => None,
            }
        };
        tries.push(TryEnd { number, side: side(&entries), task, diff, dump: folder.join("prompts").join(format!("try-{number}")) });
    }
    let alone = found.get("alone").and_then(Value::as_bool).unwrap_or(true);
    let mut out = String::new();
    let title = text_prop(&found, "title");
    let worker = text_prop(&found, "worker");
    let _ = writeln!(out, "# Compare: {title}\n");
    let _ = writeln!(
        out,
        "The frontier agent @{} ({}) did this task in the project; the local model did it again from the files as they were when @{} started, {} time{}.",
        text_prop(&found, "agent"),
        crate::frontier::label(worker),
        text_prop(&found, "agent"),
        tries.len(),
        if tries.len() == 1 { "" } else { "s" }
    );
    if !alone {
        out.push_str("\nWhile the frontier agent worked, another session or the person changed files in the folder: the frontier agent did not see only the start the local model got.\n");
    }
    if text_prop(&found, "end_checkpoint").is_empty() {
        out.push_str("\nThe frontier run's end was not captured: its changes are not shown.\n");
    }
    out.push_str("\nThe local tries ran in a project of their own: it had none of the project's notes or knowledge, and nobody answered its questions.\n");

    let _ = writeln!(out, "\n## The task, as the frontier agent got it\n");
    let _ = writeln!(out, "{}", quote(&frontier.first_message));
    if let Some(task) = &original {
        let checks: Vec<String> = task.contract.checks.iter().filter(|check| check.kind == "command").map(|check| check.spec.clone()).collect();
        let _ = writeln!(out, "\nThe task's checks: {}", named_list(&checks));
    }
    out.push_str("\nThe local model got the same task in its own prompts: the first file of `prompts/try-<n>/` shows how.\n");

    let _ = writeln!(out, "\n## Outcome\n");
    out.push_str("| | Frontier |");
    for end in &tries {
        let _ = write!(out, " Local, try {} |", end.number);
    }
    out.push_str("\n|---|---|");
    for _ in &tries {
        out.push_str("---|");
    }
    let cell = |text: &str| text.replace('|', "\\|").replace('\n', " ");
    let task_cell = |task: &Option<Task>| task.as_ref().map(|task| format!("{}: {}", task.status, task.result.as_deref().unwrap_or("").trim())).unwrap_or_default();
    let _ = write!(out, "\n| Its report | {}: {} |", cell(&frontier.outcome), cell(&frontier.summary));
    for end in &tries {
        let _ = write!(out, " {}: {} |", cell(&end.side.outcome), cell(&end.side.summary));
    }
    let _ = write!(out, "\n| The task after its checks | {} |", cell(&task_cell(&original)));
    for end in &tries {
        let _ = write!(out, " {} |", cell(&task_cell(&end.task)));
    }
    let _ = write!(out, "\n| Tool calls | {} |", frontier.tool_calls);
    for end in &tries {
        let _ = write!(out, " {} |", end.side.tool_calls);
    }
    let frontier_changed = changed(&frontier_diff);
    let _ = write!(out, "\n| Files changed | {} |", cell(&named_list(&frontier_changed)));
    for end in &tries {
        let _ = write!(out, " {} |", cell(&named_list(&changed(&end.diff))));
    }
    out.push('\n');

    if let Some(latest) = tries.last() {
        let local_changed = changed(&latest.diff);
        let _ = writeln!(out, "\n## Facts (try {})\n", latest.number);
        let only_local: Vec<String> = local_changed.iter().filter(|file| !frontier_changed.contains(file)).cloned().collect();
        let only_frontier: Vec<String> = frontier_changed.iter().filter(|file| !local_changed.contains(file)).cloned().collect();
        let unread: Vec<String> = frontier_changed.iter().filter(|file| !latest.side.read.contains(*file)).cloned().collect();
        let _ = writeln!(out, "- Changed by the local model only: {}", named_list(&only_local));
        let _ = writeln!(out, "- Changed by the frontier agent only: {}", named_list(&only_frontier));
        let _ = writeln!(out, "- Changed by the frontier agent and never named by a local tool call: {}", named_list(&unread));
        let mut counts: BTreeMap<&str, u32> = BTreeMap::new();
        for step in latest.side.steps.iter().filter(|step| step.step.is_some()) {
            let call = step.line.split(" — ").next().unwrap_or("");
            *counts.entry(call).or_default() += 1;
        }
        let repeated: Vec<String> = counts.into_iter().filter(|(_, count)| *count > 1).map(|(call, count)| format!("{call} ×{count}")).collect();
        let _ = writeln!(out, "- Local calls repeated with the same target: {}", if repeated.is_empty() { "none".to_owned() } else { repeated.join("; ") });
        let _ = writeln!(out, "- Questions to the lead: frontier {}, local {}", named_list(&frontier.questions), named_list(&latest.side.questions));
        if !frontier.steers.is_empty() {
            let _ = writeln!(out, "- Messages the frontier agent got during its run (the local tries got none): {}", frontier.steers.iter().map(|text| first_sentence(text)).collect::<Vec<_>>().join(" / "));
        }
    }

    if let Ok(judge) = std::fs::read_to_string(folder.join(JUDGE)) {
        let _ = writeln!(out, "\n## The judge\n\n{}", judge.trim());
    }

    let _ = writeln!(out, "\n## Changes\n\n### Frontier\n");
    match &frontier_diff {
        Some(diff) if !diff.files.is_empty() => {
            let _ = writeln!(out, "```diff\n{}```", diff_text(diff));
        }
        Some(_) => out.push_str("No file changed.\n"),
        None => out.push_str("Not captured.\n"),
    }
    if let Some(latest) = tries.last() {
        let _ = writeln!(out, "\n### Local, try {}\n", latest.number);
        match &latest.diff {
            Some(diff) if !diff.files.is_empty() => {
                let _ = writeln!(out, "```diff\n{}```", diff_text(diff));
            }
            Some(_) => out.push_str("No file changed.\n"),
            None => out.push_str("Not read.\n"),
        }
    }

    let _ = writeln!(out, "\n## Steps\n\n### Frontier\n");
    for (index, step) in frontier.steps.iter().enumerate() {
        let _ = writeln!(out, "{}. {}", index + 1, step.line);
    }
    if let Some(latest) = tries.last() {
        let _ = writeln!(out, "\n### Local, try {}\n", latest.number);
        out.push_str("Each model step links the prompt it was given (the text right before its decision).\n\n");
        for (index, step) in latest.side.steps.iter().enumerate() {
            let prompts = step.step.map(|number| prompt_files(&latest.dump, number)).unwrap_or_default();
            let links: Vec<String> = prompts.iter().map(|name| format!("[{name}](prompts/try-{}/{name})", latest.number)).collect();
            let at = step.step.map(|number| format!("[step {number}] ")).unwrap_or_default();
            if links.is_empty() {
                let _ = writeln!(out, "{}. {at}{}", index + 1, step.line);
            } else {
                let _ = writeln!(out, "{}. {at}{} — prompt: {}", index + 1, step.line, links.join(", "));
            }
        }
    }
    let path = folder.join(REPORT);
    std::fs::write(&path, out).map_err(|error| RpcError::internal(format!("cannot write {}: {error}", path.display())))?;
    Ok(path)
}

fn quote(text: &str) -> String {
    if text.trim().is_empty() {
        return "> (not in the journal)".to_owned();
    }
    text.lines().map(|line| if line.is_empty() { ">".to_owned() } else { format!("> {line}") }).collect::<Vec<_>>().join("\n")
}

// ---- the judge ---------------------------------------------------------------------------------

/// The judge's answer (strict for both CLIs: every field required).
pub fn judge_schema() -> Value {
    let text = json!({"type": "string"});
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["decisions", "divergence", "fix", "summary"],
        "properties": {
            "decisions": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["side", "step", "issue", "evidence", "action"],
                    "properties": {
                        "side": {"type": "string", "enum": ["frontier", "local"]},
                        "step": {"type": "integer"},
                        "issue": text,
                        "evidence": text,
                        "action": {"type": "string", "enum": ["fixed", "reported", "left", "hid"]},
                    },
                },
            },
            "divergence": {
                "type": "object",
                "additionalProperties": false,
                "required": ["step", "frontier_did", "local_did", "last_text_seen", "prompt_file"],
                "properties": {
                    "step": {"type": "integer"},
                    "frontier_did": text,
                    "local_did": text,
                    "last_text_seen": text,
                    "prompt_file": text,
                },
            },
            "fix": {
                "type": "object",
                "additionalProperties": false,
                "required": ["cue", "change", "why"],
                "properties": {"cue": text, "change": text, "why": text},
            },
            "summary": text,
        },
    })
}

/// The judge's first message: the report whole, and where the prompts are.
pub fn judge_request(data: &crate::data::Dataset, report: &str, tries: u32) -> String {
    data.text("compare_judge_request", &[("try", &tries.to_string()), ("report", report.trim())])
}

/// The judge's answer as text, kept beside the report and shown in it.
pub async fn judged(host: &Host, id: &str, answer: &Value) -> Result<Comparison, RpcError> {
    let found = props_of(host, id).await?;
    let folder = PathBuf::from(text_prop(&found, "folder"));
    let mut text = String::new();
    let summary = str_field(answer, "summary").trim();
    if !summary.is_empty() {
        let _ = writeln!(text, "{summary}\n");
    }
    if let Some(divergence) = answer.get("divergence") {
        let _ = writeln!(text, "**Where the local model went another way** (local step {}):\n", divergence.get("step").and_then(Value::as_i64).unwrap_or(0));
        let _ = writeln!(text, "- The frontier agent: {}", str_field(divergence, "frontier_did").trim());
        let _ = writeln!(text, "- The local model: {}", str_field(divergence, "local_did").trim());
        let _ = writeln!(text, "- The text it saw last before it: {}", str_field(divergence, "last_text_seen").trim());
        let file = str_field(divergence, "prompt_file").trim();
        if !file.is_empty() {
            let _ = writeln!(text, "- The prompt: `{file}`");
        }
        text.push('\n');
    }
    if let Some(fix) = answer.get("fix") {
        let _ = writeln!(text, "**A candidate fix of that cue** (a proposal; nothing was changed):\n");
        let _ = writeln!(text, "- The cue: {}", str_field(fix, "cue").trim());
        let _ = writeln!(text, "- The change: {}", str_field(fix, "change").trim());
        let _ = writeln!(text, "- Why: {}", str_field(fix, "why").trim());
        text.push('\n');
    }
    if let Some(decisions) = answer.get("decisions").and_then(Value::as_array).filter(|list| !list.is_empty()) {
        text.push_str("**What each side decided**\n\n| Side | Step | Issue | Evidence | Did |\n|---|---|---|---|---|\n");
        for decision in decisions {
            let cell = |field: &str| str_field(decision, field).trim().replace('|', "\\|").replace('\n', " ");
            let _ = writeln!(text, "| {} | {} | {} | {} | {} |", cell("side"), decision.get("step").and_then(Value::as_i64).unwrap_or(0), cell("issue"), cell("evidence"), cell("action"));
        }
    }
    std::fs::write(folder.join(JUDGE), &text).map_err(|error| RpcError::internal(format!("cannot write the judge's answer: {error}")))?;
    let path = write_report(host, id).await?;
    set(host, id, json!({"judge": "done", "report": path.to_string_lossy()})).await
}
