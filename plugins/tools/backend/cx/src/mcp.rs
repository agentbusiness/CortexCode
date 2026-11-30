//! `cx mcp`: an MCP server over stdio for a frontier CLI (Claude Code, Codex) working as one of
//! CortexCode's agents (docs/FRONTIER-AGENTS.md). It is the CLI's only way to change files: every
//! tool call goes to the tools plugin as a call of the agent's own session (`tools.mcp.call`, held
//! to that session by the frame's command access), so the file reservations, the write sandbox,
//! the step log and undo cover the frontier agent as they cover a local one.
//!
//! Beside the session's model tools it offers lead questions/progress, the project's board,
//! `view_page` (fresh, session-owned browser evidence delivered as MCP image content) and the
//! project's mockups: tools to read, comment, approve and compare them, and resources a host can
//! show (`ui://design/<mockup>`, an MCP App page; `cortex://mockup/<mockup>/<screen>`, the raw
//! screen; `cortex://artifact/<id>`, a file the session made).
//!
//! The wire: JSON-RPC 2.0, one message per line on stdin and stdout (MCP's stdio transport).
//! Requests are served one after another, in the order they come.
//!
//! Two eras of MCP are answered by the one process (a dual-era server):
//! - a client that opens with `initialize` gets the revision it asked for, up to 2025-11-25;
//! - a request that carries its protocol version in `_meta` (2026-07-28) is served on its own:
//!   its capabilities are read from that `_meta`, its result says `resultType` and who served it,
//!   and a question for the person goes back as an `input_required` result, not as a request.
//!
//! The MCP Apps extension (`io.modelcontextprotocol/ui`, 2026-01-26) is advertised in both. Every
//! tool result keeps its text, because Claude Code and Codex draw no app.

use crate::client::{self, Client};
use serde_json::{Map, Value, json};
use std::collections::VecDeque;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines, Stdin, Stdout};

/// The revision answered to an `initialize` that asks for one this server does not know.
const PROTOCOL: &str = "2025-11-25";
/// Revisions with the `initialize` handshake.
const KNOWN_PROTOCOLS: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];
/// Revisions served request by request, with no handshake.
const STATELESS_PROTOCOLS: &[&str] = &["2026-07-28"];
/// Every revision this server answers, the newest first (`server/discover`, a refused version).
const SUPPORTED_PROTOCOLS: &[&str] = &["2026-07-28", "2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const META_CLIENT_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
const META_SERVER_INFO: &str = "io.modelcontextprotocol/serverInfo";

/// An MCP App page (MCP Apps 2026-01-26).
const APP_MIME: &str = "text/html;profile=mcp-app";
/// `ui://design/<mockup_id>`: one mockup as an MCP App page, its screens inside it.
const APP_PREFIX: &str = "ui://design/";
/// The page with no mockup in it: a host loads it once for `mockup_show` and passes each result on.
const APP_VIEWER: &str = "ui://design/viewer";
/// `cortex://mockup/<mockup_id>/<screen_id>`: one screen as a page of its own.
const SCREEN_PREFIX: &str = "cortex://mockup/";
/// `cortex://artifact/<id>`: a file the session made (a screenshot, a report).
const ARTIFACT_PREFIX: &str = "cortex://artifact/";
/// The page itself; `__CX_DATA__` is where the mockup goes.
const APP_PAGE: &str = include_str!("mockup_app.html");

const ASK_LEAD: &str = "ask_lead";
const TELL_LEAD: &str = "tell_lead";
const BOARD: &str = "board";
const VIEW_PAGE: &str = "view_page";
const MOCKUP_LIST: &str = "mockup_list";
const MOCKUP_SHOW: &str = "mockup_show";
const MOCKUP_COMMENT: &str = "mockup_comment";
const MOCKUP_APPROVE: &str = "mockup_approve";
const MOCKUP_COMPARE: &str = "mockup_compare";

/// Where the agent works, from the environment the agents plugin started the CLI with.
struct Scope {
    workspace: String,
    project_id: Option<String>,
    session_id: Option<String>,
    agent: String,
    /// The lead's tools only (a planning agent: read and run, never edit).
    lead: bool,
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

/// A JSON-RPC error answer.
struct Failure {
    code: i64,
    message: String,
    data: Option<Value>,
}

impl Failure {
    fn new(code: i64, message: impl Into<String>) -> Self {
        Self { code, message: message.into(), data: None }
    }
}

/// What the request being served says about its client.
#[derive(Default)]
struct Turn {
    /// The request's id, as the client wrote it.
    id: Value,
    /// Served on its own (2026-07-28): no handshake came before it and none is assumed.
    stateless: bool,
    /// The client can put a form in front of the person (elicitation, form mode).
    forms: bool,
    /// The client took the request back, or went away, while the person was asked: no answer.
    gone: bool,
}

/// What became of a question for the person.
enum Asked {
    Yes,
    No,
    /// The answer to give now: the client asks the person and sends the request again.
    Later(Value),
    /// This client cannot ask a person.
    Nobody,
    /// The request was taken back while the person was asked.
    Gone,
}

struct Server {
    scope: Scope,
    client: Option<Client>,
    lines: Lines<BufReader<Stdin>>,
    stdout: Stdout,
    /// Messages that came while a question of ours was with the client; served next, in order.
    pending: VecDeque<Value>,
    /// The request being served.
    turn: Turn,
    /// From `initialize`: the revision agreed and whether the client can show a form.
    handshake_version: String,
    handshake_forms: bool,
    /// Requests this server sent to the client (`elicitation/create`), counted for their ids.
    asked: u64,
    /// Reading stdin failed (not: it ended).
    failed: bool,
}

fn server_info() -> Value {
    json!({"name": "cortex", "version": env!("CARGO_PKG_VERSION")})
}

/// Whether a client's capabilities say it can show a form. An empty `elicitation` object means
/// form mode (the revisions before URL mode knew no other).
fn shows_forms(capabilities: Option<&Value>) -> bool {
    match capabilities.and_then(|capabilities| capabilities.get("elicitation")).and_then(Value::as_object) {
        Some(modes) => modes.is_empty() || modes.contains_key("form"),
        None => false,
    }
}

/// A string field of a record; empty when it is not there.
fn field<'a>(value: &'a Value, name: &str) -> &'a str {
    value.get(name).and_then(Value::as_str).unwrap_or_default()
}

/// A string argument of a tool call, trimmed; None when it is missing or empty.
fn argument<'a>(arguments: &'a Value, name: &str) -> Option<&'a str> {
    arguments.get(name).and_then(Value::as_str).map(str::trim).filter(|text| !text.is_empty())
}

/// A tool result that is one text.
fn answer(text: impl Into<String>, ok: bool) -> Value {
    json!({"content": [{"type": "text", "text": text.into()}], "isError": !ok})
}

fn plural(count: usize, word: &str) -> String {
    if count == 1 { format!("1 {word}") } else { format!("{count} {word}s") }
}

/// What a tool with an interface says about it: the MCP Apps form, and the two older keys some
/// hosts still read (`ui/resourceUri`, deprecated in MCP Apps; `openai/outputTemplate`, ChatGPT).
fn interface(uri: &str, visibility: &[&str]) -> Value {
    json!({"ui": {"resourceUri": uri, "visibility": visibility}, "ui/resourceUri": uri, "openai/outputTemplate": uri})
}

