//! Screen checks (`ContractCheck.kind == "screen"`): the built page matches an approved mockup
//! screen. The host compares (`design.compare.run`, called by name: the design plugin is optional)
//! and the worker fixes; nobody judges a picture.
//!
//! - **The address.** The check's `spec` names the screen and, when the plan knew it, the address
//!   of the built page. Without one the host asks how the project is served
//!   (`design.serve.resolve {project_id}`: the server its language plugins declare), then takes the
//!   address an earlier run of this task's check used, then the pages on this computer the task's
//!   session has open in the browser (`browser.tabs`). With none of them the check fails with the
//!   step that gives it one.
//! - **The server.** When the declared server's address does not answer and it names a command,
//!   the host starts that command as a background job of the tools plugin (`tools.run`
//!   `background: true`), waits for its `ready` text or for the address to answer (at most
//!   [`SERVE_WAIT`]), compares, and stops the job after the check (`tools.job.kill`).
//! - **One difference at a time.** A failed check carries every difference, one line each
//!   (`output_tail`, `differences`: what a person and a frontier worker read), and one of them
//!   for the local model (`one`): its sentence, where it is in the source, and the edit as the
//!   last sentence.
//! - **What was fixed stays fixed.** Every run is one record of the stream
//!   `screen-checks.<task id>`: the screen, the address and the differences still open (each as
//!   `part|property`, with `@<width>` when the comparison ran at several widths). A difference
//!   open in an earlier run and absent in a later one was fixed; when it is open again it is said
//!   first, as a regression.
//! - **A crop pair.** For a failed check run for a session, the part of the difference shown is
//!   pictured twice, approved and built (`browser.view` on `[data-cx="<part>"]` in two background
//!   tabs at the screen's width): the check's `pictures`, which the local model gets as image
//!   attachments of the check's note and a frontier worker reads by path. Without them the
//!   pictures are the comparison's own two, of the whole pages.
//!
//! This file is the same in the chat flow and in the agents plugin (each verifies contracts).

use crate::host::{Effect, Host};
use cc_protocol::contracts::agents::CheckResult;
use cc_protocol::contracts::memory::{ContractCheck, StreamReadResult, check_kinds, methods as memory_methods};
use cc_protocol::contracts::now_ms;
use cc_protocol::contracts::tools::{JobStatus, RunResult, methods as tools_methods};
use cc_protocol::{RpcError, codes};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

const COMPARE: &str = "design.compare.run";
const RESOLVE: &str = "design.serve.resolve";
const SERVER: &str = "design.server";
const MOCKUP_GET: &str = "design.mockup.get";
const TABS: &str = "browser.tabs";
/// How long a started server may take before its address answers.
const SERVE_WAIT: Duration = Duration::from_secs(120);
/// Between two looks at a starting server.
const SERVE_POLL: Duration = Duration::from_millis(500);
/// How long one ask of an address may take.
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
/// How long a task's screen-check records are kept.
const RETENTION_DAYS: u32 = 90;
/// What a check without an address answers; its last sentence is the step that gives it one.
const NO_ADDRESS: &str = "The host does not know where the built page is served. Open the built page with `cx browser open <url>` and run the check again.";

/// Whose check it is: the task keeps the history of its differences, the session's browser tabs
/// say where the built page is. Either may be empty (a check outside a task: no history, no tabs).
#[derive(Debug, Clone, Copy, Default)]
pub struct Who<'a> {
    pub task_id: &'a str,
    pub session_id: &'a str,
}

fn str_field<'a>(value: &'a Value, name: &str) -> &'a str {
    value.get(name).and_then(Value::as_str).unwrap_or("").trim()
}

/// One thing the built page does differently from the screen (`design@1` `Difference`).
struct Difference {
    part: String,
    property: String,
    expected: String,
    actual: String,
    text: String,
    source: Option<String>,
    /// The page width it shows at, when the comparison ran at several widths.
    width: Option<u32>,
}

