//! `tools@1`: the model's three tools (read, edit, run), the `cx` long tail, and workspaces.
//!
//! The chat flow forwards the model's raw tool calls to `tools.execute`; argument repair, dialect
//! normalization, hashline anchoring, verification after edits and output offloading all happen
//! here, so every model-facing tool behaviour lives in one swappable plugin.

use crate::contracts::model::{ToolCall, ToolSpec};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub mod methods {
    /// Model-facing tool specs (stable for the life of a session: changing them busts the cache).
    pub const SCHEMAS: &str = "tools.schemas";
    /// Execute one model tool call.
    pub const EXECUTE: &str = "tools.execute";
    /// Host-side direct operations (not via the model).
    pub const READ: &str = "tools.read";
    pub const RUN: &str = "tools.run";
    pub const JOB_STATUS: &str = "tools.job.status";
    pub const JOB_KILL: &str = "tools.job.kill";
    /// Read back offloaded full output (`artifact://<id>`).
    pub const ARTIFACT: &str = "tools.artifact";
    /// Keep a whole text as an artifact (a check's output, a job's log, a long report) so a view of
    /// part of it can point to the rest: [`super::ArtifactPutParams`] -> [`super::ArtifactPutResult`].
    /// Read back with `read artifact://<id>:<range>` or [`ARTIFACT`].
    pub const ARTIFACT_PUT: &str = "tools.artifact.put";
    /// The files kept as artifacts (`Artifact` nodes: long outputs, job logs, the browser's
    /// screenshots and downloads), newest first: [`super::ArtifactListParams`] ->
    /// [`super::ArtifactListResult`]. Of one session, or of this computer; one kind, or all.
    pub const ARTIFACT_LIST: &str = "tools.artifact.list";
    /// Create a copy-on-write workspace clone of a project for an agent.
    pub const WORKSPACE_CREATE: &str = "tools.workspace.create";
    pub const WORKSPACE_REMOVE: &str = "tools.workspace.remove";
    pub const WORKSPACE_LIST: &str = "tools.workspace.list";
    /// Files tree of a workspace (for the UI file browser).
    pub const FILES: &str = "tools.files";
    /// Write a file as one undoable step: the user's (the editor's save, the default), the host's
    /// (a hand edit written back to the source) or the model's ([`super::SaveParams`] ->
    /// [`super::SaveResult`]).
    pub const SAVE: &str = "tools.save";
    /// Write several files as one undoable step (`tools.undo` of the step puts all of them back):
    /// [`super::SaveManyParams`] -> [`super::SaveManyResult`].
    pub const SAVE_MANY: &str = "tools.save.many";
    /// Normalize (repair) a raw model tool call without executing it.
    pub const NORMALIZE: &str = "tools.normalize";
    /// Background jobs, optionally of one session.
    pub const JOB_LIST: &str = "tools.job.list";
    /// Record that the user approved an ask-mode action class for a session (asked once per class
    /// per session); a call that returned `needs_approval` can then be executed again.
    pub const APPROVE: &str = "tools.approve";
    /// Record skills whose text a session was shown outside the tools (the chat flow's injected
    /// skills), so a diagnostic code that leads to one later brings only its pointer.
    pub const SKILLS_SHOWN: &str = "tools.skills.shown";
    /// A turn ended: `{workspace, session_id, since_ms}` removes what the turn left behind that is
    /// nobody's work (the scratch folder `tmp/`, new untracked files commands made); returns
    /// `{removed: [path]}`.
    pub const CLEANUP: &str = "tools.cleanup";
    /// `{text}`: when the text is a test runner's report with failures, or with tests the runner
    /// could not reach, `{report}` holds its compact form (the counts, one line per failing test with
    /// its error, the first failure whole), else null; `{notes}` holds only what a failure means
    /// where the runner's words hide it and the tests it could not reach (for output shown whole),
    /// else null; `{artifact}` the id that holds the text whole when the report names its lines.
    /// Optional `{artifact}` (the id the text was read from: it is used, never stored again) and
    /// `{session_id}` (whose artifacts a newly kept text joins).
    pub const TESTS_REPORT: &str = "tools.tests.report";
    /// `{session_id, workspace, command}`: runs the test command once on the code as it was before
    /// the session's running turn changed it (each code file `edit` changed put back as it was,
    /// test files left as they are; everything restored after), and returns
    /// `{checked, ran, failed, exit_code, timed_out}`; `checked: false` with `reason` when the turn
    /// changed no code file.
    pub const TESTS_BASELINE: &str = "tools.tests.baseline";
    /// The workspace's step log, newest first: [`super::TimelineParams`] -> [`super::TimelineResult`].
    /// Every call first records what changed on disk since the log last looked (a command's side
    /// effects, an edit by hand).
    pub const TIMELINE: &str = "tools.timeline";
    /// Put files back as they were: [`super::UndoParams`] -> [`super::UndoResult`]. One step, a set
    /// of steps, or everything after a step; the undo is itself a step of the log.
    pub const UNDO: &str = "tools.undo";
    /// Undo the newest active undo: [`super::RedoParams`] -> [`super::UndoResult`].
    pub const REDO: &str = "tools.redo";
    /// The change of one path over a range of steps as a unified diff:
    /// [`super::TimelineDiffParams`] -> [`super::TimelineDiffResult`].
    pub const TIMELINE_DIFF: &str = "tools.timeline.diff";
    /// What this plugin shares with the other apps on this machine (`service.rs` [`ShareList`]):
    /// the `tools.security` service.
    ///
    /// [`ShareList`]: crate::contracts::service::ShareList
    pub const SHARES: &str = "tools.shares";
    /// `{paths: [absolute], classes?: [string]}` -> `{hits: [{class, path, line, text, why}],
    /// checked: [class], skipped?}`: the code audit's line patterns over those files (secret values
    /// masked). Shared as `tools.security` version 1; only for apps on this machine.
    pub const SECURITY_SCAN: &str = "tools.security.scan.get";
    /// `{root: absolute}` -> `{lockfiles, not_parsed, vulnerable: [{ecosystem, name, version, ids,
    /// severity, fixed?, command?}]}`: the project's locked dependencies checked against OSV.
    /// Shared as `tools.security` version 1; only for apps on this machine.
    pub const SECURITY_DEPS: &str = "tools.security.deps.get";
    /// `{items: [{id, kind, title, facts: [string]}]}` -> `{verdicts: [{id, decision, reason}]}`:
    /// the security filter's one-line judgment of another app's events (decision `dismiss`, `note`,
    /// `alert` or `investigate`), answered by the security plugin's sentinel with the local model.
    /// Shared as `tools.security` version 1; only for apps on this machine.
    pub const SECURITY_JUDGE: &str = "tools.security.judge.get";
    /// [`super::McpListParams`] -> [`super::McpListResult`]: the model tools of a command's session
    /// as MCP tools (`cx mcp`, the server a frontier CLI starts): the same specs and guide the chat
    /// flow's models get. A command in the model's shells may call it.
    pub const MCP_LIST: &str = "tools.mcp.list";
    /// [`super::McpCallParams`] -> [`super::McpCallResult`]: one tool call of a command's session
    /// (`cx mcp`), executed as the chat flow's own calls are: the session's file reservations,
    /// write sandbox, step log and approvals. Only from a command (`_command_session`).
    pub const MCP_CALL: &str = "tools.mcp.call";
    /// [`super::AgentEnvParams`] -> [`super::AgentEnvResult`]: what a frontier CLI working for an
    /// agent session needs to reach the app: the session's command access and where `cx` is. For
    /// plugins only (the agents plugin starting a frontier worker), never a command.
    pub const AGENT_ENV: &str = "tools.agent.env";
    /// What became of tool calls whose result never came (the app stopped while they ran):
    /// [`super::CallEffectsParams`] -> [`super::CallEffectsResult`]. Read from the records each
    /// call left under its id: the steps it wrote, the background job or delegated command it
    /// started.
    pub const CALL_EFFECTS: &str = "tools.call.effects";
    /// `{}` -> [`super::McpServersResult`]: the outside MCP servers the person added, each with
    /// its state (stopped, running, failed and why) and its tools. Asking starts nothing.
    pub const MCP_SERVERS: &str = "tools.mcp.servers";
    /// [`super::McpConnectParams`] -> [`super::McpServerInfo`]: add an outside MCP server (or
    /// replace the one of that name), keep it as a record, and connect to it now. A server that
    /// does not answer is kept and comes back `failed` with the reason. For the app's own
    /// windows and plugins, never a command of a session.
    pub const MCP_CONNECT: &str = "tools.mcp.connect";
    /// [`super::McpRemoveParams`] -> `{removed: bool}`: stop the server, retire its record and
    /// remove what the Keychain kept for it.
    pub const MCP_REMOVE: &str = "tools.mcp.remove";
    /// [`super::McpEnableParams`] -> [`super::McpServerInfo`]: `on` false stops the server and
    /// takes its tools from the model's list; `on` true connects to it again.
    pub const MCP_ENABLE: &str = "tools.mcp.enable";
    /// [`super::McpAnswerParams`] -> [`super::ToolOutcome`]: the person answered (or closed) the
    /// form an outside server asked with during a tool call. The chat flow calls it when a
    /// `display.ui` carried `resume`; the answer goes to the server and the call's real result
    /// comes back (or the server's next form, again in `display.ui` with a `resume`).
    pub const MCP_ANSWER: &str = "tools.mcp.answer";
}

