//! One model call: `model.chat` streamed into the journal (thinking -> `reasoning`, text ->
//! `assistant_message`), its usage journaled, cancellation honoured mid-generation.
//!
//! Sampling comes from the data set (`stages.toml`; shipped with the Qwen3.8 guidance: thinking
//! 1.0 / 0.95 / 20; non-thinking 0.7 / 0.8 / 20, no presence penalty so speculative decoding stays on). Nothing caps output or reasoning (`max_tokens` is never set); runaway generations
//! are ended by the model plugin's repetition stop (`finish_reason = repeated`).

use crate::journal::{Journal, TextStream};
use cc_protocol::contracts::chatflow::{LiveFields, topics as chatflow_topics};
use cc_protocol::contracts::frame::kinds;
use cc_protocol::contracts::mesh::methods as mesh_methods;
use cc_protocol::contracts::model::{
    ChatDelta, ChatMessage, ChatParams, ChatResult, CountResult, Priority, Sampling, Thinking, ToolSpec, methods as model_methods,
};
use cc_protocol::{RpcError, codes, parse_params};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

/// Thinking for a model-chosen effort (`none` = thinking off).
pub fn thinking(effort: &str) -> Thinking {
    match effort {
        "none" | "" => Thinking { enabled: false, effort: None, budget_tokens: None },
        level => Thinking { enabled: true, effort: Some(level.to_owned()), budget_tokens: None },
    }
}


/// Where a call's streamed output goes.
#[derive(Clone, Debug)]
pub struct StreamTo {
    pub run_id: String,
    pub step: u64,
    /// Stream text into an `assistant_message` (false for constrained decisions, whose JSON is
    /// journaled as a `route` entry instead).
    pub content: bool,
    /// A decision's free-text fields published while its JSON streams (`chatflow.live`; empty: none).
    pub live: Vec<String>,
}

pub struct CallSpec {
    pub stage: String,
    pub messages: Vec<ChatMessage>,
    pub tools: Vec<ToolSpec>,
    pub json_schema: Option<Value>,
    /// GBNF grammar constraining the output (how decisions are sent; see `schemas`).
    pub grammar: Option<String>,
    /// `None` = the default (`auto` with tools; `none` for constrained decisions).
    pub tool_choice: Option<Value>,
    pub effort: String,
    /// From the data set: the stage's profile for its thinking setting.
    pub sampling: Sampling,
    pub priority: Priority,
    pub cache_key: String,
    pub stream: StreamTo,
    /// Most thinking tokens for this call; None = the model plugin's default for the effort.
    pub think_budget: Option<u32>,
}

/// A finished call with the journal entries it produced.
pub struct Called {
    pub result: ChatResult,
    pub content_seq: Option<u64>,
    pub reasoning_seq: Option<u64>,
    pub wall_ms: u64,
}

/// How long to wait for the model plugin's answer after cancelling a generation.
const CANCEL_GRACE: Duration = Duration::from_millis(300);
/// Refusals (model plugin restarting or swapping) are retried this long.
const REFUSED_WINDOW: Duration = Duration::from_secs(600);
/// A claim that takes longer than this shows the turn's `wait` stage.
const SHOW_WAIT: Duration = Duration::from_millis(1500);

