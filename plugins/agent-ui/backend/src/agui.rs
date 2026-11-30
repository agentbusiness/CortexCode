//! The conversation as AG-UI events: the journal's entries and patches and `chatflow.live`, mapped
//! onto AG-UI's event types.
//!
//! The same table is in the UI package (`ui/entry/src/agui.ts`), for a front end inside the
//! workbench. The two are kept in step, rule for rule: a change to one is made in the other.
//!
//! THE TABLE (journal entry or patch -> AG-UI events)
//!
//! ```text
//! status {state: running}            RUN_STARTED {threadId, runId}; its stage: STEP_STARTED
//! status.stage changes, or
//! chatflow.live names a new stage    STEP_FINISHED (the old one), STEP_STARTED (the new one)
//! status {state: done}               STEP_FINISHED, RUN_FINISHED
//! status {state: failed|cancelled}   STEP_FINISHED, RUN_ERROR {message, code}
//! user_message                       TEXT_MESSAGE_START {role: user}, _CONTENT, _END
//! assistant_message                  TEXT_MESSAGE_START {role: assistant}; each `append` on
//!                                    `text`: TEXT_MESSAGE_CONTENT; `streaming` set false: _END
//! reasoning                          REASONING_START, REASONING_MESSAGE_START, _CONTENT, _END,
//!                                    REASONING_END, the same way
//! tool_call                          TOOL_CALL_START, TOOL_CALL_ARGS (the arguments as JSON),
//!                                    TOOL_CALL_END
//! tool_result                        TOOL_CALL_RESULT {messageId, toolCallId, content, role: tool}
//! ui {format: a2ui}                  CUSTOM {name: "a2ui", value: {ui_id, title, from, state, messages}}
//! ui (form, mcp-app)                 CUSTOM {name: "cortex.ui", value: the entry without a page's HTML}
//! a change to a ui entry             CUSTOM {name: "cortex.ui.state", value: {ui_id, field, value}}
//! chatflow.live                      CUSTOM {name: "cortex.live", value: {stage, fields, done}}
//! context, usage                     nothing (the prompt prefix and token counts stay inside)
//! every other kind                   CUSTOM {name: "cortex.<kind>", value: the entry's data}
//! ```
//!
//! On connecting: RUN_STARTED when a run is going, then STATE_SNAPSHOT and MESSAGES_SNAPSHOT; a
//! message still being written follows as TEXT_MESSAGE_START with its text so far.
//!
//! Not checked against a schema here: the REASONING_* event names (older AG-UI drafts said
//! THINKING_*), and a cancelled run as RUN_ERROR with code "cancelled".

use cc_protocol::contracts::frame::kinds;
use serde_json::{Map, Value, json};
use std::collections::HashMap;

/// The chat flow's `ui` entry kind and the two kinds that never leave the app.
const UI: &str = "ui";
const CONTEXT: &str = "context";

struct Tracked {
    kind: String,
    /// The message, tool call or interface id the entry became.
    id: String,
    open: bool,
}

/// One conversation's mapping state: which run and step are open, and which entries are still
/// being written.
pub struct Mapper {
    session_id: String,
    /// What a front end calls the conversation (its `threadId`); the session id unless it said otherwise.
    thread_id: String,
    run_id: Option<String>,
    step: Option<String>,
    last_error: String,
    tracked: HashMap<u64, Tracked>,
}

fn text<'a>(data: &'a Value, key: &str) -> &'a str {
    data.get(key).and_then(Value::as_str).unwrap_or("")
}

fn event(kind: &str, at: u64, fields: Value) -> Value {
    let mut map = Map::new();
    map.insert("type".to_owned(), Value::String(kind.to_owned()));
    map.insert("timestamp".to_owned(), json!(at));
    if let Value::Object(fields) = fields {
        map.extend(fields);
    }
    Value::Object(map)
}