/// `tools.mcp.connect`: one outside MCP server, as the person named it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct McpConnectParams {
    /// The server's name here: lower-case letters, digits, `-` and `_`, at most 32 characters.
    /// Its tools reach the model as `<name>__<tool>`.
    pub name: String,
    /// stdio | http ([`mcp_transports`]).
    pub transport: String,
    /// stdio: the program to start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// stdio: its arguments.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// stdio: environment variables for the program. The values are kept in the Keychain (the
    /// Secret Service on Linux), never in the graph or a file; the record holds the names.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub env: std::collections::BTreeMap<String, String>,
    /// stdio: the folder the program starts in (default: the person's home folder).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// http: the server's address (https, or http on this computer).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// http: request headers (an `Authorization`), kept like `env`.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub headers: std::collections::BTreeMap<String, String>,
}

/// Transports of an outside MCP server.
pub mod mcp_transports {
    /// A program started on this computer; JSON-RPC, one message per line, on its stdin and stdout.
    pub const STDIO: &str = "stdio";
    /// Streamable HTTP: each message a POST, answered as JSON or as a stream of events.
    pub const HTTP: &str = "http";
}

/// States of an outside MCP server ([`McpServerInfo::state`]).
pub mod mcp_states {
    /// Not connected: switched off, or not used yet.
    pub const STOPPED: &str = "stopped";
    pub const RUNNING: &str = "running";
    /// The last try to connect failed ([`super::McpServerInfo::reason`] says why); it is tried
    /// again when it is next used, never in a tight loop.
    pub const FAILED: &str = "failed";
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct McpRemoveParams {
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct McpEnableParams {
    pub name: String,
    pub on: bool,
}

/// One tool of an outside server, as Settings lists it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct McpServerTool {
    /// The server's own name for it.
    pub name: String,
    /// The name the model calls it by (`<server>__<tool>`); empty when the model does not get it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// The tool is in the model's list (`_meta.ui.visibility` absent or with `model`).
    #[serde(default)]
    pub for_model: bool,
    /// An interface of the server may call it (`_meta.ui.visibility` absent or with `app`).
    #[serde(default)]
    pub for_app: bool,
    /// The tool shows an interface in the conversation (it names a `ui://` resource).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interface: bool,
}

/// One outside MCP server: its record and what is known of it now.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct McpServerInfo {
    pub name: String,
    /// stdio | http.
    pub transport: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub command: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cwd: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// The names of the environment variables kept for it (never their values).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<String>,
    /// The names of the request headers kept for it (never their values).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<String>,
    pub enabled: bool,
    /// stopped | running | failed ([`mcp_states`]).
    pub state: String,
    /// Why it failed, in one sentence that ends with what to do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The protocol revision spoken with it, once connected.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub protocol: String,
    /// What the server calls itself (`serverInfo`), once connected.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    pub tool_count: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<McpServerTool>,
    #[serde(default)]
    pub added_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct McpServersResult {
    pub servers: Vec<McpServerInfo>,
}

/// `tools.mcp.answer`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct McpAnswerParams {
    pub session_id: String,
    /// The tool call the form was shown for ([`ToolCall::id`]); its `ui` entry carries it.
    pub call_id: String,
    /// `display.ui.resume` of the outcome that asked.
    pub resume: String,
    /// False when the form was never shown (nobody is there to fill it in) or the run stopped:
    /// the server is told the question was cancelled. True: the entry's own state says whether
    /// the person sent it (`answered`) or closed it (`closed`).
    #[serde(default)]
    pub shown: bool,
}

