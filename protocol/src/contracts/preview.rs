//! `preview@1`: the project's app, running and kept running, tied to a browser tab
//! (`docs/BUILDER-PLAN.md` section 3).
//!
//! - A **preview** is one service of a project that answers HTTP (a web app, an API): the command
//!   that runs it, the address it answers on and its state. A project may have several, started
//!   in the order they are declared.
//! - **What to run**, in order: the project's own `.claude/launch.json` (read as written), a
//!   `Procfile`'s `web` line, else the language plugins' `Server` declarations (`lang@1`); then
//!   what the person said once ([`methods::COMMAND_SET`]): a command of the same name replaces
//!   the declared one, a new name is one more service. `devcontainer.json`'s `forwardPorts` are
//!   only a hint for the port.
//! - **Running**: a background job of the tools plugin, owned by no session, so it outlives a
//!   conversation. The person never chooses a port: a free one is passed as `PORT` and in the
//!   command's `--port`. The address the server prints wins over the one configured, and counts
//!   once a request to it is answered.
//! - **Kept alive**: a crash restarts with a growing pause; five quick crashes in a row stop it as
//!   [`status::FAILED`] with a note in plain words.
//! - **What goes wrong is pushed**: build errors in its output, the framework's error overlay,
//!   uncaught exceptions, console errors, failed requests and 4xx/5xx answers in its tab go to the
//!   stream [`EVENTS_STREAM`], and the newest are read with [`methods::EVENTS_READ`].
//! - **Secrets** of a project live in the Keychain (macOS) or the Secret Service (Linux) and reach
//!   the process's environment at start; their values are never written to a file and never
//!   returned to a caller that could show them ([`methods::SECRET_SET`], [`methods::SECRET_LIST`]);
//!   the one exception is a host step that starts a process with them
//!   ([`methods::SECRET_VALUES`], not a shell command).
//!
//! JSON is snake_case, ids are strings, times are `*_ms` (Unix milliseconds).

use serde::{Deserialize, Serialize};

pub const CONTRACT: &str = "preview@1";

/// The service a shared app's changes from another computer go through (`preview.remote.*`).
pub const REMOTE_SERVICE: &str = "preview.remote";

/// The stream every [`PreviewEvent`] is appended to, with its `preview_id` and `project_id`.
pub const EVENTS_STREAM: &str = "preview.events";

/// The attribute a stamped development build puts on every element: where it is in the source,
/// `<project-relative path>:<line>:<column>` (lines and columns from 1).
pub const SOURCE_ATTR: &str = "data-cx-src";

pub mod methods {
    /// [`super::ListParams`] -> [`super::ListResult`]: the project's previews, in declared order.
    pub const LIST: &str = "preview.list";
    /// [`super::PreviewParams`] -> [`super::PreviewResult`]: one preview.
    pub const GET: &str = "preview.get";
    /// [`super::StartParams`] -> [`super::ListResult`]: start every service the project declares,
    /// in order, or the one named. A preview that is running or starting is kept as it is. Answers
    /// at once with the previews `starting` (progress: [`super::topics::CHANGED`] and
    /// [`LOGS_READ`]), or, with `wait`, once each is `ready` or `failed`. Nothing declared and
    /// nothing said: `not_found`, whose message says to ask the person once.
    pub const START_RUN: &str = "preview.start.run";
    /// [`super::StopParams`] -> `{}`: stop the project's previews, or the one named.
    pub const STOP: &str = "preview.stop";
    /// [`super::PreviewParams`] -> [`super::PreviewResult`]: stop and start one preview again (a
    /// failed one too: its count of crashes starts over).
    pub const RESTART_RUN: &str = "preview.restart.run";
    /// [`super::LogsReadParams`] -> [`super::LogsReadResult`]: the lines the preview's current run
    /// printed after line `after`.
    pub const LOGS_READ: &str = "preview.logs.read";
    /// [`super::EventsReadParams`] -> [`super::EventsReadResult`]: what went wrong after event
    /// `after`, oldest first.
    pub const EVENTS_READ: &str = "preview.events.read";
    /// [`super::CommandSetParams`] -> [`super::PreviewResult`]: how the person said the app runs,
    /// kept as a record; the preview of that name is (re)started with it.
    pub const COMMAND_SET: &str = "preview.command.set";
    /// [`super::SecretSetParams`] -> `{}`: keep a secret of the project for its previews' environment
    /// (an empty value removes it). Takes effect at the next start.
    pub const SECRET_SET: &str = "preview.secret.set";
    /// [`super::SecretListParams`] -> [`super::SecretListResult`]: the names of the project's secrets.
    pub const SECRET_LIST: &str = "preview.secret.list";
    /// [`super::SecretValuesParams`] -> [`super::SecretValuesResult`]: the values of the named
    /// secrets, for a host step that hands them to a process it starts (the publish plugin's
    /// deploy). Never a command of the model's shells (not in the plugin's `commands`), never
    /// shared with the mesh, and never put in a model's text.
    pub const SECRET_VALUES: &str = "preview.secret.values";
    /// [`super::ShareSetParams`] -> [`super::ShareState`]: the person's one switch, "Let my mesh
    /// see this app" (a share of `preview:<preview_id>` with every member).
    pub const SHARE_SET: &str = "preview.share.set";
    /// [`super::PreviewParams`] -> [`super::ShareState`]: whether the app is shared with the mesh.
    pub const SHARE_GET: &str = "preview.share.get";
    /// `{}` -> `service::ShareList`: what this plugin shares with the mesh (`<category>.shares`).
    pub const SHARES: &str = "preview.shares";
    /// [`super::RemoteFileParams`] -> [`super::RemoteFile`]: a file of a shared app's project, with
    /// its hash (service [`super::REMOTE_SERVICE`], through `mesh.service.call`).
    pub const REMOTE_FILE_READ: &str = "preview.remote.file.read";
    /// [`super::RemoteRewriteParams`] -> `{rewrite, saved?}`: one hand edit on a shared app,
    /// written by this computer's language plugin; refused (`conflict`, data [`super::RemoteFile`])
    /// when the file changed since the pick.
    pub const REMOTE_REWRITE_EDIT: &str = "preview.remote.rewrite.edit";
    /// [`super::RemoteSaveParams`] -> `tools.save.many`'s answer: whole files saved as one step;
    /// refused like [`REMOTE_REWRITE_EDIT`].
    pub const REMOTE_SAVE_EDIT: &str = "preview.remote.save.edit";
    /// `{}` -> the plugin's own skills, as `skills@1`'s `Description` (the skill catalog).
    pub const SKILLS: &str = "preview.skills";
    /// `{name}` -> `{name, text}`: one of the plugin's skills (`skill://preview/<name>`).
    pub const SKILL: &str = "preview.skill";
}