/// The comments of a mockup that still wait: written (`open`) or handed to the model (`sent`).
fn open_comments(mockup: &Value) -> Vec<&Value> {
    mockup
        .get("comments")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|comment| matches!(field(comment, "state"), "open" | "sent"))
        .collect()
}

fn screens(mockup: &Value) -> Vec<&Value> {
    let mut screens: Vec<&Value> = mockup.get("screens").and_then(Value::as_array).into_iter().flatten().collect();
    screens.sort_by_key(|screen| screen.get("order").and_then(Value::as_u64).unwrap_or(0));
    screens
}

fn screen_name<'a>(mockup: &'a Value, screen_id: &'a str) -> &'a str {
    screens(mockup).into_iter().find(|screen| field(screen, "id") == screen_id).map(|screen| field(screen, "name")).filter(|name| !name.is_empty()).unwrap_or(screen_id)
}

/// A mockup for a program (`structuredContent`, the page): the record, its screens and its open
/// comments. No screen's HTML: a result is read by a model too.
fn mockup_state(mockup: &Value) -> Value {
    let record = mockup.get("mockup").cloned().unwrap_or(Value::Null);
    let screens: Vec<Value> = screens(mockup).into_iter().cloned().collect();
    let comments: Vec<Value> = open_comments(mockup)
        .into_iter()
        .map(|comment| json!({"id": comment.get("id"), "screen_id": comment.get("screen_id"), "part": comment.get("part"), "text": comment.get("text"), "state": comment.get("state")}))
        .collect();
    let uri = format!("{APP_PREFIX}{}", field(&record, "id"));
    json!({"mockup": record, "screens": screens, "comments": comments, "uri": uri})
}

/// `Title (draft, version 3)`.
fn mockup_line(record: &Value) -> String {
    let version = record.get("version").and_then(Value::as_u64).unwrap_or(0);
    let status = match field(record, "status") {
        "approved" if record.get("approved_version").and_then(Value::as_u64) == Some(version) => "approved",
        "approved" => "changed since it was approved",
        _ => "draft",
    };
    format!("{} ({status}, version {version})", field(record, "title"))
}

/// A mockup for a reader: its line, its screens, its open comments as numbered sentences.
fn mockup_text(mockup: &Value) -> String {
    let record = mockup.get("mockup").cloned().unwrap_or(Value::Null);
    let mut lines = vec![mockup_line(&record)];
    let all = screens(mockup);
    if all.is_empty() {
        lines.push("No screens yet.".to_owned());
    } else {
        lines.push("Screens:".to_owned());
        for screen in all {
            let size = match (screen.get("width").and_then(Value::as_u64), screen.get("height").and_then(Value::as_u64)) {
                (Some(width), Some(height)) => format!("  {width}x{height}"),
                _ => String::new(),
            };
            let option = match field(screen, "option_of") {
                "" => String::new(),
                of => format!(" (an option of {of})"),
            };
            lines.push(format!("{}  {}{size}{option}", field(screen, "id"), field(screen, "name")));
        }
    }
    let open = open_comments(mockup);
    if open.is_empty() {
        lines.push("No open comments.".to_owned());
    } else {
        lines.push("Open comments:".to_owned());
        for (index, comment) in open.iter().enumerate() {
            let part = match field(comment, "part") {
                "" => String::new(),
                part => format!(", {part}"),
            };
            lines.push(format!("{}. {}{part}: {}", index + 1, screen_name(mockup, field(comment, "screen_id")), field(comment, "text")));
        }
    }
    lines.join("\n")
}

/// One screen as a whole page: its CSS goes into the document, which is made when the stored
/// HTML is only the body's content.
fn screen_document(html: &str, css: &str) -> String {
    let style = if css.trim().is_empty() { String::new() } else { format!("<style>{}</style>", css.replace("</style", "<\\/style")) };
    // ASCII lowercase keeps every byte where it was, so a place found in it is a place in `html`.
    let lower = html.to_ascii_lowercase();
    if !lower.contains("<html") && !lower.contains("<!doctype") {
        return format!("<!doctype html><html><head><meta charset=\"utf-8\">{style}</head><body>{html}</body></html>");
    }
    if style.is_empty() {
        return html.to_owned();
    }
    match lower.find("</head>").or_else(|| lower.find("<body")) {
        Some(at) => format!("{}{style}{}", &html[..at], &html[at..]),
        None => format!("{html}{style}"),
    }
}

/// The MCP App page with a mockup in it (`Value::Null`: the viewer, which waits for a result).
/// `<` is written as an escape, so no text of a screen can end the data block.
fn app_page(data: &Value) -> String {
    let data = serde_json::to_string(data).unwrap_or_else(|_| "null".to_owned()).replace('<', "\\u003c");
    APP_PAGE.replacen("__CX_DATA__", &data, 1)
}

/// What a host needs to draw the page: no domain at all (the page asks nothing of the network).
fn app_contents(uri: &str, page: String) -> Value {
    json!({"contents": [{
        "uri": uri,
        "mimeType": APP_MIME,
        "text": page,
        "_meta": {"ui": {
            "csp": {"connectDomains": [], "resourceDomains": [], "frameDomains": [], "baseUriDomains": []},
            "prefersBorder": true,
        }},
    }]})
}