/// Before each model call: one use of the best free model in the network (`mesh.claim`; the frame
/// then routes the call there). A run holds no model between its calls, and moves to a better
/// one the moment it frees; a freed model goes to the oldest waiting run. A wait shows as the
/// turn's `wait` stage. Without the mesh plugin the call runs here. Returns the computer's name.
async fn claim(journal: &mut Journal, session: &str, run_id: &str, priority: Priority, tokens: u32, cancel: &CancellationToken) -> Result<Option<String>, RpcError> {
    let params = json!({"kind": "model", "tag": crate::chatflow::FLOW, "session_id": session, "foreground": priority == Priority::Foreground, "tokens": tokens});
    let Ok(mut call) = journal.host().ctx().call_stream(mesh_methods::CLAIM, params) else { return Ok(None) };
    let status = journal
        .entries()
        .filter(|entry| entry.kind == kinds::STATUS && entry.data.get("run_id").and_then(Value::as_str) == Some(run_id) && entry.data.get("state").and_then(Value::as_str) == Some("running"))
        .last()
        // An agent's status has no stage; "" reads as none and, unlike null, can be set back.
        .map(|entry| (entry.seq, entry.data.get("stage").cloned().unwrap_or_else(|| json!(""))));
    let show = tokio::time::sleep(SHOW_WAIT);
    tokio::pin!(show);
    let mut shown = false;
    loop {
        tokio::select! {
            item = call.next() => if item.is_none() { break },
            _ = &mut show, if !shown => {
                shown = true;
                if let Some((seq, _)) = &status {
                    journal.set(*seq, "stage", json!("wait")).await?;
                }
            }
            _ = cancel.cancelled() => {
                call.cancel();
                return Err(RpcError::cancelled());
            }
        }
    }
    if shown && let Some((seq, stage)) = status {
        journal.set(seq, "stage", stage).await?;
    }
    let placed = call.finish().await.ok();
    Ok(placed.and_then(|placement| placement.get("name").and_then(Value::as_str).map(str::to_owned)))
}

/// One use of the best free model in the network for `key` (`wait` false: only a model free
/// now; the answer's tier is then `busy` when none is). Ok(None) without the mesh plugin: the
/// call runs here. Err when cancelled while waiting.
pub async fn claim_key(host: &crate::host::Host, key: &str, wait: bool, cancel: Option<&CancellationToken>) -> Result<Option<Value>, RpcError> {
    let params = json!({"kind": "model", "tag": crate::chatflow::FLOW, "session_id": key, "wait": wait});
    let Ok(mut call) = host.ctx().call_stream(mesh_methods::CLAIM, params) else { return Ok(None) };
    let stopped = async {
        match cancel {
            Some(cancel) => cancel.cancelled().await,
            None => std::future::pending().await,
        }
    };
    tokio::pin!(stopped);
    loop {
        tokio::select! {
            item = call.next() => if item.is_none() { break },
            _ = &mut stopped => {
                call.cancel();
                return Err(RpcError::cancelled());
            }
        }
    }
    Ok(call.finish().await.ok())
}

/// A background model call keyed `key` (learning from a run, a project description) on the best
/// free model in the network: claimed before it (waiting like any run), given back and its run
/// ended after, so nothing stays held. Without the mesh plugin it runs here.
pub async fn on_best_model<T>(host: &crate::host::Host, key: &str, cancel: Option<&CancellationToken>, call: impl std::future::Future<Output = Result<T, RpcError>>) -> Result<T, RpcError> {
    claim_key(host, key, true, cancel).await?;
    let outcome = call.await;
    let _ = host.ctx().call(mesh_methods::RELEASE, json!({"kind": "model", "session_id": key})).await;
    let _ = host.ctx().call(mesh_methods::PLACE_END, json!({"session_id": key})).await;
    outcome
}

/// After each model call (done, failed or cancelled): the model is free for the next run.
async fn release(journal: &Journal, session: &str) {
    let _ = journal.host().ctx().call(mesh_methods::RELEASE, json!({"kind": "model", "session_id": session})).await;
}