pub mod topics {
    /// [`super::Changed`]: a preview's state, address or tab changed.
    pub const CHANGED: &str = "preview.changed";
}

/// A preview's `status`.
pub mod status {
    /// The command is starting, or restarting after a crash; its address does not answer yet.
    pub const STARTING: &str = "starting";
    /// Its address answers.
    pub const READY: &str = "ready";
    /// It does not start: the note says why in plain words.
    pub const FAILED: &str = "failed";
    /// Stopped, or never started since the app started.
    pub const STOPPED: &str = "stopped";
    pub const ALL: &[&str] = &[STARTING, READY, FAILED, STOPPED];
}

/// Where a preview's command comes from (`source`).
pub mod sources {
    /// The project declares it: `.claude/launch.json`, a `Procfile`.
    pub const PROJECT: &str = "project";
    /// A language plugin's `Server` that applies to the project.
    pub const LANG: &str = "lang";
    /// The person said it once ([`super::methods::COMMAND_SET`]).
    pub const PERSON: &str = "person";
}

/// A [`PreviewEvent`]'s `kind`.
pub mod event_kinds {
    /// An error in the server's own output (a compile or bundling error).
    pub const BUILD_ERROR: &str = "build_error";
    /// The framework's error screen over the page (Vite's, Next's).
    pub const OVERLAY: &str = "overlay";
    /// An uncaught exception in the page.
    pub const EXCEPTION: &str = "exception";
    /// An error the page wrote to its console.
    pub const CONSOLE_ERROR: &str = "console_error";
    /// A request of the page that got no answer.
    pub const REQUEST_FAILED: &str = "request_failed";
    /// A request of the page answered with a 4xx or 5xx status.
    pub const HTTP_ERROR: &str = "http_error";
    /// The server stopped by itself; `text` holds its last lines.
    pub const CRASH: &str = "crash";
    /// The server was started again after a crash.
    pub const RESTART: &str = "restart";
    pub const ALL: &[&str] = &[BUILD_ERROR, OVERLAY, EXCEPTION, CONSOLE_ERROR, REQUEST_FAILED, HTTP_ERROR, CRASH, RESTART];
}