/// A tool result as the text a `tool` message carries.
fn result_text(data: &Value) -> String {
    match data.get("output") {
        Some(Value::String(output)) => output.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

fn arguments(data: &Value) -> String {
    serde_json::to_string(data.get("args").unwrap_or(&json!({}))).unwrap_or_else(|_| "{}".to_owned())
}

fn call_id(data: &Value, seq: u64) -> String {
    match text(data, "call_id") {
        "" => format!("c{seq}"),
        id => id.to_owned(),
    }
}

/// Whether an event ends a run (the stream of one posted run closes after it).
pub fn ends_run(event: &Value) -> bool {
    matches!(text(event, "type"), "RUN_FINISHED" | "RUN_ERROR")
}

impl Mapper {
    pub fn new(session_id: &str) -> Self {
        Self { session_id: session_id.to_owned(), thread_id: session_id.to_owned(), run_id: None, step: None, last_error: String::new(), tracked: HashMap::new() }
    }

    /// Name the conversation as the front end does (`RunAgentInput.threadId`).
    pub fn set_thread(&mut self, thread_id: &str) {
        if !thread_id.is_empty() {
            self.thread_id = thread_id.to_owned();
        }
    }

    fn set_step(&mut self, next: &str, at: u64, out: &mut Vec<Value>) {
        if next == self.step.as_deref().unwrap_or("") {
            return;
        }
        if let Some(step) = self.step.take() {
            out.push(event("STEP_FINISHED", at, json!({"stepName": step})));
        }
        if !next.is_empty() {
            self.step = Some(next.to_owned());
            out.push(event("STEP_STARTED", at, json!({"stepName": next})));
        }
    }

    fn status(&mut self, seq: u64, data: &Value, at: u64, out: &mut Vec<Value>) {
        let state = text(data, "state");
        let stage = text(data, "stage").to_lowercase();
        if state == "running" {
            if self.run_id.is_none() {
                let run_id = match text(data, "run_id") {
                    "" => format!("run-{seq}"),
                    id => id.to_owned(),
                };
                self.last_error.clear();
                out.push(event("RUN_STARTED", at, json!({"threadId": self.thread_id, "runId": run_id})));
                self.run_id = Some(run_id);
            }
            self.set_step(&stage, at, out);
            return;
        }
        let Some(run_id) = self.run_id.take() else { return };
        self.set_step("", at, out);
        if state == "failed" || state == "cancelled" {
            let fallback = if state == "failed" { "The run failed." } else { "The run was cancelled." };
            let message = [self.last_error.as_str(), text(data, "detail"), fallback].into_iter().find(|said| !said.is_empty()).unwrap_or(fallback).to_owned();
            out.push(event("RUN_ERROR", at, json!({"message": message, "code": state})));
        } else {
            out.push(event("RUN_FINISHED", at, json!({"threadId": self.thread_id, "runId": run_id})));
        }
    }

    fn interface_event(&self, data: &Value, at: u64) -> Value {
        let payload = data.get("payload").cloned().unwrap_or(Value::Null);
        let format = text(data, "format");
        if format == "a2ui" {
            let messages = payload.get("messages").filter(|messages| messages.is_array()).cloned().unwrap_or_else(|| json!([]));
            return event(
                "CUSTOM",
                at,
                json!({"name": "a2ui", "value": {"ui_id": text(data, "ui_id"), "title": text(data, "title"), "from": text(data, "from"), "state": text(data, "state"), "messages": messages}}),
            );
        }
        // A sealed page's HTML is for the frame that seals it, not for a stream: only what names it.
        let shown = if format == "mcp-app" {
            json!({"server": text(&payload, "server"), "resource_uri": text(&payload, "resource_uri"), "tool_name": text(&payload, "tool_name")})
        } else if payload.is_object() {
            payload
        } else {
            json!({})
        };
        event(
            "CUSTOM",
            at,
            json!({"name": "cortex.ui", "value": {"ui_id": text(data, "ui_id"), "format": format, "title": text(data, "title"), "from": text(data, "from"), "state": text(data, "state"), "payload": shown}}),
        )
    }

    /// The events one new entry becomes.
    fn created(&mut self, entry: &Value, out: &mut Vec<Value>) {
        if text(entry, "session_id") != self.session_id {
            return;
        }
        let seq = entry.get("seq").and_then(Value::as_u64).unwrap_or(0);
        let at = entry.get("ts_ms").and_then(Value::as_u64).unwrap_or(0);
        let kind = text(entry, "kind");
        let empty = json!({});
        let data = entry.get("data").filter(|data| data.is_object()).unwrap_or(&empty);
        let message_id = format!("m{seq}");
        let track = |kind: &str, id: &str, open: bool| Tracked { kind: kind.to_owned(), id: id.to_owned(), open };
        match kind {
            kinds::STATUS => {
                self.tracked.insert(seq, track(kind, "", true));
                self.status(seq, data, at, out);
            }
            kinds::USER_MESSAGE => {
                out.push(event("TEXT_MESSAGE_START", at, json!({"messageId": message_id, "role": "user"})));
                if !text(data, "text").is_empty() {
                    out.push(event("TEXT_MESSAGE_CONTENT", at, json!({"messageId": message_id, "delta": text(data, "text")})));
                }
                out.push(event("TEXT_MESSAGE_END", at, json!({"messageId": message_id})));
            }
            kinds::ASSISTANT_MESSAGE => {
                let streaming = data.get("streaming") == Some(&Value::Bool(true));
                self.tracked.insert(seq, track(kind, &message_id, streaming));
                out.push(event("TEXT_MESSAGE_START", at, json!({"messageId": message_id, "role": "assistant"})));
                if !text(data, "text").is_empty() {
                    out.push(event("TEXT_MESSAGE_CONTENT", at, json!({"messageId": message_id, "delta": text(data, "text")})));
                }
                if !streaming {
                    out.push(event("TEXT_MESSAGE_END", at, json!({"messageId": message_id})));
                }
            }
            kinds::REASONING => {
                let streaming = data.get("streaming") == Some(&Value::Bool(true));
                self.tracked.insert(seq, track(kind, &message_id, streaming));
                out.push(event("REASONING_START", at, json!({"messageId": message_id})));
                out.push(event("REASONING_MESSAGE_START", at, json!({"messageId": message_id, "role": "assistant"})));
                if !text(data, "text").is_empty() {
                    out.push(event("REASONING_MESSAGE_CONTENT", at, json!({"messageId": message_id, "delta": text(data, "text")})));
                }
                if !streaming {
                    out.push(event("REASONING_MESSAGE_END", at, json!({"messageId": message_id})));
                    out.push(event("REASONING_END", at, json!({"messageId": message_id})));
                }
            }
            kinds::TOOL_CALL => {
                let id = call_id(data, seq);
                out.push(event("TOOL_CALL_START", at, json!({"toolCallId": id, "toolCallName": text(data, "tool")})));
                out.push(event("TOOL_CALL_ARGS", at, json!({"toolCallId": id, "delta": arguments(data)})));
                out.push(event("TOOL_CALL_END", at, json!({"toolCallId": id})));
            }
            kinds::TOOL_RESULT => {
                out.push(event("TOOL_CALL_RESULT", at, json!({"messageId": message_id, "toolCallId": call_id(data, seq), "content": result_text(data), "role": "tool"})));
            }
            kinds::ERROR => {
                self.last_error = text(data, "message").to_owned();
                out.push(event("CUSTOM", at, json!({"name": "cortex.error", "value": data})));
            }
            UI => {
                self.tracked.insert(seq, track(kind, text(data, "ui_id"), true));
                out.push(self.interface_event(data, at));
            }
            CONTEXT | kinds::USAGE => {}
            other => {
                self.tracked.insert(seq, track(other, "", true));
                out.push(event("CUSTOM", at, json!({"name": format!("cortex.{other}"), "value": data})));
            }
        }
    }

    /// The events one journal patch becomes (`{op: create|append|set, …}`).
    pub fn patch(&mut self, patch: &Value, at: u64) -> Vec<Value> {
        let mut out = Vec::new();
        let op = text(patch, "op");
        if op == "create" {
            if let Some(entry) = patch.get("entry") {
                self.created(entry, &mut out);
            }
            return out;
        }
        if text(patch, "session_id") != self.session_id {
            return out;
        }
        let seq = patch.get("seq").and_then(Value::as_u64).unwrap_or(0);
        let field = text(patch, "field");
        let Some((kind, id, open)) = self.tracked.get(&seq).map(|tracked| (tracked.kind.clone(), tracked.id.clone(), tracked.open)) else { return out };
        let is_text = kind == kinds::ASSISTANT_MESSAGE || kind == kinds::REASONING;
        let prefix = if kind == kinds::REASONING { "REASONING_MESSAGE" } else { "TEXT_MESSAGE" };
        if op == "append" {
            let delta = text(patch, "text");
            if is_text && open && field == "text" && !delta.is_empty() {
                out.push(event(&format!("{prefix}_CONTENT"), at, json!({"messageId": id, "delta": delta})));
            }
            return out;
        }
        if op != "set" {
            return out;
        }
        let value = patch.get("value").cloned().unwrap_or(Value::Null);
        if is_text {
            if field == "streaming" && value == Value::Bool(false) && open {
                if let Some(tracked) = self.tracked.get_mut(&seq) {
                    tracked.open = false;
                }
                out.push(event(&format!("{prefix}_END"), at, json!({"messageId": id})));
                if kind == kinds::REASONING {
                    out.push(event("REASONING_END", at, json!({"messageId": id})));
                }
            } else if field == "text" {
                // The whole text was written again: AG-UI has no event for that, so it is said as it is.
                let said = value.as_str().map(str::to_owned).unwrap_or_else(|| value.to_string());
                out.push(event("CUSTOM", at, json!({"name": "cortex.message.replaced", "value": {"messageId": id, "text": said}})));
            }
            return out;
        }
        if kind == kinds::STATUS {
            if field == "state" {
                self.status(seq, &json!({"state": value}), at, &mut out);
            } else if field == "stage" && self.run_id.is_some() {
                let stage = value.as_str().unwrap_or("").to_lowercase();
                self.set_step(&stage, at, &mut out);
            }
            return out;
        }
        if kind == UI {
            out.push(event("CUSTOM", at, json!({"name": "cortex.ui.state", "value": {"ui_id": id, "field": field, "value": value}})));
            return out;
        }
        out.push(event("CUSTOM", at, json!({"name": format!("cortex.{kind}.changed"), "value": {"seq": seq, "field": field, "value": value}})));
        out
    }

    /// The events one `chatflow.live` event becomes.
    pub fn live(&mut self, data: &Value, at: u64) -> Vec<Value> {
        let mut out = Vec::new();
        if text(data, "session_id") != self.session_id || self.run_id.is_none() {
            return out;
        }
        let stage = text(data, "stage").to_lowercase();
        if !stage.is_empty() {
            self.set_step(&stage, at, &mut out);
        }
        let fields = data.get("fields").cloned().unwrap_or_else(|| json!([]));
        let done = data.get("done") == Some(&Value::Bool(true));
        out.push(event("CUSTOM", at, json!({"name": "cortex.live", "value": {"stage": stage, "fields": fields, "done": done}})));
        out
    }

    /// Learn the state from the journal as it stands (run, step, what is still being written),
    /// saying nothing.
    pub fn prime(&mut self, entries: &[Value]) {
        let mut unsaid = Vec::new();
        for entry in entries {
            self.created(entry, &mut unsaid);
        }
    }

    /// Open the run a front end just posted: RUN_STARTED under the ids it knows. A run that was
    /// already going (the message was taken as steering) is said as started too, so the stream
    /// begins the way AG-UI expects.
    pub fn open_run(&mut self, run_id: &str, at: u64) -> Value {
        let run_id = match (&self.run_id, run_id) {
            (Some(open), _) => open.clone(),
            (None, "") => format!("run-{at}"),
            (None, given) => given.to_owned(),
        };
        self.run_id = Some(run_id.clone());
        self.last_error.clear();
        event("RUN_STARTED", at, json!({"threadId": self.thread_id, "runId": run_id}))
    }

    /// What a front end is told when it connects, from the journal as it stands.
    pub fn snapshot(&mut self, entries: &[Value], at: u64) -> Vec<Value> {
        self.prime(entries);
        let mut messages = Vec::new();
        let mut interfaces = Vec::new();
        let mut writing = Vec::new();
        let empty = json!({});
        for entry in entries {
            let seq = entry.get("seq").and_then(Value::as_u64).unwrap_or(0);
            let data = entry.get("data").filter(|data| data.is_object()).unwrap_or(&empty);
            let id = format!("m{seq}");
            match text(entry, "kind") {
                kinds::USER_MESSAGE => messages.push(json!({"id": id, "role": "user", "content": text(data, "text")})),
                kinds::ASSISTANT_MESSAGE => {
                    if self.tracked.get(&seq).is_some_and(|tracked| tracked.open) {
                        writing.push(event("TEXT_MESSAGE_START", at, json!({"messageId": id, "role": "assistant"})));
                        if !text(data, "text").is_empty() {
                            writing.push(event("TEXT_MESSAGE_CONTENT", at, json!({"messageId": id, "delta": text(data, "text")})));
                        }
                    } else {
                        messages.push(json!({"id": id, "role": "assistant", "content": text(data, "text")}));
                    }
                }
                kinds::TOOL_CALL => messages.push(json!({
                    "id": format!("a{seq}"),
                    "role": "assistant",
                    "toolCalls": [{"id": call_id(data, seq), "type": "function", "function": {"name": text(data, "tool"), "arguments": arguments(data)}}],
                })),
                kinds::TOOL_RESULT => messages.push(json!({"id": id, "role": "tool", "toolCallId": call_id(data, seq), "content": result_text(data)})),
                UI => interfaces.push(json!({"ui_id": text(data, "ui_id"), "format": text(data, "format"), "title": text(data, "title"), "from": text(data, "from"), "state": text(data, "state")})),
                _ => {}
            }
        }
        let mut out = Vec::new();
        if let Some(run_id) = &self.run_id {
            out.push(event("RUN_STARTED", at, json!({"threadId": self.thread_id, "runId": run_id})));
        }
        out.push(event(
            "STATE_SNAPSHOT",
            at,
            json!({"snapshot": {"session_id": self.session_id, "running": self.run_id.is_some(), "run_id": self.run_id, "stage": self.step, "interfaces": interfaces}}),
        ));
        out.push(event("MESSAGES_SNAPSHOT", at, json!({"messages": messages})));
        if let (Some(_), Some(step)) = (&self.run_id, &self.step) {
            out.push(event("STEP_STARTED", at, json!({"stepName": step})));
        }
        out.extend(writing);
        out
    }
}