pub async fn chat(journal: &mut Journal, spec: CallSpec, cancel: &CancellationToken) -> Result<Called, RpcError> {
    let mut thinking = thinking(&spec.effort);
    if thinking.enabled {
        thinking.budget_tokens = spec.think_budget;
    }
    let constrained = spec.json_schema.is_some() || spec.grammar.is_some();
    let params = ChatParams {
        messages: spec.messages,
        tool_choice: spec.tool_choice.or_else(|| (constrained && !spec.tools.is_empty()).then(|| json!("none"))),
        tools: spec.tools,
        grammar: spec.grammar,
        json_schema: spec.json_schema,
        sampling: spec.sampling,
        thinking,
        priority: spec.priority,
        cache_key: Some(spec.cache_key.clone()),
        stop: Vec::new(),
        max_tokens: None,
        idle_only: false,
    };
    let params = serde_json::to_value(&params)?;
    dump(&spec.stage, &params);
    // A comparison's try (`replay.rs`): every prompt, for the people comparing its run with a
    // frontier agent's, named by the step it decides.
    if let Some(dir) = crate::replay::dump_dir(journal.entries()) {
        dump_markdown(&dir, spec.stream.step, &spec.stage, &params);
    }
    let started = Instant::now();
    let mut delay = Duration::from_millis(200);
    let session = spec.cache_key.clone();
    // The prompt's size, so the call goes only to a model whose conversation holds it (0: unknown).
    let tokens = journal.host().get::<CountResult>(model_methods::COUNT, json!({"messages": params["messages"], "tools": params["tools"]})).await.map_or(0, |counted| counted.tokens);
    // The wait for a model slot (the claim), summed over the call's attempts: time the turn spent
    // before the model plugin even queued the request, which `queue_ms` does not hold.
    let mut claim_ms = 0u64;
    loop {
        if cancel.is_cancelled() {
            return Err(RpcError::cancelled());
        }
        let claiming = Instant::now();
        let claimed = claim(journal, &session, &spec.stream.run_id, spec.priority, tokens, cancel).await;
        claim_ms += claiming.elapsed().as_millis() as u64;
        let computer = claimed?;
        let outcome = stream_once(journal, &params, &spec.stream, &spec.stage, cancel).await;
        release(journal, &session).await;
        match outcome {
            Ok(mut called) => {
                called.wall_ms = started.elapsed().as_millis() as u64;
                let usage = &called.result.usage;
                journal.host().ctx().publish(
                    chatflow_topics::USAGE,
                    json!({
                        "ts_ms": cc_protocol::contracts::now_ms(),
                        "session_id": journal.session_id(),
                        "run_id": spec.stream.run_id,
                        "stage": spec.stage,
                        "priority": spec.priority,
                        "prompt_tokens": usage.prompt_tokens,
                        "cached_tokens": usage.cached_tokens,
                        "completion_tokens": usage.completion_tokens,
                        "prefill_ms": usage.prefill_ms,
                        "decode_ms": usage.decode_ms,
                        "queue_ms": usage.queue_ms,
                        "claim_ms": claim_ms,
                        "reasoning_tokens": usage.reasoning_tokens,
                        "draft_accepted": usage.draft_accepted,
                        "draft_total": usage.draft_total,
                        "wall_ms": called.wall_ms,
                        "finish_reason": called.result.finish_reason,
                    }),
                );
                journal
                    .append(
                        kinds::USAGE,
                        json!({
                            "stage": spec.stage,
                            "run_id": spec.stream.run_id,
                            "step": spec.stream.step,
                            "prompt_tokens": usage.prompt_tokens,
                            "cached_tokens": usage.cached_tokens,
                            "completion_tokens": usage.completion_tokens,
                            "prefill_ms": usage.prefill_ms,
                            "decode_ms": usage.decode_ms,
                            "queue_ms": usage.queue_ms,
                            "claim_ms": claim_ms,
                            "reasoning_tokens": usage.reasoning_tokens,
                            "draft_accepted": usage.draft_accepted,
                            "draft_total": usage.draft_total,
                            "wall_ms": called.wall_ms,
                            "finish_reason": called.result.finish_reason,
                            "instance": journal.host().ctx().env.instance,
                            "computer": computer,
                        }),
                    )
                    .await?;
                return Ok(called);
            }
            // Nothing usable was generated: the model plugin refused the call (restart, swap, busy)
            // or its connection closed (a member's model gone mid-call; the next claim places the
            // call elsewhere). Its partial text is marked interrupted.
            Err(error) if (crate::host::refused(&error) || crate::host::interrupted(&error)) && started.elapsed() < REFUSED_WINDOW => {
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {}
                    _ = cancel.cancelled() => return Err(RpcError::cancelled()),
                }
                delay = (delay * 2).min(Duration::from_secs(2));
            }
            Err(error) => return Err(error),
        }
    }
}

