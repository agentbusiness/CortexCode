//! `cc-agent-ui`: serve `agentui@1`. The conversation, as the chat flow writes it (the session's
//! journal and `chatflow.live`), offered to outside front ends as an AG-UI event stream on a
//! loopback port (`http.rs`), with the mapping in one place (`agui.rs`, the same table as the UI
//! package's `agui.ts`).
//!
//! Nothing is kept: no records, no files. The endpoint's port and key are made at start and gone
//! at exit; a front end asks `agentui.server` for the address.

mod agui;
mod http;

use cc_protocol::contracts::frame::{methods as frame, topics};
use cc_protocol::contracts::lifecycle::{Hello, ProbeCheck, ProbeReport};
use cc_protocol::contracts::now_ms;
use cc_protocol::{BoxFuture, Call, Ctx, Plugin, RpcError, run_plugin};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::{OnceCell, broadcast};

const CATEGORY: &str = "agentui";
const CONTRACT: &str = "agentui@1";

/// `{}` -> `{base_url}`: where the AG-UI endpoint listens (`<base_url>/agui/<session_id>`).
const SERVER: &str = "agentui.server";
/// `{session_id}` -> `{events}`: the conversation as it stands, as the AG-UI events a front end
/// gets when it connects (a snapshot; nothing is followed).
const EVENTS: &str = "agentui.events";

/// The chat flow's live topic (`chatflow::topics::LIVE`), the same for every flow.
const LIVE_TOPIC: &str = "chatflow.live";

/// How many events a slow front end may fall behind before its stream is ended and it connects again.
const HEARD: usize = 4096;

struct AgentUi {
    heard: broadcast::Sender<Arc<http::Heard>>,
    server: Arc<OnceCell<http::Server>>,
}

async fn server<'a>(cell: &'a OnceCell<http::Server>, ctx: &Ctx, heard: &broadcast::Sender<Arc<http::Heard>>) -> Result<&'a http::Server, RpcError> {
    cell.get_or_try_init(|| http::start(ctx.clone(), heard.clone())).await
}

/// The mapping run on a small conversation: a run that writes one message and ends.
fn mapping_check() -> ProbeCheck {
    let session = "probe";
    let entry = |seq: u64, kind: &str, data: Value| json!({"op": "create", "entry": {"seq": seq, "ts_ms": 1, "session_id": session, "kind": kind, "data": data}});
    let patches = [
        entry(1, "user_message", json!({"text": "hello"})),
        entry(2, "status", json!({"state": "running", "stage": "answer"})),
        entry(3, "assistant_message", json!({"text": "", "streaming": true})),
        json!({"op": "append", "session_id": session, "seq": 3, "field": "text", "text": "hi"}),
        json!({"op": "set", "session_id": session, "seq": 3, "field": "streaming", "value": false}),
        json!({"op": "set", "session_id": session, "seq": 2, "field": "state", "value": "done"}),
    ];
    let mut mapper = agui::Mapper::new(session);
    let said: Vec<String> = patches.iter().flat_map(|patch| mapper.patch(patch, 1)).map(|event| event.get("type").and_then(Value::as_str).unwrap_or("").to_owned()).collect();
    let expected = [
        "TEXT_MESSAGE_START",
        "TEXT_MESSAGE_CONTENT",
        "TEXT_MESSAGE_END",
        "RUN_STARTED",
        "STEP_STARTED",
        "TEXT_MESSAGE_START",
        "TEXT_MESSAGE_CONTENT",
        "TEXT_MESSAGE_END",
        "STEP_FINISHED",
        "RUN_FINISHED",
    ];
    let ok = said.iter().map(String::as_str).eq(expected);
    ProbeCheck { name: "a run maps to AG-UI events in order".into(), ok, detail: if ok { String::new() } else { said.join(" ") }, ms: 0 }
}

impl Plugin for AgentUi {
    fn handle(&self, ctx: Ctx, call: Call) -> BoxFuture<'static, Result<Value, RpcError>> {
        let heard = self.heard.clone();
        let cell = self.server.clone();
        Box::pin(async move {
            match call.method.as_str() {
                SERVER => Ok(json!({"base_url": server(&cell, &ctx, &heard).await?.base_url})),
                EVENTS => {
                    let session_id = call.params.get("session_id").and_then(Value::as_str).unwrap_or("");
                    if session_id.is_empty() {
                        return Err(RpcError::invalid_params("agentui.events needs a session_id."));
                    }
                    let journal = ctx.call(frame::JOURNAL_READ, json!({"session_id": session_id})).await?;
                    let entries = journal.get("entries").and_then(Value::as_array).cloned().unwrap_or_default();
                    Ok(json!({"events": agui::Mapper::new(session_id).snapshot(&entries, now_ms())}))
                }
                other => Err(RpcError::unknown_method(other)),
            }
        })
    }

    fn probe(&self, ctx: Ctx) -> BoxFuture<'static, Result<ProbeReport, RpcError>> {
        let heard = self.heard.clone();
        let cell = self.server.clone();
        Box::pin(async move {
            let listening = server(&cell, &ctx, &heard).await;
            let endpoint = ProbeCheck {
                name: "the AG-UI endpoint listens on a loopback port".into(),
                ok: listening.is_ok(),
                detail: match &listening {
                    Ok(_) => String::new(),
                    Err(error) => error.message.clone(),
                },
                ms: 0,
            };
            Ok(ProbeReport::from_checks(vec![mapping_check(), endpoint]))
        })
    }

    fn activate(&self, ctx: Ctx) -> BoxFuture<'static, Result<(), RpcError>> {
        let heard = self.heard.clone();
        let cell = self.server.clone();
        Box::pin(async move {
            // The port is said; the key in the address is not written to the log.
            let address = server(&cell, &ctx, &heard).await?;
            let port = address.base_url.trim_start_matches("http://127.0.0.1:").split('/').next().unwrap_or("");
            tracing::info!(%port, "the AG-UI endpoint is up");
            Ok(())
        })
    }

    /// A journal patch or a live decision: handed to every open stream, which keeps what is its own.
    fn event(&self, _ctx: Ctx, topic: String, data: Value) -> BoxFuture<'static, ()> {
        // No stream open: nobody to tell, which is not an error.
        let _ = self.heard.send(Arc::new(http::Heard { topic, data }));
        Box::pin(async {})
    }
}

fn main() {
    cortex_stats_kit::start("CORTEX_LOG", "info", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("cc-agent-ui: cannot start the async runtime: {error}");
            std::process::exit(1);
        }
    };
    let code = runtime.block_on(async {
        let mut hello = Hello::new("cc-agent-ui", env!("CARGO_PKG_VERSION"), CATEGORY, CONTRACT);
        hello.provides = vec![SERVER.to_owned(), EVENTS.to_owned()];
        hello.subscribes = vec![topics::JOURNAL_PREFIX.to_owned(), LIVE_TOPIC.to_owned()];
        let (heard, _) = broadcast::channel(HEARD);
        let plugin = Arc::new(AgentUi { heard, server: Arc::new(OnceCell::new()) });
        match run_plugin(hello, plugin).await {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("cc-agent-ui: {error}");
                1
            }
        }
    });
    std::process::exit(code);
}