/// One service of a project, running or not.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Preview {
    /// `<project_id>:<name>`; a preview of a copy of the tree (an agent's workspace) ends with
    /// `@<8 hex digits>`.
    pub preview_id: String,
    pub project_id: String,
    /// The service's name: the launch configuration's, the language plugin's server's (`vite`),
    /// `web` for a `Procfile`, or the one the person gave.
    pub name: String,
    /// Where it answers (empty until known): the address it printed, else the one configured.
    #[serde(default)]
    pub url: String,
    /// [`status`].
    pub status: String,
    /// The browser tab that shows it (owned by `preview:<preview_id>`), once it was ready.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_id: Option<String>,
    /// What a person should know, in plain words: why it failed, that exact source places are off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// [`sources`].
    pub source: String,
    /// The command line it runs, as a person reads it (no secret values).
    #[serde(default)]
    pub command: String,
    /// The port it was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// Elements carry [`SOURCE_ATTR`] (a Vite project started with the stamping plugin).
    #[serde(default)]
    pub stamped: bool,
    /// The tools plugin's job that runs it now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    /// The folder it runs in when that is not the project's root (an agent's copy of the tree).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    /// When its status last changed.
    #[serde(default)]
    pub updated_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ListParams {
    pub project_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ListResult {
    pub previews: Vec<Preview>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PreviewParams {
    pub preview_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PreviewResult {
    pub preview: Preview,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct StartParams {
    pub project_id: String,
    /// Only the service of this name; absent: every service, in declared order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Run in this folder instead of the project's root (an agent's copy of the tree, for a check of
    /// its work): a preview of its own, shown in no tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    /// Answer once every preview started is `ready` or `failed` (at most three minutes), instead of
    /// at once.
    #[serde(default)]
    pub wait: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct StopParams {
    pub project_id: String,
    /// Only the service of this name; absent: every one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The previews of this folder ([`StartParams::workspace`]); absent: the project root's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LogsReadParams {
    pub preview_id: String,
    /// The `next` of an earlier read; absent: from the first line. A number past the current run's
    /// last line (the server was started again since) reads the new run from its first line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LogsReadResult {
    /// Whole lines, without terminal colour codes.
    pub lines: Vec<String>,
    /// Pass as `after` to read only what comes later.
    pub next: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct EventsReadParams {
    pub preview_id: String,
    /// The `next` of an earlier read; absent: the newest the plugin holds. A number past the newest
    /// (the plugin started again since) reads everything it holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<u64>,
}

/// One thing that went wrong in a preview.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PreviewEvent {
    /// Its number among the preview's events since the plugin started (pass as `after`).
    #[serde(default)]
    pub seq: u64,
    pub at_ms: u64,
    /// [`event_kinds`].
    pub kind: String,
    /// The error whole, as the server, the page or the framework said it.
    pub text: String,
    /// The page or the request it is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Where it comes from in the source, when that is known (`src/App.tsx:12:5`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct EventsReadResult {
    pub events: Vec<PreviewEvent>,
    /// Pass as `after` to read only what comes later.
    pub next: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CommandSetParams {
    pub project_id: String,
    /// The service's name: an existing preview's name replaces its command.
    pub name: String,
    /// The command line, run at the project's root (`npm run dev`, `python manage.py runserver`).
    pub command: String,
    /// Where it answers, when the person said so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SecretSetParams {
    pub project_id: String,
    /// An environment variable's name (`STRIPE_KEY`).
    pub name: String,
    /// Empty: remove the secret.
    pub value: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SecretListParams {
    pub project_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SecretListResult {
    /// Sorted.
    pub names: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SecretValuesParams {
    pub project_id: String,
    /// The secrets wanted, by name; a name the project does not keep is left out of the answer.
    pub names: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SecretValuesResult {
    /// Name -> value.
    pub values: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ShareSetParams {
    pub preview_id: String,
    /// Shared with every member of the mesh, or not.
    pub mesh: bool,
    /// `view`, `comment` or `edit` (absent: `edit`; a dev server runs code for whoever reaches it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ShareState {
    pub preview_id: String,
    pub mesh: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// When the person shared it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub granted_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RemoteFileParams {
    pub preview_id: String,
    /// Relative to the project's root.
    pub path: String,
}

/// A file of a shared app's project, and the data of a `conflict`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RemoteFile {
    pub path: String,
    pub content: String,
    /// SHA-256 of its bytes, lowercase hex.
    pub hash: String,
}

/// [`methods::REMOTE_REWRITE_EDIT`]: `at`, `op` and `tokens` are `lang@1`'s rewrite shapes, kept as
/// JSON here so this contract does not need `lang`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RemoteRewriteParams {
    pub preview_id: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<serde_json::Value>,
    pub op: serde_json::Value,
    #[serde(default)]
    pub tokens: Vec<serde_json::Value>,
    /// The file's hash when the change was picked.
    pub hash: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RemoteSaveFile {
    pub path: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RemoteSaveParams {
    pub preview_id: String,
    pub files: Vec<RemoteSaveFile>,
    /// `user` or `model` (absent: `user`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// The one file's hash, when `files` holds one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
}

/// [`topics::CHANGED`].
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Changed {
    pub project_id: String,
    pub preview_id: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}