/// Development aid: with `CORTEX_DUMP_PROMPTS=<dir>` every request is written there as JSON, so
/// prompts can be replayed and compared against the model by hand.
fn dump(stage: &str, params: &Value) {
    let Ok(dir) = std::env::var("CORTEX_DUMP_PROMPTS") else { return };
    let dir = std::path::PathBuf::from(dir);
    if std::fs::create_dir_all(&dir).is_ok() {
        let name = format!("{}-{stage}-{}.json", cc_protocol::contracts::now_ms(), uuid::Uuid::new_v4().simple());
        let _ = std::fs::write(dir.join(name), params.to_string());
    }
}

/// One prompt as text for a person (`NNNN-<stage>-<ms>.md` in `dir`): each message under its role,
/// the calls an assistant message made, then the tools offered by name.
fn dump_markdown(dir: &std::path::Path, step: u64, stage: &str, params: &Value) {
    use std::fmt::Write as _;
    let text_of = |value: &Value, field: &str| value.get(field).and_then(Value::as_str).unwrap_or("").to_owned();
    let mut out = String::new();
    for message in params.get("messages").and_then(Value::as_array).into_iter().flatten() {
        let role = text_of(message, "role");
        let name = text_of(message, "name");
        let _ = writeln!(out, "## {role}{}\n", if name.is_empty() { String::new() } else { format!(" ({name})") });
        let reasoning = text_of(message, "reasoning_content");
        if !reasoning.trim().is_empty() {
            let _ = writeln!(out, "_thinking:_ {}\n", reasoning.trim());
        }
        let content = text_of(message, "content");
        if !content.is_empty() {
            let _ = writeln!(out, "{content}\n");
        }
        for call in message.get("tool_calls").and_then(Value::as_array).into_iter().flatten() {
            let _ = writeln!(out, "→ `{}` {}\n", text_of(call, "name"), text_of(call, "arguments"));
        }
    }
    let tools: Vec<String> = params.get("tools").and_then(Value::as_array).into_iter().flatten().map(|tool| text_of(tool, "name")).filter(|name| !name.is_empty()).collect();
    if !tools.is_empty() {
        let _ = writeln!(out, "## tools offered\n\n{}", tools.join(", "));
    }
    let constrained = params.get("json_schema").is_some_and(|schema| !schema.is_null()) || params.get("grammar").is_some_and(|grammar| !grammar.is_null());
    if constrained {
        out.push_str("\n## answer\n\nA constrained decision (its schema or grammar).\n");
    }
    if std::fs::create_dir_all(dir).is_ok() {
        let safe: String = stage.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
        let name = format!("{step:04}-{safe}-{}.md", cc_protocol::contracts::now_ms());
        if let Err(error) = std::fs::write(dir.join(name), out) {
            tracing::warn!(%error, dir = %dir.display(), "a comparison's prompt was not written");
        }
    }
}