/// Standard base64 with padding (a resource's `blob`).
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let group = (u32::from(chunk[0]) << 16) | (u32::from(chunk.get(1).copied().unwrap_or(0)) << 8) | u32::from(chunk.get(2).copied().unwrap_or(0));
        out.push(ALPHABET[(group >> 18) as usize & 63] as char);
        out.push(ALPHABET[(group >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { ALPHABET[(group >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { ALPHABET[group as usize & 63] as char } else { '=' });
    }
    out
}

fn failure(id: Value, failure: Failure) -> Value {
    let mut error = json!({"code": failure.code, "message": failure.message});
    if let Some(data) = failure.data {
        error["data"] = data;
    }
    json!({"jsonrpc": "2.0", "id": id, "error": error})
}

impl Server {
    /// The frame connection, made on first use and made again after it broke.
    async fn client(&mut self) -> Result<&mut Client, String> {
        if self.client.is_none() {
            let home = client::home_dir(None);
            let info = client::read_frame_info(&home)?;
            self.client = Some(Client::connect(&info).await?);
        }
        Ok(self.client.as_mut().expect("connected above"))
    }

    /// One call to the frame; a broken connection is made again once.
    async fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        for attempt in 0..2 {
            let client = self.client().await?;
            match client.call(method, params.clone()).await {
                Ok(value) => return Ok(value),
                Err(error)
                    if attempt == 0
                        && (error.code == cc_protocol::codes::CONNECTION_CLOSED
                            || (error.code == cc_protocol::codes::INTERNAL && (error.message.starts_with("send failed") || error.message.starts_with("connection error")))) =>
                {
                    self.client = None;
                }
                Err(error) => return Err(format!("{}: {}", error.code, error.message)),
            }
        }
        Err("the app is not reachable".to_owned())
    }

    /// One message to the client, on its own line. False when the client is gone.
    async fn write(&mut self, message: &Value) -> bool {
        let mut text = serde_json::to_string(message).unwrap_or_default();
        text.push('\n');
        self.stdout.write_all(text.as_bytes()).await.is_ok() && self.stdout.flush().await.is_ok()
    }

    /// The client's next message; None when stdin ended or could not be read. A line that is not
    /// JSON is answered as a parse error and the next one is read.
    async fn read(&mut self) -> Option<Value> {
        loop {
            let line = match self.lines.next_line().await {
                Ok(Some(line)) => line,
                Ok(None) => return None,
                Err(error) => {
                    eprintln!("cx mcp: cannot read stdin: {error}");
                    self.failed = true;
                    return None;
                }
            };
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<Value>(&line) {
                Ok(message) => return Some(message),
                Err(error) => {
                    let refused = failure(Value::Null, Failure::new(-32700, format!("parse error: {error}")));
                    if !self.write(&refused).await {
                        return None;
                    }
                }
            }
        }
    }

    async fn handle(&mut self, message: Value) -> Option<Value> {
        if !message.is_object() {
            return Some(failure(Value::Null, Failure::new(-32600, "invalid request: a message is a JSON object")));
        }
        let Some(method) = message.get("method").and_then(Value::as_str).map(str::to_owned) else {
            // An answer to a request of ours that is no longer waited for gets nothing; anything
            // else with an id and no method is not a request.
            let answers = message.get("result").is_some() || message.get("error").is_some();
            return match message.get("id") {
                Some(id) if !answers => Some(failure(id.clone(), Failure::new(-32600, "invalid request: no method"))),
                _ => None,
            };
        };
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        // A notification (no id) gets no answer.
        let id = message.get("id").cloned()?;

        // Which era the request is of: its own `_meta` says so, never an earlier request.
        let meta = params.get("_meta");
        let version = meta.and_then(|meta| meta.get(META_VERSION)).and_then(Value::as_str);
        let stateless = method != "initialize" && (version.is_some_and(|version| STATELESS_PROTOCOLS.contains(&version)) || (version.is_none() && method == "server/discover"));
        if let Some(version) = version
            && method != "initialize"
            && !SUPPORTED_PROTOCOLS.contains(&version)
        {
            let refused = Failure { code: -32022, message: "Unsupported protocol version".to_owned(), data: Some(json!({"supported": SUPPORTED_PROTOCOLS, "requested": version})) };
            return Some(failure(id, refused));
        }
        let capabilities = meta.and_then(|meta| meta.get(META_CLIENT_CAPABILITIES));
        // Every 2026-07-28 request names its client's capabilities; a probe (`server/discover`) is
        // answered without them, so a client finds out what this server is.
        if stateless && method != "server/discover" && !capabilities.is_some_and(Value::is_object) {
            return Some(failure(id, Failure::new(-32602, format!("invalid params: _meta has no {META_CLIENT_CAPABILITIES}"))));
        }
        let forms = if stateless { shows_forms(capabilities) } else { self.handshake_forms };
        self.turn = Turn { id: id.clone(), stateless, forms, gone: false };

        let result = match method.as_str() {
            "initialize" => Ok(self.initialize(&params).await),
            "server/discover" => Ok(self.discover().await),
            // 2026-07-28 has no ping.
            "ping" if !stateless => Ok(json!({})),
            "tools/list" => self.list().await,
            "tools/call" => Ok(self.tool_call(&params).await),
            "resources/list" => Ok(self.resources().await),
            "resources/templates/list" => Ok(Self::templates()),
            "resources/read" => self.resource_read(&params).await,
            "prompts/list" => Ok(json!({"prompts": []})),
            other => Err(Failure::new(-32601, format!("method not found: {other}"))),
        };
        if self.turn.gone {
            return None;
        }
        Some(match result {
            Ok(result) => {
                let cacheable = !matches!(method.as_str(), "initialize" | "ping" | "tools/call");
                json!({"jsonrpc": "2.0", "id": id, "result": self.finish(result, cacheable)})
            }
            Err(refused) => failure(id, refused),
        })
    }

    /// What a 2026-07-28 result carries beside its content: its type, who served it and, where the
    /// revision asks for it, how long it may be kept (not at all: the next request reads the app
    /// again). A result of the handshake era is left as it is.
    fn finish(&self, mut result: Value, cacheable: bool) -> Value {
        if !self.turn.stateless {
            return result;
        }
        if let Some(object) = result.as_object_mut() {
            if !object.contains_key("resultType") {
                object.insert("resultType".to_owned(), json!("complete"));
            }
            if cacheable {
                object.insert("ttlMs".to_owned(), json!(0));
                object.insert("cacheScope".to_owned(), json!("private"));
            }
            let meta = object.entry("_meta").or_insert_with(|| json!({}));
            if let Some(meta) = meta.as_object_mut() {
                meta.insert(META_SERVER_INFO.to_owned(), server_info());
            }
        }
        result
    }

    /// What this server offers. The handshake era says what it does not do (`listChanged`,
    /// `subscribe`); 2026-07-28 has neither word. The MCP Apps extension takes no settings from a
    /// server.
    fn capabilities(&self) -> Value {
        if self.turn.stateless {
            json!({"tools": {}, "resources": {}, "extensions": {"io.modelcontextprotocol/ui": {}}})
        } else {
            json!({
                "tools": {"listChanged": false},
                "resources": {"subscribe": false, "listChanged": false},
                "extensions": {"io.modelcontextprotocol/ui": {}},
            })
        }
    }

    /// The tools guide is the server's instructions: how each result reads and which tool to use.
    async fn instructions(&mut self) -> String {
        let guide = self
            .call("tools.mcp.list", json!({"workspace": self.scope.workspace, "lead": self.scope.lead}))
            .await
            .ok()
            .and_then(|listed| listed.get("guide").and_then(Value::as_str).map(str::to_owned))
            .unwrap_or_default();
        format!(
            "{guide}\nFor rendered pixels, use view_page with your tab id from run `cx browser open <url>`. Use run for browser actions; take a fresh snapshot after the page changes.\nFor a mockup: mockup_list gives its id, mockup_show its screens and open comments, mockup_compare what a built page still does differently."
        )
    }

    async fn initialize(&mut self, params: &Value) -> Value {
        let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL);
        let version = if KNOWN_PROTOCOLS.contains(&asked) { asked } else { PROTOCOL };
        self.handshake_version = version.to_owned();
        self.handshake_forms = shows_forms(params.get("capabilities"));
        let instructions = self.instructions().await;
        json!({
            "protocolVersion": version,
            "capabilities": self.capabilities(),
            "serverInfo": server_info(),
            "instructions": instructions,
        })
    }

    /// `server/discover` (2026-07-28): what `initialize` told, with no handshake.
    async fn discover(&mut self) -> Value {
        let instructions = self.instructions().await;
        json!({
            "supportedVersions": SUPPORTED_PROTOCOLS,
            "capabilities": self.capabilities(),
            "instructions": instructions,
        })
    }

    async fn list(&mut self) -> Result<Value, Failure> {
        let listed = self.call("tools.mcp.list", json!({"workspace": self.scope.workspace, "lead": self.scope.lead})).await.map_err(|error| Failure::new(-32603, error))?;
        let mut tools: Vec<Value> = listed
            .get("tools")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|tool| {
                json!({
                    "name": tool.get("name").cloned().unwrap_or(Value::Null),
                    "description": tool.get("description").cloned().unwrap_or(Value::Null),
                    "inputSchema": tool.get("input_schema").cloned().filter(Value::is_object).unwrap_or_else(|| json!({"type": "object"})),
                })
            })
            .collect();
        tools.push(json!({
            "name": ASK_LEAD,
            "description": "Ask your lead when the task is unclear or blocked; then end the turn as waiting.",
            "inputSchema": {
                "type": "object",
                "properties": {"question": {"type": "string", "description": "What you need decided or known, with what you found."}},
                "required": ["question"],
            },
        }));
        tools.push(json!({
            "name": TELL_LEAD,
            "description": "Tell your lead where the work stands (a step done, a finding); then go on working.",
            "inputSchema": {
                "type": "object",
                "properties": {"text": {"type": "string", "description": "One or two sentences: what is done, what you found, what comes next."}},
                "required": ["text"],
            },
        }));
        tools.push(json!({
            "name": BOARD,
            "description": "Read the project board: other agents' claims, hand-offs and blockers.",
            "inputSchema": {
                "type": "object",
                "properties": {"minutes": {"type": "integer", "description": "Only messages of the last N minutes (default 120)."}},
            },
        }));
        tools.push(json!({
            "name": VIEW_PAGE,
            "description": "See the current page or visible element; use run for browser actions.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": {"type": "string", "description": "Your tab id returned by run `cx browser open <url>`."},
                    "target": {"type": ["string", "null"], "description": "ref=N from the latest snapshot, or a CSS selector. Empty or null views the viewport."},
                },
                "required": ["tab_id"],
                "additionalProperties": false,
            },
        }));
        tools.push(json!({
            "name": MOCKUP_LIST,
            "description": "List this project's mockups with their ids. For one mockup's screens use mockup_show.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false},
        }));
        tools.push(json!({
            "name": MOCKUP_SHOW,
            "description": "Read one mockup: its screens and open comments. For the ids of all mockups use mockup_list.",
            "inputSchema": {
                "type": "object",
                "properties": {"mockup_id": {"type": "string", "description": "The mockup's id from mockup_list."}},
                "required": ["mockup_id"],
                "additionalProperties": false,
            },
            "_meta": interface(APP_VIEWER, &["model", "app"]),
        }));
        tools.push(json!({
            "name": MOCKUP_COMPARE,
            "description": "List what a built page does differently from a mockup screen. To see the page use view_page.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mockup_id": {"type": "string", "description": "The mockup's id from mockup_list."},
                    "screen_id": {"type": "string", "description": "The screen's id from mockup_show."},
                    "url": {"type": "string", "description": "The address of the built page, for example http://localhost:3000/export."},
                },
                "required": ["mockup_id", "screen_id", "url"],
                "additionalProperties": false,
            },
        }));
        // A planning agent reads and runs; it leaves no comment and approves nothing.
        if !self.scope.lead {
            tools.push(json!({
                "name": MOCKUP_COMMENT,
                "description": "Leave a comment on a mockup screen or on one part of it. To change the screen use mockup.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "mockup_id": {"type": "string", "description": "The mockup's id from mockup_list."},
                        "screen_id": {"type": "string", "description": "The screen's id from mockup_show."},
                        "part": {"type": "string", "description": "The part's data-cx value, for example p4. Leave it out for the whole screen."},
                        "text": {"type": "string", "description": "What should change, in one or two sentences."},
                    },
                    "required": ["mockup_id", "screen_id", "text"],
                    "additionalProperties": false,
                },
                "_meta": interface(APP_VIEWER, &["model", "app"]),
            }));
            tools.push(json!({
                "name": MOCKUP_APPROVE,
                "description": "Mark a mockup approved once the person said so. To ask for changes use mockup_comment.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "mockup_id": {"type": "string", "description": "The mockup's id from mockup_list."},
                        "confirm": {"type": "boolean", "description": "True only after the person agreed to approve with comments still open."},
                    },
                    "required": ["mockup_id"],
                    "additionalProperties": false,
                },
                "_meta": interface(APP_VIEWER, &["model", "app"]),
            }));
        }
        Ok(json!({"tools": tools}))
    }

    async fn tool_call(&mut self, params: &Value) -> Value {
        let name = params.get("name").and_then(Value::as_str).unwrap_or_default().to_owned();
        let arguments = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
        match name.as_str() {
            VIEW_PAGE => {
                return match self.view_page(&arguments).await {
                    Ok(result) => result,
                    Err(text) => answer(text, false),
                };
            }
            MOCKUP_LIST => return self.mockup_list().await,
            MOCKUP_SHOW => return self.mockup_show(&arguments).await,
            MOCKUP_COMPARE => return self.mockup_compare(&arguments).await,
            MOCKUP_COMMENT | MOCKUP_APPROVE if self.scope.lead => {
                return answer("A planning agent leaves no comment and approves nothing. Write it into your plan as a step for the worker.", false);
            }
            MOCKUP_COMMENT => return self.mockup_comment(&arguments).await,
            MOCKUP_APPROVE => return self.mockup_approve(params, &arguments).await,
            _ => {}
        }
        let (ok, text) = match name.as_str() {
            ASK_LEAD => self.ask_lead(&arguments).await,
            TELL_LEAD => self.tell_lead(&arguments).await,
            BOARD => self.board(&arguments).await,
            _ => match self.call("tools.mcp.call", json!({"workspace": self.scope.workspace, "name": name, "arguments": arguments, "lead": self.scope.lead})).await {
                Ok(result) => (
                    result.get("ok").and_then(Value::as_bool).unwrap_or(false),
                    result.get("text").and_then(Value::as_str).unwrap_or_default().to_owned(),
                ),
                Err(error) => (false, format!("The tool could not run ({error}). Try the call again; if it fails the same way, ask your lead.")),
            },
        };
        json!({"content": [{"type": "text", "text": text}], "isError": !ok})
    }

    /// The browser owns capture, tab authorization and artifact recording. The worker supplies
    /// no path and cx reads no file; the frame stamps this command connection's session.
    async fn view_page(&mut self, arguments: &Value) -> Result<Value, String> {
        let tab = arguments.get("tab_id").and_then(Value::as_str).map(str::trim).filter(|id| !id.is_empty())
            .ok_or_else(|| "Give your tab_id returned by run `cx browser open <url>`.".to_owned())?;
        let target = match arguments.get("target") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) if text.trim().is_empty() => None,
            Some(Value::String(text)) => Some(text.trim()),
            _ => return Err("Give target as ref=N or a CSS selector, or leave it empty for the viewport.".to_owned()),
        };
        let view = self.call("browser.view", json!({"tab_id": tab, "target": target})).await
            .map_err(|error| format!("The page could not be viewed ({error}). Use run to inspect the browser state."))?;
        let image = view.get("image").ok_or_else(|| "The browser returned no pixels. Update the browser plugin before viewing the page again.".to_owned())?;
        let mime = image.get("mime_type").and_then(Value::as_str).unwrap_or_default();
        let data = image.get("data").and_then(Value::as_str).unwrap_or_default();
        let side = |name: &str| view.get(name).and_then(Value::as_u64).is_some_and(|n| n > 0 && n <= 1536);
        if mime != "image/jpeg" || data.is_empty() || data.len() > 4 * (2 * 1024 * 1024_usize).div_ceil(3) || !side("width") || !side("height") {
            return Err("The browser returned an unsupported image. View a smaller visible element.".to_owned());
        }
        let field = |name: &str| view.get(name).and_then(Value::as_str).unwrap_or_default();
        let text = format!("{}\n{}\nScreenshot: {}", field("title"), field("url"), field("path"));
        Ok(json!({
            "content": [{"type": "text", "text": text}, {"type": "image", "data": data, "mimeType": mime}],
            "structuredContent": {
                "path": view.get("path"), "url": view.get("url"), "title": view.get("title"),
                "width": view.get("width"), "height": view.get("height"), "clip": view.get("clip"),
                "target": view.get("target"), "captured_ms": view.get("captured_ms"),
            },
            "isError": false,
        }))
    }

    /// The project this agent works in: from its environment, else from its session.
    async fn project(&mut self) -> Result<String, String> {
        if let Some(project_id) = self.scope.project_id.clone() {
            return Ok(project_id);
        }
        let none = "This agent has no project, so it has no mockups. Go on with the task as it is written.";
        let Some(session_id) = self.scope.session_id.clone() else { return Err(none.to_owned()) };
        let session = self.call("frame.session.get", json!({"id": session_id})).await.map_err(|_| none.to_owned())?;
        match session.get("project_id").and_then(Value::as_str).filter(|id| !id.is_empty()) {
            Some(project_id) => Ok(project_id.to_owned()),
            None => Err(none.to_owned()),
        }
    }

    /// One mockup with its screens and comments (`design.mockup.get`).
    async fn mockup(&mut self, mockup_id: &str) -> Result<Value, String> {
        self.call("design.mockup.get", json!({"mockup_id": mockup_id})).await.map_err(|error| format!("The mockup could not be read ({error}). Take its id from mockup_list."))
    }

    /// A mockup's state as a tool's result: the text for a reader, the state for a program, and
    /// the page that shows it for a host that draws one.
    fn mockup_result(text: String, mockup: &Value) -> Value {
        let state = mockup_state(mockup);
        let uri = field(&state, "uri").to_owned();
        json!({
            "content": [{"type": "text", "text": text}],
            "structuredContent": state,
            "_meta": interface(&uri, &["model", "app"]),
            "isError": false,
        })
    }

    async fn mockup_list(&mut self) -> Value {
        let project_id = match self.project().await {
            Ok(project_id) => project_id,
            Err(text) => return answer(text, false),
        };
        let listed = match self.call("design.mockup.list", json!({"project_id": project_id})).await {
            Ok(listed) => listed,
            Err(error) => return answer(format!("The mockups could not be listed ({error}). Go on without them and say so in your report."), false),
        };
        let mockups: Vec<Value> = listed.get("mockups").and_then(Value::as_array).cloned().unwrap_or_default();
        let lines: Vec<String> = mockups.iter().map(|record| format!("{}  {}", field(record, "id"), mockup_line(record))).collect();
        let text = if lines.is_empty() { "This project has no mockup. Write one with mockup.".to_owned() } else { lines.join("\n") };
        json!({"content": [{"type": "text", "text": text}], "structuredContent": {"mockups": mockups}, "isError": false})
    }

    async fn mockup_show(&mut self, arguments: &Value) -> Value {
        let Some(mockup_id) = argument(arguments, "mockup_id") else { return answer("Give the mockup_id from mockup_list.", false) };
        match self.mockup(mockup_id).await {
            Ok(mockup) => Self::mockup_result(mockup_text(&mockup), &mockup),
            Err(text) => answer(text, false),
        }
    }

    async fn mockup_comment(&mut self, arguments: &Value) -> Value {
        let Some(mockup_id) = argument(arguments, "mockup_id") else { return answer("Give the mockup_id from mockup_list.", false) };
        let Some(screen_id) = argument(arguments, "screen_id") else { return answer("Give the screen_id from mockup_show.", false) };
        let Some(text) = argument(arguments, "text") else { return answer("Write the comment in `text`.", false) };
        // A comment on a part names it by its stamp; one with no part is on the whole screen. The
        // design plugin measures the part, so no box is sent from here.
        let part = argument(arguments, "part").unwrap_or_default();
        let selector = if part.is_empty() { String::new() } else { format!("[data-cx=\"{part}\"]") };
        let comment = json!({
            "mockup_id": mockup_id, "screen_id": screen_id, "part": part, "selector": selector,
            "box": {"x": 0.0, "y": 0.0, "w": 0.0, "h": 0.0}, "text": text,
        });
        if let Err(error) = self.call("design.comment.create", comment).await {
            return answer(format!("The comment was not saved ({error}). Check the ids with mockup_show."), false);
        }
        match self.mockup(mockup_id).await {
            Ok(mockup) => {
                let said = format!("Comment saved on {}.", screen_name(&mockup, screen_id));
                Self::mockup_result(said, &mockup)
            }
            Err(_) => answer("Comment saved.", true),
        }
    }

    async fn mockup_approve(&mut self, params: &Value, arguments: &Value) -> Value {
        let Some(mockup_id) = argument(arguments, "mockup_id") else { return answer("Give the mockup_id from mockup_list.", false) };
        let mockup = match self.mockup(mockup_id).await {
            Ok(mockup) => mockup,
            Err(text) => return answer(text, false),
        };
        let record = mockup.get("mockup").cloned().unwrap_or(Value::Null);
        let title = field(&record, "title").to_owned();
        let version = record.get("version").and_then(Value::as_u64).unwrap_or(0);
        let open = open_comments(&mockup).len();
        let confirmed = arguments.get("confirm").and_then(Value::as_bool).unwrap_or(false);
        if open > 0 && !confirmed {
            // Approving over open comments is the person's call. The state names what was asked:
            // an answer about another mockup or an earlier version is not an answer to this.
            let question = format!("Approve \"{title}\" with {}?", plural(open, "open comment"));
            let state = format!("{MOCKUP_APPROVE} {mockup_id} v{version} {open}");
            match self.ask(params, "approve", &question, &state).await {
                Asked::Yes => {}
                Asked::No => return answer(format!("Not approved: the person said no. \"{title}\" keeps its {}; read them with mockup_show.", plural(open, "open comment")), false),
                Asked::Later(result) => return result,
                Asked::Nobody => {
                    return answer(
                        format!("\"{title}\" has {}. Ask your lead whether to approve it anyway (ask_lead); after a yes, call mockup_approve with confirm true.", plural(open, "open comment")),
                        false,
                    );
                }
                Asked::Gone => return Value::Null,
            }
        }
        let done = match self.call("design.approve", json!({"mockup_id": mockup_id})).await {
            Ok(done) => done,
            Err(error) => return answer(format!("The mockup was not approved ({error}). Read it again with mockup_show."), false),
        };
        let approved = done.get("version").and_then(|version| version.get("n")).and_then(Value::as_u64).unwrap_or(version);
        let said = format!("Approved version {approved} of \"{title}\".");
        match self.mockup(mockup_id).await {
            Ok(mockup) => Self::mockup_result(said, &mockup),
            Err(_) => answer(said, true),
        }
    }

    /// `design.compare.run`: the built page against the screen. First the count, then each
    /// difference as one numbered sentence, with where it comes from when the page says so.
    async fn mockup_compare(&mut self, arguments: &Value) -> Value {
        let Some(mockup_id) = argument(arguments, "mockup_id") else { return answer("Give the mockup_id from mockup_list.", false) };
        let Some(screen_id) = argument(arguments, "screen_id") else { return answer("Give the screen_id from mockup_show.", false) };
        let Some(url) = argument(arguments, "url") else { return answer("Give the built page's address in `url`.", false) };
        let mut compare = json!({"mockup_id": mockup_id, "screen_id": screen_id, "url": url});
        if let Some(session_id) = self.scope.session_id.clone() {
            compare["session_id"] = Value::String(session_id);
        }
        let compared = match self.call("design.compare.run", compare).await {
            Ok(compared) => compared,
            Err(error) => return answer(format!("The page could not be compared ({error}). Check that the page is running and the ids are from mockup_show."), false),
        };
        let differences: Vec<Value> = compared.get("differences").and_then(Value::as_array).cloned().unwrap_or_default();
        let pass = compared.get("pass").and_then(Value::as_bool).unwrap_or(differences.is_empty());
        let mut lines = Vec::new();
        if differences.is_empty() {
            lines.push(if pass { "0 differences: the page matches the screen.".to_owned() } else { "The page does not match the screen, and no single difference was named. See both with view_page.".to_owned() });
        } else {
            lines.push(format!("{}.", plural(differences.len(), "difference")));
            for (index, difference) in differences.iter().enumerate() {
                let source = match field(difference, "source") {
                    "" => String::new(),
                    source => format!(" ({source})"),
                };
                lines.push(format!("{}. {}{source}", index + 1, field(difference, "text")));
            }
        }
        // The top difference's part, approved then built: text first, then at most two pictures.
        let mut content = vec![json!({"type": "text", "text": ""})];
        if !pass && let Some(top) = differences.first() {
            let part = field(top, "part").to_owned();
            let width = top.get("width").and_then(Value::as_u64).and_then(|width| u32::try_from(width).ok()).filter(|width| *width > 0);
            let crops = self.crop_pair(mockup_id, screen_id, url, &part, width).await;
            if crops.len() == 2 {
                lines.push(format!("The pictures show the part {part} of difference 1: the approved screen, then the built page."));
                content.extend(crops);
            }
        }
        content[0] = json!({"type": "text", "text": lines.join("\n")});
        json!({
            "content": content,
            "structuredContent": {"pass": pass, "matched": compared.get("matched"), "differences": differences},
            "isError": false,
        })
    }

    /// One part (`[data-cx="<part>"]`) of a page in a background tab of this agent's session at
    /// `width` x `height`, as MCP image content; the tab is closed after. None when the browser
    /// cannot show it.
    async fn part_image(&mut self, url: &str, part: &str, width: u32, height: u32) -> Option<Value> {
        let opened = self.call("browser.open", json!({"url": url, "background": true, "width": width.max(1), "height": height.max(1)})).await.ok()?;
        let tab_id = field(&opened, "tab_id").to_owned();
        if tab_id.is_empty() {
            return None;
        }
        let selector = format!("[data-cx=\"{part}\"]");
        let scroll = format!(
            "(async () => {{ if (document.fonts) await document.fonts.ready; const el = document.querySelector({}); if (el) el.scrollIntoView({{ block: 'center', inline: 'center' }}); return !!el; }})()",
            serde_json::to_string(&selector).unwrap_or_default()
        );
        let mut image = None;
        let loaded = opened.get("load_error").and_then(Value::as_str).is_none_or(str::is_empty);
        if loaded
            && let Ok(found) = self.call("browser.eval", json!({"tab_id": tab_id, "expression": scroll})).await
            && found.get("value").and_then(Value::as_bool) == Some(true)
            && let Ok(view) = self.call("browser.view", json!({"tab_id": tab_id, "target": selector})).await
            && let Some(picture) = view.get("image")
        {
            let mime = field(picture, "mime_type");
            let data = field(picture, "data");
            if mime == "image/jpeg" && !data.is_empty() {
                image = Some(json!({"type": "image", "data": data, "mimeType": mime}));
            }
        }
        let _ = self.call("browser.close", json!({"tab_id": tab_id})).await;
        image
    }

    /// The crop pair of one difference: its part on the approved screen, then on the built page,
    /// at the screen's width (the difference's own when it names one). Empty unless both were taken.
    async fn crop_pair(&mut self, mockup_id: &str, screen_id: &str, url: &str, part: &str, width: Option<u32>) -> Vec<Value> {
        if part.is_empty() {
            return Vec::new();
        }
        let Ok(server) = self.call("design.server", json!({})).await else { return Vec::new() };
        let base_url = field(&server, "base_url").trim_end_matches('/').to_owned();
        let Ok(mockup) = self.mockup(mockup_id).await else { return Vec::new() };
        if base_url.is_empty() {
            return Vec::new();
        }
        let record = mockup.get("mockup").cloned().unwrap_or(Value::Null);
        // The version the comparison used: the approved one, else the current one.
        let version = record.get("approved_version").and_then(Value::as_u64).or_else(|| record.get("version").and_then(Value::as_u64)).unwrap_or(0);
        let screen = mockup.get("screens").and_then(Value::as_array).into_iter().flatten().find(|screen| field(screen, "id") == screen_id).cloned().unwrap_or(Value::Null);
        let side = |name: &str, default: u32| screen.get(name).and_then(Value::as_u64).and_then(|side| u32::try_from(side).ok()).filter(|side| *side > 0).unwrap_or(default);
        let (width, height) = (width.unwrap_or(side("width", 1280)), side("height", 800));
        let approved_url = format!("{base_url}/screen/{mockup_id}/{version}/{screen_id}");
        let Some(approved) = self.part_image(&approved_url, part, width, height).await else { return Vec::new() };
        let Some(built) = self.part_image(url, part, width, height).await else { return Vec::new() };
        vec![approved, built]
    }

    /// Put a yes-or-no question to the person, the way the request's revision has it.
    ///
    /// - 2026-07-28: the result is `input_required` with one `elicitation/create` under `key`; the
    ///   client asks and sends the same call again with `inputResponses` and our `requestState`.
    /// - The handshake era: an `elicitation/create` request of ours on stdout, and its answer is
    ///   read from stdin here. What else comes meanwhile is kept and served after.
    /// - A client that shows no form: nobody is asked, and the caller says what to do instead.
    async fn ask(&mut self, params: &Value, key: &str, question: &str, state: &str) -> Asked {
        if !self.turn.forms {
            return Asked::Nobody;
        }
        // A form with no field: Accept is the yes, Decline and Cancel are the no.
        let mut form = json!({"message": question, "requestedSchema": {"type": "object", "properties": {}}});
        if self.turn.stateless {
            form["mode"] = json!("form");
            let same = params.get("requestState").and_then(Value::as_str) == Some(state);
            let action = params.get("inputResponses").and_then(|responses| responses.get(key)).and_then(|response| response.get("action")).and_then(Value::as_str);
            return match action {
                Some("accept") if same => Asked::Yes,
                Some(_) if same => Asked::No,
                _ => {
                    let mut requests = Map::new();
                    requests.insert(key.to_owned(), json!({"method": "elicitation/create", "params": form}));
                    Asked::Later(json!({"resultType": "input_required", "inputRequests": requests, "requestState": state}))
                }
            };
        }
        // `mode` came with 2025-11-25; a request without it is a form in every revision.
        if self.handshake_version == "2025-11-25" {
            form["mode"] = json!("form");
        }
        self.asked += 1;
        let id = format!("cortex-{}", self.asked);
        if !self.write(&json!({"jsonrpc": "2.0", "id": id, "method": "elicitation/create", "params": form})).await {
            self.turn.gone = true;
            return Asked::Gone;
        }
        loop {
            let Some(message) = self.read().await else {
                self.turn.gone = true;
                return Asked::Gone;
            };
            let method = message.get("method").and_then(Value::as_str);
            if method.is_none() && message.get("id").and_then(Value::as_str) == Some(id.as_str()) {
                // An error answer: the client could not ask after all.
                return match message.get("result").and_then(|result| result.get("action")).and_then(Value::as_str) {
                    Some("accept") => Asked::Yes,
                    Some(_) => Asked::No,
                    None => Asked::Nobody,
                };
            }
            if method == Some("notifications/cancelled") && message.get("params").and_then(|params| params.get("requestId")) == Some(&self.turn.id) {
                self.turn.gone = true;
                return Asked::Gone;
            }
            self.pending.push_back(message);
        }
    }

    /// The session's artifacts, where the tools plugin lists them; none when it does not.
    async fn artifacts(&mut self) -> Vec<Value> {
        let Some(session_id) = self.scope.session_id.clone() else { return Vec::new() };
        self.call("tools.artifact.list", json!({"session_id": session_id}))
            .await
            .ok()
            .and_then(|listed| listed.get("artifacts").and_then(Value::as_array).cloned())
            .unwrap_or_default()
    }

    /// `resources/list`: every mockup of the project as a page, every screen as its own page,
    /// and the session's artifacts. A part of the app that is not running lists nothing.
    async fn resources(&mut self) -> Value {
        let mut resources = Vec::new();
        let mockups: Vec<Value> = match self.project().await {
            Ok(project_id) => self
                .call("design.mockup.list", json!({"project_id": project_id}))
                .await
                .ok()
                .and_then(|listed| listed.get("mockups").and_then(Value::as_array).cloned())
                .unwrap_or_default(),
            Err(_) => Vec::new(),
        };
        for record in &mockups {
            let mockup_id = field(record, "id");
            if mockup_id.is_empty() {
                continue;
            }
            let title = field(record, "title");
            resources.push(json!({
                "uri": format!("{APP_PREFIX}{mockup_id}"),
                "name": format!("mockup-{mockup_id}"),
                "title": title,
                "description": "The mockup's screens and open comments, with comment and approve.",
                "mimeType": APP_MIME,
            }));
            let Ok(mockup) = self.call("design.mockup.get", json!({"mockup_id": mockup_id})).await else { continue };
            for screen in screens(&mockup) {
                let screen_id = field(screen, "id");
                if screen_id.is_empty() {
                    continue;
                }
                resources.push(json!({
                    "uri": format!("{SCREEN_PREFIX}{mockup_id}/{screen_id}"),
                    "name": format!("mockup-{mockup_id}-{screen_id}"),
                    "title": format!("{title}: {}", field(screen, "name")),
                    "mimeType": "text/html",
                }));
            }
        }
        for artifact in self.artifacts().await {
            let artifact_id = field(&artifact, "id");
            if artifact_id.is_empty() {
                continue;
            }
            let path = field(&artifact, "path");
            let name = std::path::Path::new(path).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| artifact_id.to_owned());
            let mut resource = json!({"uri": format!("{ARTIFACT_PREFIX}{artifact_id}"), "name": name, "description": field(&artifact, "kind")});
            if !field(&artifact, "mime").is_empty() {
                resource["mimeType"] = json!(field(&artifact, "mime"));
            }
            if let Some(bytes) = artifact.get("bytes").and_then(Value::as_u64) {
                resource["size"] = json!(bytes);
            }
            resources.push(resource);
        }
        json!({"resources": resources})
    }

    /// `resources/templates/list`: the three kinds of address, for a client that builds one.
    fn templates() -> Value {
        json!({"resourceTemplates": [
            {
                "uriTemplate": "ui://design/{mockup_id}",
                "name": "mockup",
                "title": "Mockup",
                "description": "A mockup's screens and open comments, with comment and approve.",
                "mimeType": APP_MIME,
            },
            {
                "uriTemplate": "cortex://mockup/{mockup_id}/{screen_id}",
                "name": "mockup-screen",
                "title": "Mockup screen",
                "description": "One screen of a mockup as a page.",
                "mimeType": "text/html",
            },
            {
                "uriTemplate": "cortex://artifact/{artifact_id}",
                "name": "artifact",
                "title": "Artifact",
                "description": "A file this session made: a screenshot, a report.",
            },
        ]})
    }

    /// No such resource: `-32002` in the handshake era, `-32602` in 2026-07-28.
    fn no_resource(&self, uri: &str) -> Failure {
        Failure { code: if self.turn.stateless { -32602 } else { -32002 }, message: "Resource not found".to_owned(), data: Some(json!({"uri": uri})) }
    }

    /// A failed read of the design plugin: no such thing, or the plugin did not answer.
    fn unread(&self, uri: &str, error: String) -> Failure {
        if error.starts_with(cc_protocol::codes::NOT_FOUND) { self.no_resource(uri) } else { Failure::new(-32603, format!("the resource could not be read: {error}")) }
    }

    /// One screen as a whole page (`design.screen.read`).
    async fn screen(&mut self, mockup_id: &str, screen_id: &str) -> Result<String, String> {
        let read = self.call("design.screen.read", json!({"mockup_id": mockup_id, "screen_id": screen_id})).await?;
        Ok(screen_document(field(&read, "html"), field(&read, "css")))
    }

    async fn resource_read(&mut self, params: &Value) -> Result<Value, Failure> {
        let Some(uri) = params.get("uri").and_then(Value::as_str).map(str::to_owned) else {
            return Err(Failure::new(-32602, "invalid params: resources/read needs a uri"));
        };
        if uri == APP_VIEWER {
            return Ok(app_contents(&uri, app_page(&Value::Null)));
        }
        if let Some(mockup_id) = uri.strip_prefix(APP_PREFIX) {
            if mockup_id.is_empty() || mockup_id.contains('/') {
                return Err(self.no_resource(&uri));
            }
            let mockup = match self.call("design.mockup.get", json!({"mockup_id": mockup_id})).await {
                Ok(mockup) => mockup,
                Err(error) => return Err(self.unread(&uri, error)),
            };
            // The page carries every screen, so a host that passes nothing on still shows them.
            let mut documents = Map::new();
            let screen_ids: Vec<String> = screens(&mockup).into_iter().map(|screen| field(screen, "id").to_owned()).filter(|id| !id.is_empty()).collect();
            for screen_id in screen_ids {
                if let Ok(document) = self.screen(mockup_id, &screen_id).await {
                    documents.insert(screen_id, Value::String(document));
                }
            }
            let mut state = mockup_state(&mockup);
            state["documents"] = Value::Object(documents);
            return Ok(app_contents(&uri, app_page(&state)));
        }
        if let Some(rest) = uri.strip_prefix(SCREEN_PREFIX) {
            let Some((mockup_id, screen_id)) = rest.split_once('/').filter(|(mockup_id, screen_id)| !mockup_id.is_empty() && !screen_id.is_empty() && !screen_id.contains('/')) else {
                return Err(self.no_resource(&uri));
            };
            return match self.screen(mockup_id, screen_id).await {
                Ok(document) => Ok(json!({"contents": [{"uri": uri, "mimeType": "text/html", "text": document}]})),
                Err(error) => Err(self.unread(&uri, error)),
            };
        }
        if let Some(artifact_id) = uri.strip_prefix(ARTIFACT_PREFIX) {
            // Only a file the tools plugin lists for this session is read; the address names its
            // id, never a path.
            let Some(artifact) = self.artifacts().await.into_iter().find(|artifact| !artifact_id.is_empty() && field(artifact, "id") == artifact_id) else {
                return Err(self.no_resource(&uri));
            };
            let Ok(bytes) = std::fs::read(field(&artifact, "path")) else { return Err(self.no_resource(&uri)) };
            let mime = match field(&artifact, "mime") {
                "" => "application/octet-stream",
                mime => mime,
            };
            let reads_as_text = mime.starts_with("text/") || mime.ends_with("json") || mime.ends_with("xml");
            let content = match String::from_utf8(bytes) {
                Ok(text) if reads_as_text => json!({"uri": uri, "mimeType": mime, "text": text}),
                Ok(text) => json!({"uri": uri, "mimeType": mime, "blob": base64(text.as_bytes())}),
                Err(not_text) => json!({"uri": uri, "mimeType": mime, "blob": base64(not_text.as_bytes())}),
            };
            return Ok(json!({"contents": [content]}));
        }
        Err(self.no_resource(&uri))
    }

    /// A progress line for the lead (board kind `progress`, to the lead): the agents plugin puts it
    /// in the lead's conversation; the agent does not wait.
    async fn tell_lead(&mut self, arguments: &Value) -> (bool, String) {
        let text = arguments.get("text").and_then(Value::as_str).unwrap_or_default().trim().to_owned();
        if text.is_empty() {
            return (false, "Write what to tell in `text`.".to_owned());
        }
        let Some(project_id) = self.scope.project_id.clone() else { return (true, "There is no lead to tell. Go on with the task.".to_owned()) };
        let post = json!({"project_id": project_id, "kind": "progress", "author": self.scope.agent, "text": text, "refs": [], "to": "lead"});
        match self.call("memory.board.post", post).await {
            Ok(_) => (true, "Your lead has it. Go on with the task.".to_owned()),
            Err(error) => (false, format!("It did not reach the lead ({error}). Go on with the task; say it in your report.")),
        }
    }

    async fn ask_lead(&mut self, arguments: &Value) -> (bool, String) {
        let question = arguments.get("question").and_then(Value::as_str).unwrap_or_default().trim().to_owned();
        if question.is_empty() {
            return (false, "Write the question in `question`.".to_owned());
        }
        let Some(project_id) = self.scope.project_id.clone() else {
            return (false, "This agent has no project, so there is no lead to ask. Go on with the task as it is written.".to_owned());
        };
        // A `question` to the lead: the agents plugin wakes the lead when the turn ends `waiting`
        // (a `need` would wake it now, and again then).
        let post = json!({"project_id": project_id, "kind": "question", "author": self.scope.agent, "text": question, "refs": [], "to": "lead"});
        match self.call("memory.board.post", post).await {
            Ok(_) => (true, "Your lead has the question. End your turn now: status `waiting`, the question in `question`. The answer comes as your next message.".to_owned()),
            Err(error) => (false, format!("The question did not reach the lead ({error}). End your turn with status `blocked` and the question in `summary`.")),
        }
    }

    async fn board(&mut self, arguments: &Value) -> (bool, String) {
        let Some(project_id) = self.scope.project_id.clone() else { return (true, "There is no project board for this agent.".to_owned()) };
        let minutes = arguments.get("minutes").and_then(Value::as_u64).unwrap_or(120).max(1);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|elapsed| elapsed.as_millis() as u64).unwrap_or(0);
        let since = now.saturating_sub(minutes * 60_000);
        match self.call("memory.board.list", json!({"project_id": project_id, "since_ms": since})).await {
            Ok(listed) => {
                let lines: Vec<String> = listed
                    .get("messages")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .map(|message| {
                        let field = |name: &str| message.get(name).and_then(Value::as_str).unwrap_or_default().to_owned();
                        let to = message.get("to").and_then(Value::as_str).map(|to| format!(" to {to}")).unwrap_or_default();
                        format!("{} ({}{to}): {}", field("author"), field("kind"), field("text"))
                    })
                    .collect();
                if lines.is_empty() { (true, format!("Nothing on the board in the last {minutes} minutes.")) } else { (true, lines.join("\n")) }
            }
            Err(error) => (false, format!("The board could not be read ({error}).")),
        }
    }
}