impl Difference {
    fn of(value: &Value) -> Option<Difference> {
        let (part, property) = (str_field(value, "part"), str_field(value, "property"));
        let (expected, actual) = (str_field(value, "expected"), str_field(value, "actual"));
        let text = match str_field(value, "text") {
            "" if part.is_empty() && property.is_empty() => return None,
            "" => format!("The part {part} has {property} {actual}; the approved screen has {expected}."),
            text => text.to_owned(),
        };
        Some(Difference {
            part: part.to_owned(),
            property: property.to_owned(),
            expected: expected.to_owned(),
            actual: actual.to_owned(),
            text,
            source: Some(str_field(value, "source")).filter(|source| !source.is_empty()).map(str::to_owned),
            width: value.get("width").and_then(Value::as_u64).and_then(|width| u32::try_from(width).ok()).filter(|width| *width > 0),
        })
    }

    /// What names the difference from run to run: the part and the property that differs, and the
    /// width it shows at when there are several.
    fn key(&self) -> String {
        match self.width {
            Some(width) => format!("{}|{}@{width}", self.part, self.property),
            None => format!("{}|{}", self.part, self.property),
        }
    }

    /// Where it shows, when the comparison ran at several widths: " At 390 px wide."
    fn at(&self) -> String {
        self.width.map(|width| format!(" At {width} px wide.")).unwrap_or_default()
    }

    /// Its line in the list: the sentence, the width, and where the part is in the source.
    fn line(&self, back: bool) -> String {
        let source = self.source.as_deref().map(|source| format!(" ({source})")).unwrap_or_default();
        let back = if back { " This was fixed before and is back." } else { "" };
        format!("{}{}{source}{back}", self.text, self.at())
    }

    /// The edit that removes the difference, as one sentence.
    fn edit(&self) -> String {
        let (part, expected, actual) = (&self.part, &self.expected, &self.actual);
        let gone = matches!(actual.to_ascii_lowercase().as_str(), "" | "missing" | "absent" | "none" | "false" | "no");
        match self.property.as_str() {
            "presence" if gone => format!("Add the part `{part}` to the page and keep `data-cx=\"{part}\"` on it."),
            "presence" => format!("Remove the part `{part}` from the page: the approved screen does not have it."),
            "text" => format!("Change the text of the part `{part}` to \"{expected}\"."),
            "overflow" => format!("Change the layout so that the part `{part}` fits inside its container."),
            "overlap" if actual.is_empty() => format!("Change the layout so that the part `{part}` overlaps no other part."),
            "overlap" => format!("Change the layout so that the part `{part}` no longer overlaps `{actual}`."),
            property @ ("x" | "y" | "width" | "height") => format!("Change the layout so that the {property} of the part `{part}` is {expected}; it is {actual} now."),
            property => format!("Set `{property}` of the part `{part}` to `{expected}`; it is `{actual}` now."),
        }
    }

    /// The difference as the local model gets it: the sentence, where it is, the edit last.
    fn one(&self, back: bool) -> String {
        let mut text = String::new();
        if back {
            text.push_str("This was fixed before and is back.\n");
        }
        text.push_str(&self.text);
        text.push_str(&self.at());
        match &self.source {
            Some(source) => text.push_str(&format!("\nIt is at {source}.")),
            None => text.push_str(&format!("\nFind it in the page's source by `data-cx=\"{}\"`.", self.part)),
        }
        text.push('\n');
        text.push_str(&self.edit());
        text
    }
}

/// The stream that keeps a task's screen-check runs; none for a check outside a task.
fn topic(task_id: &str) -> Option<String> {
    let id: String = task_id
        .trim()
        .chars()
        .take(150)
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else if matches!(c, '.' | '_' | '-') { c } else { '-' })
        .collect();
    (!id.is_empty() && id != "baseline").then(|| format!("screen-checks.{id}"))
}

/// Every record of `topic`, oldest first (empty when it cannot be read: the check then has no history).
async fn history(host: &Host, topic: &str) -> Vec<Value> {
    let mut records = Vec::new();
    let mut from: Option<u64> = None;
    loop {
        let Ok(page) = host.get::<StreamReadResult>(memory_methods::STREAM_READ, json!({"topic": topic, "from_offset": from, "limit": 5000})).await else { break };
        let last = page.end || page.records.is_empty();
        from = Some(page.next_offset);
        records.extend(page.records.into_iter().map(|entry| entry.value));
        if last {
            break;
        }
    }
    records
}