async fn stream_once(
    journal: &mut Journal,
    params: &Value,
    target: &StreamTo,
    stage: &str,
    cancel: &CancellationToken,
) -> Result<Called, RpcError> {
    let base = json!({"run_id": target.run_id, "step": target.step, "stage": stage});
    let mut content = TextStream::new(kinds::ASSISTANT_MESSAGE, base.clone());
    let mut reasoning = TextStream::new(kinds::REASONING, base);
    let mut live = Live::new(journal, target, stage);
    let mut decision = DecisionText::new(target, stage);
    let mut writing = Writing::new(journal, target, stage);
    let mut stream = journal.host().ctx().call_stream(model_methods::CHAT, params.clone())?;
    loop {
        let item = tokio::select! {
            item = stream.next() => item,
            _ = cancel.cancelled() => {
                stream.cancel();
                let _ = tokio::time::timeout(CANCEL_GRACE, async { while stream.next().await.is_some() {} }).await;
                let _ = content.finish(journal, None, &[("interrupted", json!(true))]).await;
                let _ = reasoning.finish(journal, None, &[("interrupted", json!(true))]).await;
                return Err(RpcError::cancelled());
            }
        };
        let Some(item) = item else { break };
        let Ok(delta) = serde_json::from_value::<ChatDelta>(item) else { continue };
        match delta.kind.as_str() {
            "reasoning" => reasoning.push(journal, &delta.text).await?,
            "content" if target.content => content.push(journal, &delta.text).await?,
            "content" => {
                live.push(journal, &delta.text, false);
                decision.push(journal, &delta.text).await;
            }
            "tool_call" => writing.push(journal, reasoning.seq(), &delta.text).await,
            _ => {}
        }
    }
    live.push(journal, "", true);
    decision.flush(journal).await;
    writing.finish(journal);
    let outcome = stream.finish().await;
    let result: ChatResult = match outcome {
        Ok(value) => parse_params(value)?,
        Err(error) => {
            let interrupted = [("interrupted", json!(true))];
            content.finish(journal, None, &interrupted).await?;
            reasoning.finish(journal, None, &interrupted).await?;
            if error.code == codes::CANCELLED && !cancel.is_cancelled() {
                // The model plugin cancelled on its own (e.g. preempted while being swapped).
                return Err(RpcError::new(codes::UNAVAILABLE, error.message).retryable());
            }
            return Err(error);
        }
    };
    let final_content = if target.content { Some(result.content.as_str()) } else { None };
    content.finish(journal, final_content, &[]).await?;
    let final_reasoning = (!result.reasoning.is_empty()).then_some(result.reasoning.as_str());
    reasoning.finish(journal, final_reasoning, &[]).await?;
    Ok(Called { content_seq: content.seq(), reasoning_seq: reasoning.seq(), result, wall_ms: 0 })
}

/// A tool call's arguments while they stream: a long write (a whole file, minutes of decoding) is
/// otherwise a silent wait. The person sees what is being written and how far it got
/// (`chatflow.live`, a `writing` line); the journal's step gets a `writing` field every few seconds
/// on its reasoning entry (seen: a three-minute write with nothing recorded).
struct Writing {
    raw: String,
    throttle: crate::live::Throttle,
    journaled: Option<std::time::Instant>,
    event: LiveFields,
}

/// Least interval between two journal updates of a tool call's progress.
const WRITING_JOURNAL_EVERY: Duration = Duration::from_secs(5);

impl Writing {
    fn new(journal: &Journal, target: &StreamTo, stage: &str) -> Self {
        Self {
            raw: String::new(),
            throttle: crate::live::Throttle::default(),
            journaled: None,
            event: LiveFields { session_id: journal.session_id().to_owned(), run_id: target.run_id.clone(), stage: stage.to_owned(), fields: Vec::new(), done: false },
        }
    }

    /// What is being written so far, in words: the call's intent and target, and its size.
    fn line(&self) -> String {
        let fields = crate::live::string_fields(&self.raw);
        let field = |name: &str| fields.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str()).filter(|value| !value.is_empty());
        let what = field("intent").or(field("path")).or(field("command")).unwrap_or("a tool call");
        let lines = self.raw.matches("\\n").count() + 1;
        match field("path") {
            Some(path) if field("intent").is_some() => format!("{what} ({path}): {lines} lines so far"),
            _ => format!("{what}: {lines} lines so far"),
        }
    }

    async fn push(&mut self, journal: &mut Journal, step_seq: Option<u64>, text: &str) {
        self.raw.push_str(text);
        let now = std::time::Instant::now();
        let line = self.line();
        if let Some(fields) = self.throttle.due(vec![("writing".to_owned(), line.clone())], now) {
            self.event.fields = fields;
            if let Ok(value) = serde_json::to_value(&self.event) {
                journal.host().ctx().publish(chatflow_topics::LIVE, value);
            }
        }
        if let Some(seq) = step_seq
            && self.journaled.is_none_or(|last| now.duration_since(last) >= WRITING_JOURNAL_EVERY)
        {
            self.journaled = Some(now);
            let _ = journal.set(seq, "writing", json!(line)).await;
        }
    }

    fn finish(&mut self, journal: &Journal) {
        if self.raw.is_empty() {
            return;
        }
        self.event.fields = vec![("writing".to_owned(), self.line())];
        self.event.done = true;
        if let Ok(value) = serde_json::to_value(&self.event) {
            journal.host().ctx().publish(chatflow_topics::LIVE, value);
        }
    }
}