/// Serve MCP on stdin and stdout until the client closes stdin. Returns the exit code.
pub async fn serve() -> i32 {
    let workspace = env("CORTEX_WORKSPACE").unwrap_or_else(|| std::env::current_dir().unwrap_or_default().to_string_lossy().into_owned());
    let scope = Scope {
        workspace,
        project_id: env("CORTEX_PROJECT_ID"),
        session_id: env("CORTEX_SESSION_ID"),
        agent: env("CORTEX_AGENT").unwrap_or_else(|| "agent".to_owned()),
        lead: env("CORTEX_MCP_LEAD").is_some(),
    };
    let mut server = Server {
        scope,
        client: None,
        lines: BufReader::new(tokio::io::stdin()).lines(),
        stdout: tokio::io::stdout(),
        pending: VecDeque::new(),
        turn: Turn::default(),
        handshake_version: PROTOCOL.to_owned(),
        handshake_forms: false,
        asked: 0,
        failed: false,
    };
    loop {
        // What came while the person was asked is served first, in the order it came.
        let message = match server.pending.pop_front() {
            Some(message) => message,
            None => match server.read().await {
                Some(message) => message,
                None => break,
            },
        };
        let reply = match message {
            // A batch (an array) is answered as one array of the answers its requests get.
            Value::Array(batch) => {
                let mut answers = Vec::new();
                for message in batch {
                    if let Some(answer) = server.handle(message).await {
                        answers.push(answer);
                    }
                }
                (!answers.is_empty()).then(|| Value::Array(answers))
            }
            message => server.handle(message).await,
        };
        if let Some(reply) = reply
            && !server.write(&reply).await
        {
            break;
        }
    }
    if let Some(client) = server.client.take() {
        client.close().await;
    }
    if server.failed { 1 } else { 0 }
}