/// The interface a call comes from ([`ExecuteParams::from_ui`]).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct UiOrigin {
    /// The `ui_id` of the conversation's `ui` entry.
    pub ui_id: String,
    /// `payload.server` of an `mcp-app` entry: the outside server whose page asks. Such a page
    /// may call only that server's tools that are open to interfaces. Empty for any other format.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub server: String,
}

/// `tools.call.effects`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct CallEffectsParams {
    pub session_id: String,
    /// The tool calls asked about (`ToolCall::id`).
    pub call_ids: Vec<String>,
    /// The session's workspace: its step log is where a call's file changes are. Absent: only
    /// jobs and commands are looked up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
}

/// What one tool call left behind.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct CallEffect {
    pub call_id: String,
    /// Steps of the workspace's log the call wrote (standing ones; an undone step does not count).
    #[serde(default)]
    pub steps: u32,
    /// The files those steps changed, workspace-relative, each once.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// The background job the call started in this app's own shells.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<CallRun>,
    /// The command the call handed to a terminal app on this computer (`cmd://<id>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<CallRun>,
}

/// A job or a delegated command a tool call started, as it is now.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct CallRun {
    pub id: String,
    /// `running` | `exited` | `killed` | `lost` (how it ended is not known).
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// The command line.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// What the model reads for its output: `artifact://<id>` or `cmd://<id>`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub read: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct CallEffectsResult {
    /// One per asked call, in the order asked.
    pub effects: Vec<CallEffect>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct McpListParams {
    /// The command's workspace (the frame holds it to the command's own).
    pub workspace: String,
    /// The lead's tools (read and run; a planning agent changes nothing).
    #[serde(default)]
    pub lead: bool,
}