/// Whether `url` (http or https) is served on this computer: localhost, a `.localhost` name or a
/// loopback address.
fn loopback(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://").or_else(|| url.strip_prefix("https://")) else { return false };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or("");
    let name = match host.strip_prefix('[') {
        Some(bracketed) => bracketed.split(']').next().unwrap_or(""),
        None => host.split(':').next().unwrap_or(""),
    }
    .to_ascii_lowercase();
    name == "localhost" || name.ends_with(".localhost") || name == "::1" || name.starts_with("127.")
}

/// The pages on this computer the session has open in the browser, in tab order. One attempt: a
/// computer without the browser simply has none.
async fn session_pages(host: &Host, session_id: &str) -> Vec<String> {
    if session_id.is_empty() {
        return Vec::new();
    }
    let Ok(listed) = host.ctx().call(TABS, json!({})).await else { return Vec::new() };
    listed
        .get("tabs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|tab| tab.get("session_id").and_then(Value::as_str) == Some(session_id))
        .map(|tab| str_field(tab, "url"))
        .filter(|url| loopback(url))
        .map(str::to_owned)
        .collect()
}

/// Nothing serves the method: its plugin is not installed, disabled or not running (the frame's
/// own refusal names the category in `data`; a plugin's `unavailable` of its own does not).
fn unserved(error: &RpcError) -> bool {
    error.code == codes::UNKNOWN_METHOD || (error.code == codes::UNAVAILABLE && error.data.as_ref().is_some_and(|data| data.get("category").is_some()))
}

/// One comparison. Asked once first, so a computer without the design plugin answers at once; a
/// refusal of a plugin that is being swapped is then asked again until it serves.
async fn compare(host: &Host, params: Value, cancel: &CancellationToken) -> Result<Value, RpcError> {
    let first = tokio::select! {
        answer = host.ctx().call(COMPARE, params.clone()) => answer,
        _ = cancel.cancelled() => Err(RpcError::cancelled()),
    };
    match first {
        Err(error) if !unserved(&error) && crate::host::refused(&error) => host.call_with(COMPARE, params, Effect::Idempotent, Some(cancel)).await,
        answer => answer,
    }
}

/// The project the check is for: its session's, else the project whose root holds `workspace`
/// (or whose agent workspaces do). None when neither is known.
async fn project_of(host: &Host, session_id: &str, workspace: &str) -> Option<String> {
    if !session_id.is_empty()
        && let Ok(session) = host.session_get(session_id).await
        && !session.project_id.is_empty()
    {
        return Some(session.project_id);
    }
    let workspace = workspace.trim_end_matches('/');
    if workspace.is_empty() {
        return None;
    }
    let projects = host.project_list().await.ok()?;
    projects
        .into_iter()
        .filter(|project| {
            let root = project.root.trim_end_matches('/');
            (!root.is_empty() && (workspace == root || workspace.starts_with(&format!("{root}/")))) || workspace.contains(&format!("/workspaces/{}/", project.id))
        })
        .max_by_key(|project| project.root.len())
        .map(|project| project.id)
}

/// How the project is served, as `design.serve.resolve` answers it: `(command words, url, ready
/// text)`. Empty when the design plugin is absent or the project declares no server.
async fn declared_server(host: &Host, project_id: &str) -> (Vec<String>, String, Option<String>) {
    let Ok(answer) = host.ctx().call(RESOLVE, json!({"project_id": project_id})).await else { return (Vec::new(), String::new(), None) };
    let command: Vec<String> = answer.get("command").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
    let ready = Some(str_field(&answer, "ready")).filter(|ready| !ready.is_empty()).map(str::to_owned);
    (command, str_field(&answer, "url").to_owned(), ready)
}

/// Whether an `http://` address answers: an HTTP status line comes back. An `https://` address
/// answers when its port takes the connection.
async fn answers(url: &str) -> bool {
    let (secure, rest) = match (url.strip_prefix("http://"), url.strip_prefix("https://")) {
        (Some(rest), _) => (false, rest),
        (_, Some(rest)) => (true, rest),
        _ => return false,
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit('@').next().unwrap_or("");
    let (name, port) = match authority.strip_prefix('[') {
        Some(bracketed) => {
            let (name, after) = bracketed.split_once(']').unwrap_or((bracketed, ""));
            (name.to_owned(), after.strip_prefix(':').and_then(|port| port.parse::<u16>().ok()))
        }
        None => match authority.rsplit_once(':') {
            Some((name, port)) => (name.to_owned(), port.parse::<u16>().ok()),
            None => (authority.to_owned(), None),
        },
    };
    let port = port.unwrap_or(if secure { 443 } else { 80 });
    // `localhost` may be served on either loopback address (a dev server often takes only ::1).
    let names: Vec<String> = if name.eq_ignore_ascii_case("localhost") || name.is_empty() { vec!["127.0.0.1".to_owned(), "::1".to_owned()] } else { vec![name] };
    for name in &names {
        if answers_at(secure, rest, authority, name, port).await {
            return true;
        }
    }
    false
}

/// [`answers`] at one host name or address.
async fn answers_at(secure: bool, rest: &str, authority: &str, name: &str, port: u16) -> bool {
    let ask = async {
        let mut stream = tokio::net::TcpStream::connect((name, port)).await.ok()?;
        if secure {
            return Some(true);
        }
        let path = rest.find('/').map(|at| &rest[at..]).unwrap_or("/");
        let request = format!("GET {path} HTTP/1.0\r\nHost: {authority}\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).await.ok()?;
        let mut head = [0u8; 5];
        stream.read_exact(&mut head).await.ok()?;
        Some(&head == b"HTTP/")
    };
    matches!(tokio::time::timeout(PROBE_TIMEOUT, ask).await, Ok(Some(true)))
}

/// A word as the shell reads it back unchanged.
fn shell_word(word: &str) -> String {
    if !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:=@%+,".contains(c)) {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// A server the host started for this check: its job, stopped with [`stop_server`].
struct Started {
    job_id: String,
}

/// Start the declared server's command at `workspace` as a background job and wait for its ready
/// text or its address, at most [`SERVE_WAIT`]. Err: one sentence that says what happened.
async fn start_server(host: &Host, workspace: &str, command: &[String], url: &str, ready: Option<&str>, cancel: &CancellationToken) -> Result<Started, String> {
    let line = command.iter().map(|word| shell_word(word)).collect::<Vec<_>>().join(" ");
    let params = json!({"workspace": workspace, "command": line, "background": true});
    let started: RunResult = match host.call_with(tools_methods::RUN, params, Effect::Effect, Some(cancel)).await.and_then(cc_protocol::parse_params) {
        Ok(started) => started,
        Err(error) => return Err(format!("the project's server `{line}` could not be started ({})", error.message.trim().trim_end_matches('.'))),
    };
    let Some(job_id) = started.job_id.filter(|job_id| !job_id.is_empty()) else { return Err(format!("the project's server `{line}` did not start as a job")) };
    let server = Started { job_id };
    let deadline = Instant::now() + SERVE_WAIT;
    loop {
        if cancel.is_cancelled() {
            stop_server(host, &server).await;
            return Err("the check was stopped".to_owned());
        }
        let status: Option<JobStatus> = host.ctx().call(tools_methods::JOB_STATUS, json!({"job_id": server.job_id})).await.ok().and_then(|value| serde_json::from_value(value).ok());
        if let Some(status) = &status
            && status.state != "running"
        {
            let tail = status.output_tail.trim();
            let tail: String = tail.lines().rev().take(20).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
            return Err(format!("the project's server `{line}` ended before it answered at {url}:\n{tail}"));
        }
        let said_ready = ready.is_some_and(|ready| status.as_ref().is_some_and(|status| status.output_tail.contains(ready)));
        // The server's own word that it is up, or the address answering.
        if said_ready || answers(url).await {
            return Ok(server);
        }
        if Instant::now() >= deadline {
            stop_server(host, &server).await;
            return Err(format!("the project's server `{line}` did not answer at {url} within {} seconds", SERVE_WAIT.as_secs()));
        }
        tokio::select! {
            _ = tokio::time::sleep(SERVE_POLL) => {}
            _ = cancel.cancelled() => {}
        }
    }
}

/// Stop a server the host started; one that already ended is fine.
async fn stop_server(host: &Host, server: &Started) {
    if let Err(error) = host.ctx().call(tools_methods::JOB_KILL, json!({"job_id": server.job_id})).await {
        tracing::warn!(%error, job = %server.job_id, "the server started for a screen check was not stopped");
    }
}

fn text_of(value: &Value, name: &str) -> String {
    value.get(name).and_then(Value::as_str).unwrap_or("").to_owned()
}

/// A picture of one part (`[data-cx="<part>"]`) of `url`, opened in a background tab of the
/// session at `width` x `height`: the file's path. The tab is closed after.
async fn part_picture(host: &Host, session_id: &str, url: &str, part: &str, width: u32, height: u32) -> Option<String> {
    let opened = host.ctx().call("browser.open", json!({"url": url, "background": true, "width": width.max(1), "height": height.max(1), "session_id": session_id})).await.ok()?;
    let tab_id = text_of(&opened, "tab_id");
    if tab_id.is_empty() {
        return None;
    }
    let picture = async {
        if opened.get("load_error").and_then(Value::as_str).is_some_and(|error| !error.is_empty()) {
            return None;
        }
        let selector = format!("[data-cx=\"{part}\"]");
        let scroll = format!(
            "(async () => {{ if (document.fonts) await document.fonts.ready; const el = document.querySelector({}); if (el) el.scrollIntoView({{ block: 'center', inline: 'center' }}); return !!el; }})()",
            serde_json::to_string(&selector).unwrap_or_default()
        );
        let found = host.ctx().call("browser.eval", json!({"tab_id": tab_id, "expression": scroll})).await.ok()?;
        if found.get("value").and_then(Value::as_bool) != Some(true) {
            return None;
        }
        let view = host.ctx().call("browser.view", json!({"tab_id": tab_id, "target": selector, "_command_session": session_id})).await.ok()?;
        Some(text_of(&view, "path")).filter(|path| !path.is_empty())
    }
    .await;
    let _ = host.ctx().call("browser.close", json!({"tab_id": tab_id})).await;
    picture
}

/// The crop pair of one difference: the part on the approved screen, then on the built page, at
/// the screen's width (the difference's own width when it names one). Empty unless both were taken.
async fn crop_pair(host: &Host, session_id: &str, mockup_id: &str, screen_id: &str, version: u32, url: &str, difference: &Difference) -> Vec<String> {
    if session_id.is_empty() || difference.part.is_empty() {
        return Vec::new();
    }
    let Ok(server) = host.ctx().call(SERVER, json!({})).await else { return Vec::new() };
    let base_url = text_of(&server, "base_url");
    if base_url.is_empty() {
        return Vec::new();
    }
    let (mut width, mut height) = (1280u32, 800u32);
    if let Ok(mockup) = host.ctx().call(MOCKUP_GET, json!({"mockup_id": mockup_id})).await
        && let Some(screen) = mockup.get("screens").and_then(Value::as_array).into_iter().flatten().find(|screen| str_field(screen, "id") == screen_id)
    {
        let side = |name: &str| screen.get(name).and_then(Value::as_u64).and_then(|side| u32::try_from(side).ok()).filter(|side| *side > 0);
        width = side("width").unwrap_or(width);
        height = side("height").unwrap_or(height);
    }
    let width = difference.width.unwrap_or(width);
    let approved_url = format!("{}/screen/{mockup_id}/{version}/{screen_id}", base_url.trim_end_matches('/'));
    let Some(approved) = part_picture(host, session_id, &approved_url, &difference.part, width, height).await else { return Vec::new() };
    let Some(built) = part_picture(host, session_id, url, &difference.part, width, height).await else { return Vec::new() };
    vec![approved, built]
}

fn result(check: &ContractCheck, started: Instant, ok: bool, indeterminate: bool, output: String) -> CheckResult {
    CheckResult {
        name: check.name.clone(),
        ok,
        exit_code: None,
        output_tail: output,
        duration_ms: started.elapsed().as_millis() as u64,
        indeterminate,
        failed_tests: None,
        one: None,
        differences: Vec::new(),
        pictures: Vec::new(),
    }
}

/// Run one screen check for `who`.
/// The scheme and authority of an address (`http://localhost:5173`), lower case.
fn origin(url: &str) -> String {
    let lower = url.trim().to_ascii_lowercase();
    match lower.split_once("://") {
        Some((scheme, rest)) => format!("{scheme}://{}", rest.split(['/', '?', '#']).next().unwrap_or("")),
        None => lower,
    }
}

/// Run one screen check for `who`, in `workspace` (where a server the host starts runs).
pub async fn run(host: &Host, workspace: &str, check: &ContractCheck, who: Who<'_>, cancel: &CancellationToken) -> Result<CheckResult, RpcError> {
    let started = Instant::now();
    let Some((mockup_id, screen_id, version, spec_url)) = check_kinds::parse_screen_spec(&check.spec) else {
        let output = format!("[this check cannot run: `{}` does not name a mockup screen as <mockup>/<screen>@<version>; the work is not judged by it]", check.spec.trim());
        return Ok(result(check, started, false, true, output));
    };
    // The earlier runs of this task's check of this screen at this version.
    let topic = topic(who.task_id);
    let records = match &topic {
        Some(topic) => history(host, topic).await,
        None => Vec::new(),
    };
    let past: Vec<&Value> = records
        .iter()
        .filter(|record| str_field(record, "mockup_id") == mockup_id && str_field(record, "screen_id") == screen_id && record.get("version").and_then(Value::as_u64) == Some(u64::from(version)))
        .collect();
    // Where the built page is: the plan's address, else where the project's declared server
    // answers, else the one an earlier run used, then the pages the session has open now.
    let project_id = project_of(host, who.session_id, workspace).await;
    let (command, declared_url, ready) = match &project_id {
        Some(project_id) => declared_server(host, project_id).await,
        None => (Vec::new(), String::new(), None),
    };
    let mut addresses: Vec<String> = Vec::new();
    if spec_url.is_empty() {
        if !declared_url.is_empty() {
            addresses.push(declared_url.clone());
        }
        if let Some(url) = past.iter().rev().map(|record| str_field(record, "url")).find(|url| !url.is_empty())
            && !addresses.iter().any(|known| known == url)
        {
            addresses.push(url.to_owned());
        }
        for url in session_pages(host, who.session_id).await {
            if !addresses.contains(&url) {
                addresses.push(url);
            }
        }
    } else {
        addresses.push(spec_url);
    }
    if addresses.is_empty() {
        return Ok(result(check, started, false, false, NO_ADDRESS.to_owned()));
    }
    // The declared server serves the first address and it does not answer: the host starts it for
    // this check and stops it after.
    let mut server: Option<Started> = None;
    if !command.is_empty() && !declared_url.is_empty() && origin(&addresses[0]) == origin(&declared_url) && !answers(&addresses[0]).await {
        match start_server(host, workspace, &command, &declared_url, ready.as_deref(), cancel).await {
            Ok(job) => server = Some(job),
            Err(_) if cancel.is_cancelled() => return Err(RpcError::cancelled()),
            Err(why) => {
                let output = format!("The built page could not be served: {why}. Fix what stops the server, then run the check again.");
                return Ok(result(check, started, false, false, output));
            }
        }
    }
    let outcome = judge(host, check, who, started, (mockup_id.as_str(), screen_id.as_str(), version), &addresses, &past, topic.as_deref(), cancel).await;
    if let Some(server) = &server {
        stop_server(host, server).await;
    }
    outcome
}

/// Compare the built page at the first address that can be compared, keep the run in the task's
/// history and say what differs.
#[allow(clippy::too_many_arguments)]
async fn judge(
    host: &Host,
    check: &ContractCheck,
    who: Who<'_>,
    started: Instant,
    (mockup_id, screen_id, version): (&str, &str, u32),
    addresses: &[String],
    past: &[&Value],
    topic: Option<&str>,
    cancel: &CancellationToken,
) -> Result<CheckResult, RpcError> {
    let mut compared: Option<(&str, Value)> = None;
    let mut refused = String::new();
    for url in addresses {
        let mut params = json!({"mockup_id": mockup_id, "screen_id": screen_id, "version": version, "url": url});
        if !who.session_id.is_empty() {
            params["session_id"] = json!(who.session_id);
        }
        match compare(host, params, cancel).await {
            Ok(answer) => {
                compared = Some((url.as_str(), answer));
                break;
            }
            Err(error) if error.code == codes::CANCELLED => return Err(error),
            Err(error) if unserved(&error) => {
                let output = "[this check cannot run here: no design plugin is running to compare the page with the screen; the work is not judged by it]".to_owned();
                return Ok(result(check, started, false, true, output));
            }
            Err(error) => refused = format!("{url}: {}", error.message.trim().trim_end_matches('.')),
        }
    }
    let Some((url, answer)) = compared else {
        let output = format!("The built page could not be compared with the screen ({refused}). Start the app, open the built page with `cx browser open <url>` and run the check again.");
        return Ok(result(check, started, false, false, output));
    };
    let differences: Vec<Difference> = answer.get("differences").and_then(Value::as_array).map(|items| items.iter().filter_map(Difference::of).collect()).unwrap_or_default();
    let pass = answer.get("pass").and_then(Value::as_bool).unwrap_or(false);
    let matched = answer.get("matched").and_then(Value::as_u64).unwrap_or(0);
    let pictures: Vec<String> = ["reference_path", "built_path"].iter().map(|name| str_field(&answer, name)).filter(|path| !path.is_empty()).map(str::to_owned).collect();
    let open: Vec<String> = if pass { Vec::new() } else { differences.iter().map(Difference::key).collect() };
    // Fixed before: open in an earlier run, absent in a later one.
    let mut seen: HashSet<&str> = HashSet::new();
    let mut fixed: HashSet<&str> = HashSet::new();
    for record in past {
        let was: Vec<&str> = record.get("open").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
        fixed.extend(seen.iter().copied().filter(|key| !was.contains(key)));
        seen.extend(was);
    }
    let back: Vec<bool> = open.iter().map(|key| fixed.contains(key.as_str())).collect();
    // The one to fix now: a regression first, else the most visible (the comparison's order).
    let shown = back.iter().position(|back| *back).or((!open.is_empty()).then_some(0));
    if let Some(topic) = topic {
        let record = json!({
            "task_id": who.task_id,
            "check": check.name,
            "mockup_id": mockup_id,
            "screen_id": screen_id,
            "version": version,
            "url": url,
            "pass": pass,
            "open": open,
            "shown": shown.map(|index| open[index].as_str()),
            "ts_ms": now_ms(),
        });
        if let Err(error) = host.call(memory_methods::STREAM_APPEND, json!({"topic": topic, "records": [record], "retention_days": RETENTION_DAYS})).await {
            tracing::warn!(%error, %topic, "a screen check's run was not recorded; a difference that comes back will not be told as one");
        }
    }
    if pass {
        let mut passed = result(check, started, true, false, format!("The built page at {url} matches the approved screen ({matched} parts)."));
        passed.pictures = pictures;
        return Ok(passed);
    }
    let Some(shown) = shown else {
        // The comparison failed without naming a difference: the pictures are all there is.
        let output = format!(
            "The built page at {url} does not match the approved screen, and the comparison named no single difference. Look at both (`look screen:{mockup_id}/{screen_id}` and the page's tab), then change the page to match."
        );
        let mut failed = result(check, started, false, false, output);
        failed.pictures = pictures;
        return Ok(failed);
    };
    let lines: Vec<String> = differences.iter().zip(&back).map(|(difference, back)| difference.line(*back)).collect();
    let count = lines.len();
    let numbered: Vec<String> = lines.iter().enumerate().map(|(index, line)| format!("{}. {line}", index + 1)).collect();
    let mut output = format!(
        "{count} difference{} between the built page at {url} and the approved screen {mockup_id}/{screen_id} (version {version}):\n{}",
        if count == 1 { "" } else { "s" },
        numbered.join("\n")
    );
    // The part of the difference shown, approved and built, for whoever can look at them (the
    // local model as image attachments, a frontier worker, a person); else the comparison's own
    // pictures of the whole pages.
    let crops = crop_pair(host, who.session_id, mockup_id, screen_id, version, url, &differences[shown]).await;
    let pictures = if crops.len() == 2 {
        output.push_str(&format!("\nPictures of the part {}: approved {}; built {}.", differences[shown].part, crops[0], crops[1]));
        crops
    } else {
        if let [reference, built] = pictures.as_slice() {
            output.push_str(&format!("\nPictures: the approved screen {reference}; the built page {built}."));
        }
        pictures
    };
    let mut failed = result(check, started, false, false, output);
    failed.one = Some(differences[shown].one(back[shown]));
    failed.differences = lines;
    failed.pictures = pictures;
    Ok(failed)
}