/// A constrained decision's raw text, journaled while it streams (a transcript-only note with no
/// text, so neither the model nor the chat sees it): a decision is otherwise recorded only once
/// it is read (seen: a DECIDE that wrote 207k tokens in 33 minutes left nothing to read back).
struct DecisionText {
    base: Value,
    seq: Option<u64>,
    pending: String,
    flushed: Instant,
}

/// Least interval between two journal writes of a decision's text.
const DECISION_JOURNAL_EVERY: Duration = Duration::from_secs(2);

impl DecisionText {
    fn new(target: &StreamTo, stage: &str) -> Self {
        let base = json!({"text": "", "purpose": "decision_text", "host_message": false, "run_id": target.run_id, "stage": stage, "raw": ""});
        Self { base, seq: None, pending: String::new(), flushed: Instant::now() }
    }

    async fn push(&mut self, journal: &mut Journal, text: &str) {
        self.pending.push_str(text);
        if self.flushed.elapsed() >= DECISION_JOURNAL_EVERY {
            self.flush(journal).await;
        }
    }

    async fn flush(&mut self, journal: &mut Journal) {
        if self.pending.is_empty() {
            return;
        }
        let chunk = std::mem::take(&mut self.pending);
        self.flushed = Instant::now();
        match self.seq {
            None => {
                let mut data = self.base.clone();
                data["raw"] = Value::String(chunk);
                self.seq = journal.append(kinds::NOTE, data).await.ok();
            }
            Some(seq) => {
                let _ = journal.append_text(seq, "raw", &chunk).await;
            }
        }
    }
}

/// A decision's free text as it streams (see [`crate::live`]).
struct Live {
    fields: Vec<String>,
    raw: String,
    chars: usize,
    built: Option<Instant>,
    throttle: crate::live::Throttle,
    event: LiveFields,
}

impl Live {
    fn new(journal: &Journal, target: &StreamTo, stage: &str) -> Self {
        Self {
            fields: target.live.clone(),
            raw: String::new(),
            chars: 0,
            built: None,
            throttle: crate::live::Throttle::default(),
            event: LiveFields { session_id: journal.session_id().to_owned(), run_id: target.run_id.clone(), stage: stage.to_owned(), fields: Vec::new(), done: false },
        }
    }

    /// Add streamed text; publish what changed when due (`done`: the call ended, publish the last).
    fn push(&mut self, journal: &Journal, text: &str, done: bool) {
        self.raw.push_str(text);
        self.chars += text.chars().count();
        // The fields are read from the whole text: only when an event can go out.
        let now = std::time::Instant::now();
        if !done && self.built.is_some_and(|built| now.duration_since(built) < crate::live::EVERY) {
            return;
        }
        self.built = Some(now);
        let mut fields: Vec<(String, String)> = crate::live::string_fields(&self.raw).into_iter().filter(|(name, _)| self.fields.contains(name)).collect();
        // How much is written, also where no free text shows it (a list growing, seen: a decision
        // that ran 33 minutes with nothing on screen but "thinking").
        if !done && self.chars > 0 {
            fields.push(("size".to_owned(), format!("Writing the decision: {} characters so far", self.chars)));
        }
        let fields = if done { Some(fields) } else { self.throttle.due(fields, now) };
        let Some(fields) = fields else { return };
        if done && fields.is_empty() && self.event.fields.is_empty() {
            return;
        }
        self.event.fields = fields;
        self.event.done = done;
        if let Ok(value) = serde_json::to_value(&self.event) {
            journal.host().ctx().publish(chatflow_topics::LIVE, value);
        }
    }
}