/// One tool in MCP's shape.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct McpTool {
    pub name: String,
    pub description: String,
    /// JSON Schema of the arguments.
    pub input_schema: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct McpListResult {
    pub tools: Vec<McpTool>,
    /// How every tool's result reads and which tool to use (the tools guide).
    pub guide: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct McpCallParams {
    pub workspace: String,
    pub name: String,
    /// The arguments as the client sent them (an object).
    #[serde(default)]
    pub arguments: Value,
    /// The client's id for the call (journal and log only).
    #[serde(default)]
    pub call_id: Option<String>,
    /// A call of the lead's tools: `edit` and `terminal` are refused.
    #[serde(default)]
    pub lead: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct McpCallResult {
    pub ok: bool,
    /// The tool result as the model reads it.
    pub text: String,
    /// Files the call changed (relative to the workspace).
    #[serde(default)]
    pub changed_files: Vec<String>,
    /// Pictures the tool answered with ([`ToolOutcome::attachments`]): each names its file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentEnvParams {
    pub session_id: String,
    pub workspace: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentEnvResult {
    /// `CORTEX_COMMAND_URL`, `CORTEX_COMMAND_TOKEN`, `CORTEX_SESSION_ID`, `CORTEX_WORKSPACE`,
    /// `CORTEX_PROJECT_ID` and `CORTEX_HOME` for the CLI and the `cx mcp` it starts.
    pub env: std::collections::BTreeMap<String, String>,
    /// The `cx` binary the CLI starts as its MCP server.
    pub cx: String,
}

/// Approval classes beyond the ask-mode action classes.
pub mod approval_classes {
    /// `write_outside:<absolute dir or file>`: commands of the session may write there although it is
    /// outside the write sandbox (workspace, CORTEX_HOME, temp dirs, package caches, the session's
    /// Python venv). Implied by an ask-mode deletion/overwrite outside the workspace; granted by
    /// `tools.approve`.
    pub const WRITE_OUTSIDE_PREFIX: &str = "write_outside:";
    /// `lift:<command>`: that command runs without the write sandbox (writes anywhere, and the
    /// network, an offline workspace's too). Asked for by the model with a `run`
    /// call's `permission`, in every mode; granted by `tools.approve`.
    pub const LIFT_PREFIX: &str = "lift:";
    /// `mcp:<server>__<tool>`: that tool of an outside MCP server may be called in the session.
    /// What it does happens outside this computer's sandbox and step log, so ask mode asks for
    /// each tool once per session; auto mode calls it like any other tool.
    pub const MCP_PREFIX: &str = "mcp:";
}

pub mod topics {
    /// `{job_id, session_id, state, exit_code?}` when a background job ends or matches its wake rule.
    pub const JOB_EVENT: &str = "tools.job";
    /// `{workspace, paths}` after an edit changed files.
    pub const FILES_CHANGED: &str = "tools.files_changed";
    /// `{workspace, seq}` when the step log of a workspace grew, was undone or lost committed
    /// files ([`super::TimelineResult`] reads it again).
    pub const TIMELINE: &str = "tools.timeline";
    /// `{name}` when an outside MCP server was added, removed, switched, connected, lost, or
    /// changed its tools ([`super::methods::MCP_SERVERS`] reads them again).
    pub const MCP_CHANGED: &str = "tools.mcp.changed";
}

/// One file of a step of the log ([`TimelineRecord::files`]): what it was and what it became.
/// `before` and `after` name the stored contents (content hashes; absent: the file did not exist).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct TimelineFile {
    /// Relative to the workspace.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// Unix permission bits of the file after the step (0 when it was deleted).
    #[serde(default)]
    pub mode: u32,
    #[serde(default)]
    pub added: u32,
    #[serde(default)]
    pub removed: u32,
    /// The counts are not line counts: the file is not text.
    #[serde(default)]
    pub binary: bool,
    /// Size after the step.
    #[serde(default)]
    pub bytes: u64,
}

/// One step of a workspace's log: what changed, by whom, when.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct TimelineRecord {
    pub seq: u64,
    pub ts_ms: u64,
    /// `user` (by hand, or the editor), `session:<id>` (the model's edit or a command's effects),
    /// `host` (the app itself, e.g. a turn's cleanup).
    pub actor: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// `edit` | `run` | `hand` | `host` | `undo` | `redo` | `baseline` | `cleanup` (new files a
    /// turn's commands left, removed when it ended) | `restore` (files put back after another
    /// session's command deleted them)
    pub label: String,
    /// What the step was for, when known (the tool call's intent, a command's text).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// The model's tool call the step came from (`ToolCall::id`), when one made it: what links a
    /// call to its effect after a restart ([`methods::CALL_EFFECTS`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
    pub files: Vec<TimelineFile>,
    /// The steps this one reverted (an undo or a redo).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub undoes: Vec<u64>,
    /// The step is reverted now (a later undo stands against it).
    #[serde(default)]
    pub undone: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct TimelineParams {
    pub workspace: String,
    /// Only steps after this one.
    #[serde(default)]
    pub since_seq: Option<u64>,
    /// Only this session's steps.
    #[serde(default)]
    pub session_id: Option<String>,
    /// At most this many steps (newest).
    #[serde(default)]
    pub limit: Option<usize>,
    /// Only steps at or after this time.
    #[serde(default)]
    pub since_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct TimelineResult {
    /// Newest first.
    pub records: Vec<TimelineRecord>,
    /// The newest step's number (0: an empty log).
    pub head_seq: u64,
    /// The commit the log stands on (what "since the last commit" means), when the workspace is a
    /// repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// Totals since the last commit over the active steps: files touched, lines added and removed.
    #[serde(default)]
    pub files: u32,
    #[serde(default)]
    pub added: u32,
    #[serde(default)]
    pub removed: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct UndoParams {
    pub workspace: String,
    /// Undo these steps (each with the later steps that touched the same files when `cascade`).
    #[serde(default)]
    pub seqs: Vec<u64>,
    /// Undo every active step after this one.
    #[serde(default)]
    pub to_seq: Option<u64>,
    /// Also undo later steps that touched the same files; without it such a step is refused and
    /// named in `blocked_by`.
    #[serde(default)]
    pub cascade: bool,
    /// Who undoes (recorded on the undo step).
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub actor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct RedoParams {
    pub workspace: String,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub actor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct UndoResult {
    /// The undo step, when something was undone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<TimelineRecord>,
    /// Later active steps that touched the same files, when the undo was refused for them.
    #[serde(default)]
    pub blocked_by: Vec<u64>,
    /// Paths put back.
    #[serde(default)]
    pub restored: Vec<String>,
    /// Paths that could not be written (protected, outside the workspace), with the reason.
    #[serde(default)]
    pub skipped: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct TimelineDiffParams {
    pub workspace: String,
    pub path: String,
    /// The first step of the range (the content before it is the diff's left side).
    pub from_seq: u64,
    /// The last step of the range (the content after it is the right side); absent: `from_seq`.
    #[serde(default)]
    pub to_seq: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct TimelineDiffResult {
    pub path: String,
    /// A unified diff (`--- a/path`, `+++ b/path`); empty when the file is not text or did not change.
    pub diff: String,
    #[serde(default)]
    pub binary: bool,
    /// `added` | `modified` | `deleted` | `unchanged`
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SchemasParams {
    /// Edit format to expose: hashline (default) | replace | whole
    #[serde(default)]
    pub edit_format: Option<String>,
    /// The session's workspace: an offline one (its `.cortex-offline` marker) gets specs and a guide
    /// that say so up front.
    #[serde(default)]
    pub workspace: Option<String>,
    /// The specs and guide of a lead session while frontier agents do the work
    /// (docs/FRONTIER-AGENTS.md): read and run only, and a guide that sends changes to agents.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lead: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SchemasResult {
    pub tools: Vec<ToolSpec>,
    /// Contract versions of each tool (tracked in run statistics).
    pub versions: Value,
    /// Model-facing usage notes for the system prompt (kept short and stable).
    pub guide: String,
}

/// Where and for whom a tool call executes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExecContext {
    pub project_id: String,
    pub session_id: String,
    /// Absolute path of the directory the call may modify.
    pub workspace: String,
    /// ask | auto
    #[serde(default = "default_mode")]
    pub mode: String,
    #[serde(default)]
    pub edit_format: Option<String>,
    /// A lead session while frontier agents do the work: it does not change files (`edit` and
    /// `terminal` are refused; changes go to agents).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lead: bool,
}

fn default_mode() -> String {
    "auto".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExecuteParams {
    pub context: ExecContext,
    pub call: ToolCall,
    /// Set when an interface in the conversation asks for the call (`chatflow.ui.call`), not the
    /// model. A page of an outside MCP server names its tool by the server's own name, and gets
    /// only tools of that same server that are open to interfaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_ui: Option<UiOrigin>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolOutcome {
    pub ok: bool,
    /// Text returned to the model as the tool result.
    pub output: String,
    /// Structured data for the UI (diffs, file list, exit code, ...).
    #[serde(default)]
    pub display: Value,
    /// Normalized tool name and arguments after repair (journaled).
    pub tool: String,
    #[serde(default)]
    pub args: Value,
    #[serde(default)]
    pub intent: String,
    #[serde(default)]
    pub changed_files: Vec<String>,
    /// Full output id when the model-facing output was offloaded.
    #[serde(default)]
    pub artifact: Option<String>,
    /// True when the call needs user approval (output then explains what was asked): in ask mode,
    /// and in every mode when `display.approval.always` is set (a `run` with `permission`).
    #[serde(default)]
    pub needs_approval: bool,
    pub duration_ms: u64,
    /// Structured error class for statistics (stale_anchor, not_found, parse_error, nonzero_exit,
    /// needs_approval, approval_required, protected_path, sandbox_unavailable, ...).
    #[serde(default)]
    pub error_kind: Option<String>,
    /// Pictures the tool answers with (`look`): each one a chat-flow `Attachment` object
    /// (`chatflow::Attachment`: `{kind: "image", path, name, mime, bytes, sha256, width, height}`),
    /// kept as JSON here so this contract builds without the chat flow's. The bytes stay the file
    /// `path` names; the chat flow journals the list on the `tool_result` entry and shows the
    /// pictures to a model that takes images as parts of the tool message.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Value>,
}

/// Keys of [`ToolOutcome::display`] the chat flow acts on.
pub mod display_keys {
    /// An interface for the conversation, written by the chat flow as a `ui` entry.
    ///
    /// - `{format: "form", title, payload: {fields, submit, message?}}`: the tool asks the person
    ///   (`form`). The chat flow waits for `chatflow.ui.answer`, and the answer is the tool's
    ///   result. With `resume` (a form an outside MCP server asked with, in the middle of a tool
    ///   call) the chat flow hands the answer on instead: it calls [`super::methods::MCP_ANSWER`]
    ///   with `resume`, and that method's outcome is the call's result.
    /// - `{format: "mcp-app", title, from, payload: {server, resource_uri, html, csp?,
    ///   permissions?, tool_name, tool_input, tool_result}}`: the page an outside MCP server's
    ///   tool shows. Nothing is waited for: the tool's own text stays the result.
    pub const UI: &str = "ui";
    /// `{mockup_id, title, screen_id, name, version}`: the screen a `mockup` call saved.
    pub const MOCKUP: &str = "mockup";
    /// `{target, url, title, width, height}`: what a `look` call captured.
    pub const LOOK: &str = "look";
    /// `{job_id, kind: generate|edit, prompt, size, count, project_id, edit_of, pictures: [{key,
    /// path, width, height}]}`: what an `image` call made, written by the chat flow as an `image`
    /// entry (`chat.entry.image@1`).
    pub const IMAGE: &str = "image";
}

/// Host read (`tools.read`, not via the model): a text file comes back as its exact content (what
/// the UI editor shows and saves), with `total_lines`; a range selects exact lines. Directories,
/// binary files and URIs come back as the model-facing view.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReadParams {
    pub workspace: String,
    #[serde(default)]
    pub project_id: Option<String>,
    /// A path relative to the workspace, or a URI (graph://, symbol://, task://, artifact://, ...).
    pub target: String,
    #[serde(default)]
    pub range: Option<String>,
    /// What the read is for: a whole read of a big file then shows the parts that match it.
    #[serde(default)]
    pub intent: Option<String>,
    /// The session the read is made for (a host reading ahead for its model). The result then
    /// carries the skills of the diagnostic codes it shows, once per session like the model's own
    /// `read` (the text the first time, a pointer afterwards). None: no skills.
    #[serde(default)]
    pub session_id: Option<String>,
    /// `diagnostics://`: how long the language servers may take to settle. None: each plugin's
    /// default (the model's reads); 0: what the servers have now, nothing started or waited for
    /// (marked partial when they had not finished).
    #[serde(default)]
    pub wait_ms: Option<u64>,
    /// `diagnostics://`: at most this many listed (errors first), the rest counted. None: all.
    #[serde(default)]
    pub shown: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReadResult {
    pub text: String,
    #[serde(default)]
    pub total_lines: Option<u32>,
}

/// `tools.skills.shown`: these skills' text reached the session (e.g. injected by the chat flow);
/// they count as attached in its skill memory. Answers `{"shown": <how many were new>}`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SkillsShownParams {
    pub session_id: String,
    pub uris: Vec<String>,
}

/// `tools.run` runs in the same write sandbox and Python environment as the `run` tool. A command
/// that is exactly `sandbox-exec -p|-f <profile> [-D k=v]... <command...>` (a caller confining it
/// further, e.g. without network) runs under the intersection of that profile and the write rules;
/// a profile that is not plain allow/deny rules is refused (`invalid_params`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RunParams {
    pub workspace: String,
    pub command: String,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub background: bool,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub env: Value,
    /// The project the command runs for (a background job then lists under it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RunResult {
    pub exit_code: Option<i32>,
    pub output: String,
    pub duration_ms: u64,
    pub timed_out: bool,
    #[serde(default)]
    pub job_id: Option<String>,
    /// When the output is a test runner's report: its counts and the failing tests' names, read
    /// from the whole output (`output` may be shortened).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tests: Option<TestCounts>,
}

/// A test run's counts, read from its runner's report.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TestCounts {
    pub runner: String,
    pub ran: usize,
    pub failed: usize,
    /// The failing tests' names (as many as the report names; it may name fewer than `failed`).
    #[serde(default)]
    pub names: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct JobParams {
    pub job_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct JobStatus {
    pub job_id: String,
    /// running | exited | killed
    pub state: String,
    #[serde(default)]
    pub exit_code: Option<i32>,
    pub output_tail: String,
    pub started_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ArtifactParams {
    /// The artifact's id; empty when `path` names the file.
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub range: Option<String>,
    /// An artifact kept under its path (a browser screenshot: `<home>/artifacts/browser/…`, as
    /// [`ArtifactInfo::path`] or a tool result's attachment names it). Only files inside the home's
    /// `artifacts` folder are read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// `tools.artifact.list`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ArtifactListParams {
    /// Only this session's artifacts; absent: every artifact of this computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Only this kind (`output`, `job`, `screenshot`, `download`, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

/// One artifact: a file the app kept, as its `Artifact` node describes it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ArtifactInfo {
    /// The node's key: the artifact id (`artifact://<id>`), or the file's path for a file another
    /// plugin wrote (the browser).
    pub id: String,
    pub path: String,
    pub kind: String,
    #[serde(default)]
    pub mime: String,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub created_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ArtifactListResult {
    /// Newest first.
    pub artifacts: Vec<ArtifactInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ArtifactPutParams {
    /// The whole text to keep.
    pub text: String,
    /// The session it belongs to (its artifacts go with it); none: the machine's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ArtifactPutResult {
    /// Read it back as `artifact://<id>`.
    pub id: String,
    /// Its lines, for a pointer that names a range.
    pub lines: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkspaceCreateParams {
    pub project_id: String,
    /// The project root to clone.
    pub source: String,
    /// Workspace name (agent name).
    pub name: String,
    /// Git branch to create in the clone (default `cortex/<name>`).
    #[serde(default)]
    pub branch: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Workspace {
    pub name: String,
    pub project_id: String,
    pub path: String,
    pub source: String,
    pub branch: String,
    /// clonefile | copy
    pub method: String,
    pub created_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkspaceRemoveParams {
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkspaceListParams {
    #[serde(default)]
    pub project_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkspaceListResult {
    pub workspaces: Vec<Workspace>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FilesParams {
    pub workspace: String,
    /// Sub-directory relative to the workspace (default root).
    #[serde(default)]
    pub dir: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FileEntry {
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    /// Excluded by .gitignore / .ignore rules (listed, but the UI may dim or fold it).
    #[serde(default)]
    pub ignored: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FilesResult {
    pub entries: Vec<FileEntry>,
}

/// Who a saved step is recorded as ([`SaveParams::author`]).
pub mod authors {
    /// The person (the editor's save). The default.
    pub const USER: &str = "user";
    /// The app on the person's behalf (a hand edit on a page written back to the source).
    pub const HOST: &str = "host";
    /// The model (with `session_id`, the step is that session's).
    pub const MODEL: &str = "model";
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SaveParams {
    pub workspace: String,
    pub path: String,
    /// The file's text. Empty when `content_base64` gives the bytes.
    #[serde(default)]
    pub content: String,
    /// The file's bytes as base64 (a picture), in place of `content`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_base64: Option<String>,
    /// Who the step is recorded as ([`authors`]); `user` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// What the step was, in a few words for the timeline ("Padding of the Export button").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The session the step belongs to (author `model`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SaveResult {
    pub path: String,
    pub bytes: u64,
    /// SHA-256 of the written content.
    pub hash: String,
    /// The step the save was recorded as (`tools.undo {seqs: [step]}` puts it back); absent when
    /// the content was already what the log knew.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<u64>,
}

/// One file of [`SaveManyParams`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SaveFile {
    pub path: String,
    #[serde(default)]
    pub content: String,
    /// The bytes as base64, in place of `content`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_base64: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SaveManyParams {
    pub workspace: String,
    pub files: Vec<SaveFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SaveManyResult {
    /// One per file, in order (each `step` is the shared one).
    pub files: Vec<SaveResult>,
    /// The one step all the files were recorded as; absent when nothing changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<u64>,
}

/// Result of `tools.artifact`: the stored bytes, as UTF-8 text when valid, else base64.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ArtifactResult {
    pub id: String,
    /// utf8 | base64
    pub encoding: String,
    pub data: String,
    /// Size of the returned slice in bytes.
    pub bytes: u64,
    /// Size of the whole artifact in bytes.
    pub total_bytes: u64,
    pub total_lines: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NormalizeParams {
    pub call: ToolCall,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NormalizeResult {
    pub ok: bool,
    /// read | edit | run (when ok)
    #[serde(default)]
    pub tool: String,
    #[serde(default)]
    pub args: Value,
    /// Repairs that were applied.
    #[serde(default)]
    pub notes: Vec<String>,
    /// `{kind, message, tool?, field?}` when the call cannot be normalized without guessing.
    #[serde(default)]
    pub error: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct JobListParams {
    #[serde(default)]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct JobListResult {
    pub jobs: Vec<JobStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ApproveParams {
    pub session_id: String,
    /// Action classes from a `needs_approval` outcome (`display.approval.classes`): git_push,
    /// publish, network, delete_outside, overwrite_outside, unresolved, and
    /// `write_outside:<path>` and `lift:<command>` (see [`approval_classes`]).
    pub classes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ApproveResult {
    /// Every class approved for the session so far.
    pub approved: Vec<String>,
}

