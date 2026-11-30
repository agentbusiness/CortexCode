//! The MCP client: CortexCode connects to outside MCP servers the person added, so their tools
//! reach the model beside its own and their interfaces reach the conversation. (`cx mcp` is the
//! other direction: CortexCode as a server.) Nothing is connected to that the person did not add.
//!
//! ```text
//! (:McpServer {key: name, transport, command, args (list), cwd, url, env_names (list),
//!     header_names (list), enabled, added_ms, pid})-[:ON]->(:Machine)
//! ```
//!
//! The record is the node; the values of `env_names` and `header_names` are in the Keychain
//! ([`crate::mcp_secrets`]). `pid` is the process group of a running stdio server (0: none), so a
//! successor of this plugin stops one that was left behind.
//!
//! - **Wire** ([`crate::mcp_wire`]): stdio and streamable HTTP.
//! - **Revisions**: a server that answers `server/discover` with 2026-07-28 is spoken to without
//!   a handshake (every request carries the revision and this client's capabilities in `_meta`);
//!   any other gets `initialize` (2025-11-25, or the earlier revision it answers with) and
//!   `notifications/initialized`.
//! - **Tools**: `tools/list` (paged), offered to the model as `<server>__<tool>` when the tool's
//!   `_meta.ui.visibility` is absent or holds `model`; `tools/call` in ask mode waits for the
//!   person once per tool and session (class `mcp:<server>__<tool>`).
//! - **Interfaces** (MCP Apps, `io.modelcontextprotocol/ui`): a tool, or its result, that names a
//!   UI resource (`_meta.ui.resourceUri`) has it read with `resources/read`, and the page goes to
//!   the conversation in `display.ui` with format `mcp-app`. A call that comes from such a page
//!   ([`UiOrigin`]) gets only tools of the page's own server whose visibility holds `app`.
//! - **Questions** (elicitation): a form the server asks with becomes `display.ui` of format
//!   `form` with a `resume`; the chat flow shows it and hands the answer back through
//!   `tools.mcp.answer`. An address the server wants opened is shown in the result, never opened.
//!
//! A server that dies is started again when it is next used, after a pause that grows with each
//! failure in a row.

use crate::core::Core;
use crate::graph;
use crate::host::Host;
use crate::mcp_secrets as secrets;
use crate::mcp_wire::{Incoming, Launch, Trouble, Wire, WireError};
use crate::repair::json::parse_lenient;
use crate::util;
use cc_protocol::contracts::chatflow::{Attachment, attachment_kinds, form_fields, kinds as chat_kinds, ui_formats, ui_states};
use cc_protocol::contracts::frame::{JournalReadResult, methods as frame_methods};
use cc_protocol::contracts::model::{ToolCall, ToolSpec};
use cc_protocol::contracts::tools::{
    ExecContext, McpAnswerParams, McpConnectParams, McpServerInfo, McpServerTool, ToolOutcome, UiOrigin, approval_classes, display_keys, mcp_states, mcp_transports, topics,
};
use cc_protocol::{RpcError, codes};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

/// The revision asked for in `initialize`.
const HANDSHAKE_VERSION: &str = "2025-11-25";
/// Revisions with the `initialize` handshake this client speaks.
const HANDSHAKE_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
/// The revision without a handshake.
const STATELESS_VERSION: &str = "2026-07-28";

const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const META_CLIENT_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
const META_CLIENT_INFO: &str = "io.modelcontextprotocol/clientInfo";
const META_SERVER_INFO: &str = "io.modelcontextprotocol/serverInfo";

/// The MCP Apps extension.
const UI_EXTENSION: &str = "io.modelcontextprotocol/ui";
/// An MCP App page (MCP Apps 2026-01-26).
const APP_MIME: &str = "text/html;profile=mcp-app";
/// The MIME type the OpenAI Apps SDK used for the same thing.
const LEGACY_MIME: &str = "text/html+skybridge";

/// How long a server gets to answer `server/discover` before `initialize` is tried.
const DISCOVER_LIMIT: Duration = Duration::from_secs(15);
/// How long the handshake may take (a server started with `npx` may download itself first).
const HANDSHAKE_LIMIT: Duration = Duration::from_secs(90);
/// How long a list or a resource may take.
const READ_LIMIT: Duration = Duration::from_secs(30);
/// How long the tool list waits for a server that is still starting.
const SPEC_WAIT: Duration = Duration::from_secs(20);
/// A connection of the handshake era not used for this long is asked whether it still answers.
const IDLE_CHECK: Duration = Duration::from_secs(300);
const PING_LIMIT: Duration = Duration::from_secs(5);
/// A stateless server's tool list is read again after this long when it gave no `ttlMs`.
const STATELESS_LIST_AGE: Duration = Duration::from_secs(300);
/// The longest name a model's tool may have.
const TOOL_NAME_CHARS: usize = 64;
/// The longest description a tool has in the model's list (the tools guide's rule).
const DESCRIPTION_CHARS: usize = 100;
/// Bytes of one picture or file in a tool result kept in an interface's copy of that result.
const PAGE_BLOB_BYTES: usize = 64 * 1024;

/// One outside server, as recorded.
#[derive(Debug, Clone, Default, PartialEq)]
struct Record {
    name: String,
    transport: String,
    command: String,
    args: Vec<String>,
    cwd: String,
    url: String,
    /// Names only; the values are in the Keychain.
    env: Vec<String>,
    headers: Vec<String>,
    enabled: bool,
    added_ms: u64,
}

impl Record {
    fn stdio(&self) -> bool {
        self.transport != mcp_transports::HTTP
    }

    /// The node and its edge. Every property is written (an empty one as `null`, which removes
    /// it), so a changed server leaves nothing of the old one behind.
    fn batch(&self, pid: i32) -> graph::Batch {
        let text = |value: &str| if value.is_empty() { Value::Null } else { json!(value) };
        let list = |values: &[String]| if values.is_empty() { Value::Null } else { json!(values) };
        let mut props = Map::new();
        props.insert("transport".to_owned(), json!(self.transport));
        props.insert("command".to_owned(), text(&self.command));
        props.insert("args".to_owned(), list(&self.args));
        props.insert("cwd".to_owned(), text(&self.cwd));
        props.insert("url".to_owned(), text(&self.url));
        props.insert("env_names".to_owned(), list(&self.env));
        props.insert("header_names".to_owned(), list(&self.headers));
        props.insert("enabled".to_owned(), json!(self.enabled));
        props.insert("added_ms".to_owned(), json!(self.added_ms));
        props.insert("pid".to_owned(), json!(pid.max(0)));
        let me = graph::gref("McpServer", &self.name);
        graph::Batch::workspace(vec![graph::node("McpServer", &self.name, props)], vec![graph::edge(&me, "ON", &graph::machine())], Vec::new())
    }

    /// A record read back from its node, and the process group it last ran as.
    fn from_node(props: &Map<String, Value>) -> Option<(Record, i32)> {
        let name = graph::text(props, "key");
        if name.is_empty() {
            return None;
        }
        let list = |key: &str| props.get(key).and_then(Value::as_array).map(|items| items.iter().filter_map(|item| item.as_str().map(str::to_owned)).collect()).unwrap_or_default();
        let record = Record {
            name,
            transport: graph::text(props, "transport"),
            command: graph::text(props, "command"),
            args: list("args"),
            cwd: graph::text(props, "cwd"),
            url: graph::text(props, "url"),
            env: list("env_names"),
            headers: list("header_names"),
            enabled: props.get("enabled").and_then(Value::as_bool).unwrap_or(true),
            added_ms: graph::number(props, "added_ms"),
        };
        Some((record, graph::number(props, "pid") as i32))
    }
}

/// One tool of a server.
#[derive(Debug, Clone)]
struct Tool {
    /// The server's own name for it.
    name: String,
    /// `<server>__<tool>`: the name the model calls it by.
    model_name: String,
    title: String,
    /// The description in the model's list.
    short: String,
    /// The arguments' schema as the model gets it (with `intent`).
    parameters: Value,
    /// `intent` is the server's own argument: it is sent on, not taken out.
    own_intent: bool,
    for_model: bool,
    for_app: bool,
    /// The `ui://` resource the tool names as its interface.
    page: Option<String>,
}

/// The `ui://` resource a tool (or its result) names in its `_meta`: `ui.resourceUri`, the flat
/// `ui/resourceUri` of early servers, or the Apps SDK's `openai/outputTemplate`.
fn resource_uri(meta: Option<&Value>) -> Option<String> {
    let meta = meta?;
    let named = meta
        .pointer("/ui/resourceUri")
        .and_then(Value::as_str)
        .or_else(|| meta.get("ui/resourceUri").and_then(Value::as_str))
        .or_else(|| meta.get("openai/outputTemplate").and_then(Value::as_str))?
        .trim();
    // Only a page of the server itself: never an address on the network.
    named.starts_with("ui://").then(|| named.to_owned())
}

/// A server's name here, from what the person typed: lower case, with letters, digits, `-` and
/// `_`, no `__` (which parts a tool's name from its server's), at most 32 characters.
pub fn clean_name(raw: &str) -> String {
    let mut out = String::new();
    for c in raw.trim().chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with(['-', '_']) {
            out.push(if c == '_' { '_' } else { '-' });
        }
    }
    let out: String = out.trim_end_matches(['-', '_']).chars().take(32).collect();
    out.trim_end_matches(['-', '_']).to_owned()
}

/// A tool's name as part of a model tool's name: letters, digits, `_` and `-`.
fn clean_tool(raw: &str) -> String {
    let cleaned: String = raw.trim().chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
    if cleaned.is_empty() { "tool".to_owned() } else { cleaned }
}

/// A tool's description for the model's list. Every other description there is written for the
/// local model by this app; this is the one place a description is not ours. It is the server's
/// text for any client, so the list's rule is applied to it: the first sentence, and when that is
/// still over 100 characters, its words up to there. The model is asked nothing about it.
fn short_description(text: &str, fallback: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let flat = if flat.is_empty() { fallback.split_whitespace().collect::<Vec<_>>().join(" ") } else { flat };
    // The first sentence: up to a full stop, question or exclamation mark followed by a space.
    let mut end = flat.len();
    let bytes = flat.as_bytes();
    for (index, c) in flat.char_indices() {
        if matches!(c, '.' | '!' | '?') && bytes.get(index + 1) == Some(&b' ') && index >= 12 {
            end = index + 1;
            break;
        }
    }
    let first = &flat[..end];
    if first.chars().count() <= DESCRIPTION_CHARS {
        return first.to_owned();
    }
    let mut out = String::new();
    for word in first.split(' ') {
        let more = word.chars().count() + usize::from(!out.is_empty());
        if out.chars().count() + more > DESCRIPTION_CHARS {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    if out.is_empty() {
        return first.chars().take(DESCRIPTION_CHARS).collect();
    }
    out.trim_end_matches([',', ';', ':', '(', '-']).trim_end().to_owned()
}

/// One entry of `tools/list` as a [`Tool`]; None when it has no name. `taken`: the model names
/// already given for this server (two tools that clean to one name get a number).
fn tool_of(server: &str, raw: &Value, taken: &mut HashSet<String>) -> Option<Tool> {
    let name = raw.get("name").and_then(Value::as_str).map(str::trim).filter(|name| !name.is_empty())?.to_owned();
    let meta = raw.get("_meta");
    let visibility: Option<Vec<&str>> = meta.and_then(|meta| meta.pointer("/ui/visibility")).and_then(Value::as_array).map(|items| items.iter().filter_map(Value::as_str).collect());
    let for_model = visibility.as_ref().is_none_or(|open| open.contains(&"model"));
    let for_app = visibility.as_ref().is_none_or(|open| open.contains(&"app"));
    let room = TOOL_NAME_CHARS.saturating_sub(server.len() + 2).max(8);
    let base: String = clean_tool(&name).chars().take(room).collect();
    let mut model_name = format!("{server}__{base}");
    let mut copy = 2;
    while taken.contains(&model_name) {
        let suffix = format!("_{copy}");
        let kept: String = base.chars().take(room.saturating_sub(suffix.len())).collect();
        model_name = format!("{server}__{kept}{suffix}");
        copy += 1;
    }
    taken.insert(model_name.clone());
    let title = raw
        .get("title")
        .and_then(Value::as_str)
        .or_else(|| raw.pointer("/annotations/title").and_then(Value::as_str))
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or(&name)
        .to_owned();
    let described = raw.get("description").and_then(Value::as_str).unwrap_or("");
    let short = short_description(described, &format!("{title} ({server})"));
    let mut parameters = match raw.get("inputSchema") {
        Some(Value::Object(schema)) => Value::Object(schema.clone()),
        _ => json!({"type": "object", "properties": {}}),
    };
    if !parameters.get("properties").is_some_and(Value::is_object) {
        parameters["properties"] = json!({});
    }
    let own_intent = parameters.pointer("/properties/intent").is_some();
    if !own_intent {
        // Every call of the model says what it is for; the server does not get it.
        parameters["properties"]["intent"] = json!({"type": "string", "description": "What this call is for, in a few words (the user sees it)."});
    }
    Some(Tool { name, model_name, title, short, parameters, own_intent, for_model, for_app, page: resource_uri(meta) })
}

/// What a server's page is: its HTML and what it declared it needs.
#[derive(Debug, Clone)]
struct Page {
    html: String,
    csp: Value,
    permissions: Value,
    mime: String,
}

/// A resource's MIME type as compared: lower case, no spaces.
fn mime_key(mime: &str) -> String {
    mime.to_ascii_lowercase().chars().filter(|c| !c.is_whitespace()).collect()
}

/// The revision spoken with a server.
#[derive(Debug, Clone)]
struct Era {
    stateless: bool,
    version: String,
}

/// The tools a connection last listed.
struct Listing {
    tools: Arc<Vec<Tool>>,
    at: Instant,
    /// How long the server said the list holds (`ttlMs`).
    fresh_for: Option<Duration>,
    /// The server said its tools changed.
    stale: bool,
}

/// What this client tells a server it can do: show a form or an address the server asks with,
/// and draw MCP App pages.
fn client_capabilities() -> Value {
    let mut extensions = Map::new();
    extensions.insert(UI_EXTENSION.to_owned(), json!({"mimeTypes": [APP_MIME]}));
    json!({"elicitation": {"form": {}, "url": {}}, "extensions": extensions})
}

fn client_info() -> Value {
    json!({"name": "cortexcode", "title": "CortexCode", "version": env!("CARGO_PKG_VERSION")})
}

/// A question of the server's that came as a request of its own (the handshake era).
type ServerAsk = (Value, Value);

/// One connection to a server.
struct Live {
    wire: Arc<Wire>,
    era: OnceLock<Era>,
    /// What the server calls itself.
    title: Mutex<String>,
    listing: Mutex<Listing>,
    /// The pages read from this connection, by their `ui://` address.
    pages: Mutex<HashMap<String, Page>>,
    /// The tool calls waiting for the server, oldest first: a question of the server's goes to the
    /// newest (the protocol does not say which call a question belongs to).
    calls: Mutex<Vec<(u64, mpsc::UnboundedSender<ServerAsk>)>>,
    call_seq: AtomicU64,
    used: Mutex<Instant>,
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Live {
    fn new(wire: Arc<Wire>) -> Arc<Live> {
        Arc::new(Live {
            wire,
            era: OnceLock::new(),
            title: Mutex::new(String::new()),
            listing: Mutex::new(Listing { tools: Arc::new(Vec::new()), at: Instant::now(), fresh_for: None, stale: false }),
            pages: Mutex::new(HashMap::new()),
            calls: Mutex::new(Vec::new()),
            call_seq: AtomicU64::new(1),
            used: Mutex::new(Instant::now()),
        })
    }

    fn stateless(&self) -> bool {
        self.era.get().is_some_and(|era| era.stateless)
    }

    fn version(&self) -> String {
        self.era.get().map(|era| era.version.clone()).unwrap_or_default()
    }

    /// `params` as this connection's revision wants them: a stateless request names the revision,
    /// this client and what it can do in its own `_meta`.
    fn dressed(&self, params: Value) -> Value {
        if !self.stateless() {
            return params;
        }
        let mut params = match params {
            Value::Object(map) => Value::Object(map),
            _ => json!({}),
        };
        if !params.get("_meta").is_some_and(Value::is_object) {
            params["_meta"] = json!({});
        }
        params["_meta"][META_VERSION] = json!(STATELESS_VERSION);
        params["_meta"][META_CLIENT_CAPABILITIES] = client_capabilities();
        params["_meta"][META_CLIENT_INFO] = client_info();
        params
    }

    async fn request(&self, method: &str, params: Value, limit: Option<Duration>, about: Option<&str>) -> Result<Value, WireError> {
        *locked(&self.used) = Instant::now();
        self.wire.request(method, self.dressed(params), limit, about).await
    }

    fn tools(&self) -> Arc<Vec<Tool>> {
        locked(&self.listing).tools.clone()
    }

    /// Whether the list should be read again before it is used.
    fn list_is_old(&self) -> bool {
        let listing = locked(&self.listing);
        listing.stale || listing.fresh_for.is_some_and(|fresh_for| listing.at.elapsed() >= fresh_for)
    }

    /// `tools/list`, every page of it.
    async fn list(&self, server: &str) -> Result<Arc<Vec<Tool>>, WireError> {
        let mut tools: Vec<Tool> = Vec::new();
        let mut taken = HashSet::new();
        let mut cursor: Option<String> = None;
        let mut fresh_for = None;
        // Bounded: a server that keeps handing out cursors is not followed for ever.
        for _ in 0..200 {
            let params = match &cursor {
                Some(cursor) => json!({"cursor": cursor}),
                None => Value::Null,
            };
            let page = self.request("tools/list", params, Some(READ_LIMIT), None).await?;
            for raw in page.get("tools").and_then(Value::as_array).into_iter().flatten() {
                if let Some(tool) = tool_of(server, raw, &mut taken) {
                    tools.push(tool);
                }
            }
            if let Some(ms) = page.get("ttlMs").and_then(Value::as_u64) {
                fresh_for = Some(Duration::from_millis(ms));
            }
            cursor = page.get("nextCursor").and_then(Value::as_str).filter(|next| !next.is_empty()).map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }
        // 2026-07-28 has no notification unless asked for one (`subscriptions/listen`, which this
        // client does not open): the list is read again when its `ttlMs` has passed.
        if self.stateless() {
            fresh_for = Some(fresh_for.filter(|age| *age >= Duration::from_secs(5)).unwrap_or(STATELESS_LIST_AGE));
        } else {
            fresh_for = None;
        }
        let tools = Arc::new(tools);
        *locked(&self.listing) = Listing { tools: tools.clone(), at: Instant::now(), fresh_for, stale: false };
        Ok(tools)
    }

    /// The page at `uri`, read once per connection (`resources/read`).
    async fn page(&self, uri: &str) -> Result<Page, String> {
        if let Some(page) = locked(&self.pages).get(uri).cloned() {
            return Ok(page);
        }
        let read = self.request("resources/read", json!({"uri": uri}), Some(READ_LIMIT), Some(uri)).await.map_err(|error| error.message)?;
        let contents = read.get("contents").and_then(Value::as_array).cloned().unwrap_or_default();
        let content = contents
            .iter()
            .find(|content| {
                let mime = mime_key(content.get("mimeType").and_then(Value::as_str).unwrap_or(""));
                mime == APP_MIME || mime == LEGACY_MIME
            })
            .ok_or_else(|| format!("{uri} is not an interface page ({APP_MIME})"))?;
        let html = match (content.get("text").and_then(Value::as_str), content.get("blob").and_then(Value::as_str)) {
            (Some(text), _) => text.to_owned(),
            (None, Some(blob)) => String::from_utf8(decode_base64(blob).ok_or_else(|| format!("{uri} could not be decoded"))?).map_err(|_| format!("{uri} is not text"))?,
            (None, None) => return Err(format!("{uri} came without its page")),
        };
        if html.trim().is_empty() {
            return Err(format!("{uri} is an empty page"));
        }
        let declared = content.pointer("/_meta/ui");
        let object = |key: &str| declared.and_then(|declared| declared.get(key)).filter(|value| value.is_object()).cloned().unwrap_or(Value::Null);
        let page = Page { html, csp: object("csp"), permissions: object("permissions"), mime: mime_key(content.get("mimeType").and_then(Value::as_str).unwrap_or(APP_MIME)) };
        locked(&self.pages).insert(uri.to_owned(), page.clone());
        Ok(page)
    }

    /// A tool call starts waiting: questions of the server's reach it through `asks`.
    fn enter(&self, asks: mpsc::UnboundedSender<ServerAsk>) -> u64 {
        let seq = self.call_seq.fetch_add(1, Ordering::SeqCst);
        locked(&self.calls).push((seq, asks));
        seq
    }

    fn leave(&self, seq: u64) {
        locked(&self.calls).retain(|(known, _)| *known != seq);
    }
}

/// Standard base64 (padding or not), as MCP sends pictures and blobs; whitespace is skipped.
fn decode_base64(text: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    let packed: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    base64::engine::general_purpose::STANDARD
        .decode(packed.as_bytes())
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(packed.trim_end_matches('=').as_bytes()))
        .ok()
}

/// How a server's connection stands when it is not running.
#[derive(Default)]
struct Health {
    /// Why the last try failed, or why the connection was lost.
    reason: Option<String>,
    /// Failures in a row.
    failures: u32,
    last_failure: Option<Instant>,
}

/// How long after `failures` failures in a row a server is left alone before the next try.
fn pause_after(failures: u32) -> Duration {
    Duration::from_secs(match failures {
        0 => 0,
        1 => 5,
        2 => 20,
        3 => 60,
        _ => 300,
    })
}

/// A stateless call that stopped at an address the person has to open: the same call sent again
/// goes on from there (`inputResponses`, `requestState`).
struct UrlWait {
    arguments: Value,
    key: String,
    state: Option<Value>,
}

struct Server {
    name: String,
    record: Mutex<Record>,
    /// One try to connect at a time.
    gate: tokio::sync::Mutex<()>,
    live: Mutex<Option<Arc<Live>>>,
    health: Mutex<Health>,
    /// The tools last listed, kept for Settings while the server is not running.
    known: Mutex<Arc<Vec<Tool>>>,
    /// The server answered `initialize` before: `server/discover` is not asked again.
    handshake_only: Mutex<bool>,
    /// Per session and tool: a call waiting for the person to open an address.
    url_waits: Mutex<HashMap<(String, String), UrlWait>>,
}

impl Server {
    fn new(record: Record) -> Arc<Server> {
        Arc::new(Server {
            name: record.name.clone(),
            record: Mutex::new(record),
            gate: tokio::sync::Mutex::new(()),
            live: Mutex::new(None),
            health: Mutex::new(Health::default()),
            known: Mutex::new(Arc::new(Vec::new())),
            handshake_only: Mutex::new(false),
            url_waits: Mutex::new(HashMap::new()),
        })
    }

    fn record(&self) -> Record {
        locked(&self.record).clone()
    }

    /// The connection, when it stands.
    fn current(&self) -> Option<Arc<Live>> {
        locked(&self.live).clone().filter(|live| live.wire.closed().is_none())
    }
}

/// What a tool call waiting for its server may hear.
enum Event {
    /// The server asks the person; the reply goes back through the sender.
    Ask(Ask, oneshot::Sender<Reply>),
    /// A stateless call stopped at an address to open; it goes on when it is sent again.
    Url { ask: Ask, key: String, state: Option<Value> },
    Done(Result<Value, WireError>),
}

/// A question of a server's (`elicitation/create`).
#[derive(Debug, Clone)]
struct Ask {
    message: String,
    /// Form mode: the flat schema of what is asked.
    schema: Value,
    /// URL mode: the address the person is to open.
    url: Option<String>,
}

impl Ask {
    fn read(params: &Value) -> Ask {
        let url_mode = params.get("mode").and_then(Value::as_str) == Some("url");
        Ask {
            message: params.get("message").and_then(Value::as_str).unwrap_or("").trim().to_owned(),
            schema: params.get("requestedSchema").cloned().unwrap_or(Value::Null),
            url: url_mode.then(|| params.get("url").and_then(Value::as_str).unwrap_or("").trim().to_owned()),
        }
    }
}

/// The answer to a question: `accept` with what was filled in, `decline` (the person said no) or
/// `cancel` (nobody answered).
struct Reply {
    action: &'static str,
    content: Option<Value>,
}

impl Reply {
    fn accept(content: Option<Value>) -> Reply {
        Reply { action: "accept", content }
    }

    fn decline() -> Reply {
        Reply { action: "decline", content: None }
    }

    fn cancel() -> Reply {
        Reply { action: "cancel", content: None }
    }

    fn value(&self) -> Value {
        match &self.content {
            Some(content) => json!({"action": self.action, "content": content}),
            None => json!({"action": self.action}),
        }
    }
}

/// A tool call under way: what is needed to wait for it and to read its result.
struct Run {
    events: mpsc::UnboundedReceiver<Event>,
    /// Stops the call (it tells the server). The executing request's own token is not used for
    /// that: it is cancelled when that request returns, and a call waiting for the person's
    /// answer outlives it.
    stop: CancellationToken,
    live: Arc<Live>,
    server: Arc<Server>,
    tool: Tool,
    /// The arguments as the server got them.
    arguments: Value,
    /// The arguments as journaled (with `intent`).
    shown: Value,
    intent: String,
    session_id: String,
    /// An interface asked for the call: its result goes back to the page, and shows no page.
    from_page: bool,
    started: Instant,
}

/// A call waiting for the person to answer a form.
struct Parked {
    run: Run,
    reply: oneshot::Sender<Reply>,
    ask: Ask,
}

/// The outside MCP servers of this computer.
pub struct McpServers {
    graph: Arc<graph::Graph>,
    servers: Mutex<BTreeMap<String, Arc<Server>>>,
    /// The records were read from the graph.
    loaded: tokio::sync::Mutex<bool>,
    parked: Mutex<HashMap<String, Parked>>,
    host: OnceLock<Arc<dyn Host>>,
    /// How long a tool call may wait for its server (the plugin's `default_timeout_ms`).
    call_limit: Duration,
}

impl McpServers {
    pub fn new(graph: Arc<graph::Graph>, call_limit: Duration) -> Arc<McpServers> {
        Arc::new(McpServers { graph, servers: Mutex::new(BTreeMap::new()), loaded: tokio::sync::Mutex::new(false), parked: Mutex::new(HashMap::new()), host: OnceLock::new(), call_limit })
    }

    /// The frame connection, for the `tools.mcp.changed` event.
    pub fn attach(&self, host: Arc<dyn Host>) {
        let _ = self.host.set(host);
    }

    fn changed(&self, name: &str) {
        if let Some(host) = self.host.get() {
            host.publish(topics::MCP_CHANGED, json!({"name": name}));
        }
    }

    fn server(&self, name: &str) -> Option<Arc<Server>> {
        locked(&self.servers).get(name).cloned()
    }

    fn all(&self) -> Vec<Arc<Server>> {
        locked(&self.servers).values().cloned().collect()
    }

    /// Read the records from the graph, once it answers. A stdio server a predecessor of this
    /// plugin left running (its `pid` still runs the recorded program) is stopped.
    pub async fn load(&self) {
        let mut loaded = self.loaded.lock().await;
        if *loaded {
            return;
        }
        let rows = self
            .graph
            .query_all("MATCH (s:McpServer) WHERE s.ended_ms IS NULL AND s.key > $after RETURN s, s.key AS k ORDER BY k LIMIT 5000", json!({}), 10)
            .await;
        let rows = match rows {
            Ok(rows) => rows,
            Err(error) => {
                tracing::warn!(error = %error.message, "the MCP servers could not be read from the graph yet");
                return;
            }
        };
        for (record, pid) in rows.iter().filter_map(|row| row.first().and_then(graph::properties)).filter_map(Record::from_node) {
            if pid > 1 && record.stdio() && leftover(pid, &record.command) {
                tracing::warn!(server = %record.name, pid, "stopping an MCP server an earlier instance left running");
                tokio::spawn(crate::shell::kill_group(pid));
                self.graph.put(record.batch(0));
            }
            locked(&self.servers).entry(record.name.clone()).or_insert_with(|| Server::new(record));
        }
        *loaded = true;
    }

    /// Start the servers that are switched on, in the background (the app started, or this plugin
    /// took over): the model's tool list then does not wait for them.
    pub fn warm(self: &Arc<Self>) {
        let registry = self.clone();
        tokio::spawn(async move {
            registry.load().await;
            for server in registry.all() {
                if server.record().enabled {
                    let registry = registry.clone();
                    tokio::spawn(async move {
                        let _ = registry.ensure(&server).await;
                    });
                }
            }
        });
    }

    // ---- connecting ---------------------------------------------------------------------------

    /// The server's connection, opened when there is none. The try runs in a task of its own, so
    /// a caller that stops waiting does not break it off halfway.
    async fn ensure(self: &Arc<Self>, server: &Arc<Server>) -> Result<Arc<Live>, String> {
        if let Some(live) = server.current() {
            let idle = locked(&live.used).elapsed();
            if live.stateless() || idle < IDLE_CHECK {
                return Ok(live);
            }
            // Quiet for a while: does it still answer? A server that refuses `ping` is there too.
            match live.request("ping", Value::Null, Some(PING_LIMIT), None).await {
                Ok(_) => return Ok(live),
                Err(error) if error.trouble == Trouble::Refused => return Ok(live),
                Err(_) => {
                    live.wire.shutdown().await;
                    self.lost(server, &live, "it stopped answering");
                }
            }
        }
        let (registry, target) = (self.clone(), server.clone());
        tokio::spawn(async move { registry.connect(&target).await }).await.unwrap_or_else(|error| Err(format!("connecting failed: {error}")))
    }

    async fn connect(self: &Arc<Self>, server: &Arc<Server>) -> Result<Arc<Live>, String> {
        let _gate = server.gate.lock().await;
        if let Some(live) = server.current() {
            return Ok(live);
        }
        let record = server.record();
        if !record.enabled {
            return Err("it is switched off in Settings".to_owned());
        }
        {
            // Not in a tight loop: after a failure the server is left alone for a while.
            let health = locked(&server.health);
            if let Some(at) = health.last_failure
                && at.elapsed() < pause_after(health.failures)
            {
                return Err(health.reason.clone().unwrap_or_else(|| "it failed a moment ago".to_owned()));
            }
        }
        match self.open(server, &record).await {
            Ok(live) => {
                *locked(&server.live) = Some(live.clone());
                locked(&server.health).reason = None;
                *locked(&server.known) = live.tools();
                self.graph.put(record.batch(live.wire.pid().unwrap_or(0)));
                self.changed(&server.name);
                Ok(live)
            }
            Err(reason) => {
                {
                    let mut health = locked(&server.health);
                    health.failures = health.failures.saturating_add(1);
                    health.last_failure = Some(Instant::now());
                    health.reason = Some(reason.clone());
                }
                tracing::warn!(server = %server.name, %reason, "an MCP server did not connect");
                self.changed(&server.name);
                Err(reason)
            }
        }
    }

    /// A connection ended (the program exited, the session expired): the server is `failed` with
    /// the reason until it is used again.
    fn lost(&self, server: &Arc<Server>, live: &Arc<Live>, reason: &str) {
        {
            let mut current = locked(&server.live);
            if !current.as_ref().is_some_and(|current| Arc::ptr_eq(current, live)) {
                return;
            }
            *current = None;
        }
        {
            let mut health = locked(&server.health);
            health.failures = health.failures.saturating_add(1);
            health.last_failure = Some(Instant::now());
            health.reason = Some(reason.to_owned());
        }
        locked(&server.url_waits).clear();
        let record = server.record();
        if record.stdio() {
            self.graph.put(record.batch(0));
        }
        self.changed(&server.name);
    }

    /// Open the wire, agree on a revision and read the tools.
    async fn open(self: &Arc<Self>, server: &Arc<Server>, record: &Record) -> Result<Arc<Live>, String> {
        let (incoming, received) = mpsc::unbounded_channel();
        let wire = if record.stdio() {
            let (name, names) = (record.name.clone(), record.env.clone());
            let env = tokio::task::spawn_blocking(move || kept(&name, secrets::ENV, &names)).await.map_err(|error| format!("reading {} failed: {error}", secrets::store_name()))??;
            let cwd = if record.cwd.is_empty() { std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/")) } else { util::expand_home(&record.cwd) };
            if !cwd.is_dir() {
                return Err(format!("its folder {} does not exist; change it in Settings", cwd.display()));
            }
            let launch = Launch { command: record.command.clone(), args: record.args.clone(), env, cwd };
            // The first start asks the login shell for its PATH, which blocks for a moment.
            tokio::task::spawn_blocking(move || Wire::spawn(&launch, incoming)).await.map_err(|error| format!("starting it failed: {error}"))??
        } else {
            let (name, names) = (record.name.clone(), record.headers.clone());
            let headers = tokio::task::spawn_blocking(move || kept(&name, secrets::HEADER, &names)).await.map_err(|error| format!("reading {} failed: {error}", secrets::store_name()))??;
            Wire::http(&record.url, headers, incoming)?
        };
        let live = Live::new(wire.clone());
        tokio::spawn(serve(Arc::downgrade(self), Arc::downgrade(server), live.clone(), received));
        match self.handshake(server, &live).await {
            Ok(()) => Ok(live),
            Err(error) => {
                // Why the program ended says more than the request that got no answer.
                let reason = match wire.closed() {
                    Some(closed) => closed,
                    None => error.message,
                };
                wire.shutdown().await;
                Err(reason)
            }
        }
    }

    async fn handshake(&self, server: &Arc<Server>, live: &Arc<Live>) -> Result<(), WireError> {
        let wire = &live.wire;
        let mut era: Option<Era> = None;
        if !*locked(&server.handshake_only) {
            // 2026-07-28: the server says what it speaks, with no handshake. A server of an
            // earlier revision does not know the method and answers an error.
            let mut meta = Map::new();
            meta.insert(META_VERSION.to_owned(), json!(STATELESS_VERSION));
            meta.insert(META_CLIENT_CAPABILITIES.to_owned(), client_capabilities());
            meta.insert(META_CLIENT_INFO.to_owned(), client_info());
            wire.agreed(Some(STATELESS_VERSION), true);
            match wire.probe("server/discover", json!({"_meta": meta}), DISCOVER_LIMIT).await {
                Ok(found) if found.get("supportedVersions").and_then(Value::as_array).is_some_and(|versions| versions.iter().any(|version| version.as_str() == Some(STATELESS_VERSION))) => {
                    let title = found
                        .pointer("/serverInfo/title")
                        .or_else(|| found.pointer("/serverInfo/name"))
                        .or_else(|| found.get("_meta").and_then(|meta| meta.get(META_SERVER_INFO)).and_then(|info| info.get("title").or_else(|| info.get("name"))))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    *locked(&live.title) = title;
                    era = Some(Era { stateless: true, version: STATELESS_VERSION.to_owned() });
                }
                Err(error) if error.trouble == Trouble::Closed => return Err(error),
                _ => wire.agreed(None, false),
            }
        }
        let era = match era {
            Some(era) => era,
            None => {
                let asked = json!({"protocolVersion": HANDSHAKE_VERSION, "capabilities": client_capabilities(), "clientInfo": client_info()});
                let answer = wire.request("initialize", asked, Some(HANDSHAKE_LIMIT), None).await?;
                let version = answer.get("protocolVersion").and_then(Value::as_str).unwrap_or(HANDSHAKE_VERSION).to_owned();
                if !HANDSHAKE_VERSIONS.contains(&version.as_str()) {
                    return Err(WireError::closed(&format!("it speaks MCP {version}, which this app does not; update the server or the app")));
                }
                let title = answer.pointer("/serverInfo/title").or_else(|| answer.pointer("/serverInfo/name")).and_then(Value::as_str).unwrap_or("").to_owned();
                *locked(&live.title) = title;
                wire.agreed(Some(&version), false);
                wire.notify("notifications/initialized", Value::Null);
                *locked(&server.handshake_only) = true;
                // What the server sends between requests (a changed tool list) over HTTP.
                wire.listen();
                Era { stateless: false, version }
            }
        };
        let _ = live.era.set(era);
        live.list(&server.name).await?;
        Ok(())
    }

    /// Stop a server's connection and what waits on it.
    async fn stop(&self, server: &Arc<Server>) {
        let live = locked(&server.live).take();
        self.drop_parked(|parked| Arc::ptr_eq(&parked.run.server, server));
        locked(&server.url_waits).clear();
        if let Some(live) = live {
            live.wire.shutdown().await;
            let record = server.record();
            if record.stdio() {
                self.graph.put(record.batch(0));
            }
        }
    }

    /// Give up the questions `which` picks: the server is told nobody answered, and the call ends.
    fn drop_parked(&self, which: impl Fn(&Parked) -> bool) {
        let dropped: Vec<Parked> = {
            let mut parked = locked(&self.parked);
            let tokens: Vec<String> = parked.iter().filter(|(_, waiting)| which(waiting)).map(|(token, _)| token.clone()).collect();
            let mut taken = Vec::with_capacity(tokens.len());
            for token in tokens {
                if let Some(waiting) = parked.remove(&token) {
                    taken.push(waiting);
                }
            }
            taken
        };
        for waiting in dropped {
            let _ = waiting.reply.send(Reply::cancel());
            waiting.run.stop.cancel();
        }
    }

    /// A deleted session: what waited for its person is given up.
    pub fn forget_session(&self, session_id: &str) {
        self.drop_parked(|parked| parked.run.session_id == session_id);
        for server in self.all() {
            locked(&server.url_waits).retain(|(session, _), _| session != session_id);
        }
    }

    /// The plugin stops for good, or hands over to a successor: every server ends with it (the
    /// successor starts them again when they are used).
    pub async fn shutdown(self: &Arc<Self>) {
        // All at once: each server gets its moment to end, not one after another.
        let mut stops = Vec::new();
        for server in self.all() {
            let registry = self.clone();
            stops.push(tokio::spawn(async move { registry.stop(&server).await }));
        }
        for stop in stops {
            let _ = stop.await;
        }
    }

    // ---- records (Settings) -------------------------------------------------------------------

    fn info(&self, server: &Arc<Server>) -> McpServerInfo {
        let record = server.record();
        let live = server.current();
        let health = locked(&server.health);
        let (state, reason) = match (&live, record.enabled, &health.reason) {
            (Some(_), _, _) => (mcp_states::RUNNING, None),
            (None, true, Some(reason)) => (mcp_states::FAILED, Some(reason.clone())),
            (None, _, _) => (mcp_states::STOPPED, None),
        };
        let tools = match &live {
            Some(live) => live.tools(),
            None => locked(&server.known).clone(),
        };
        McpServerInfo {
            name: record.name,
            transport: if record.transport == mcp_transports::HTTP { mcp_transports::HTTP } else { mcp_transports::STDIO }.to_owned(),
            command: record.command,
            args: record.args,
            cwd: record.cwd,
            url: record.url,
            env: record.env,
            headers: record.headers,
            enabled: record.enabled,
            state: state.to_owned(),
            reason,
            protocol: live.as_ref().map(|live| live.version()).unwrap_or_default(),
            title: live.as_ref().map(|live| locked(&live.title).clone()).unwrap_or_default(),
            tool_count: tools.len() as u32,
            tools: tools
                .iter()
                .map(|tool| McpServerTool {
                    name: tool.name.clone(),
                    model_name: if tool.for_model { tool.model_name.clone() } else { String::new() },
                    description: tool.short.clone(),
                    for_model: tool.for_model,
                    for_app: tool.for_app,
                    interface: tool.page.is_some(),
                })
                .collect(),
            added_ms: record.added_ms,
        }
    }

    /// `tools.mcp.servers`.
    pub async fn servers(&self) -> Vec<McpServerInfo> {
        self.load().await;
        self.all().iter().map(|server| self.info(server)).collect()
    }

    /// `tools.mcp.connect`: add (or replace) a server and connect to it now.
    pub async fn add(self: &Arc<Self>, params: McpConnectParams) -> Result<McpServerInfo, RpcError> {
        self.load().await;
        if !*self.loaded.lock().await {
            return Err(RpcError::new(codes::UNAVAILABLE, "The app's records are not ready yet. Try again in a moment."));
        }
        let name = clean_name(&params.name);
        if name.is_empty() {
            return Err(RpcError::invalid_params("Give the server a name of letters or digits, like `files`."));
        }
        let http = match params.transport.trim() {
            mcp_transports::HTTP | "streamable-http" | "streamable_http" | "streamableHttp" | "sse" => true,
            mcp_transports::STDIO | "" => params.command.as_deref().is_none_or(|command| command.trim().is_empty()) && params.url.as_deref().is_some_and(|url| !url.trim().is_empty()),
            other => return Err(RpcError::invalid_params(format!("`{other}` is not a way to reach a server. Use stdio (a program) or http (an address)."))),
        };
        let mut record = Record { name: name.clone(), enabled: true, added_ms: util::now_ms(), ..Record::default() };
        let mut values: Vec<(&'static str, String, String)> = Vec::new();
        if http {
            let url = params.url.as_deref().unwrap_or("").trim().to_owned();
            if !url.starts_with("https://") && !local_http(&url) {
                return Err(RpcError::invalid_params("The address must start with https:// (http:// only for a server on this computer). Paste the server's full address."));
            }
            record.transport = mcp_transports::HTTP.to_owned();
            record.url = url;
            for (header, value) in &params.headers {
                let header = header.trim();
                if header.is_empty() || !header.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
                    return Err(RpcError::invalid_params(format!("`{header}` is not a header name. Use a name like Authorization.")));
                }
                record.headers.push(header.to_owned());
                values.push((secrets::HEADER, header.to_owned(), value.trim().to_owned()));
            }
        } else {
            let line = params.command.as_deref().unwrap_or("").trim().to_owned();
            if line.is_empty() {
                return Err(RpcError::invalid_params("Name the program that starts the server, like `npx -y @example/server`."));
            }
            // A whole command line in `command` (no separate arguments) is parted into its words.
            let (command, args) = if params.args.is_empty() && line.contains(char::is_whitespace) && !util::expand_home(&line).exists() {
                let mut words = split_words(&line);
                if words.is_empty() {
                    return Err(RpcError::invalid_params("Name the program that starts the server, like `npx -y @example/server`."));
                }
                let command = words.remove(0);
                (command, words)
            } else {
                (line, params.args.clone())
            };
            record.transport = mcp_transports::STDIO.to_owned();
            record.command = command;
            record.args = args;
            record.cwd = params.cwd.as_deref().unwrap_or("").trim().to_owned();
            for (variable, value) in &params.env {
                let variable = variable.trim();
                let named = variable.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && variable.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                if !named {
                    return Err(RpcError::invalid_params(format!("`{variable}` is not a variable name. Use letters, digits and _, like API_KEY.")));
                }
                record.env.push(variable.to_owned());
                values.push((secrets::ENV, variable.to_owned(), value.clone()));
            }
        }
        if let Some((_, what, _)) = values.iter().find(|(_, _, value)| !secrets::keepable(value)) {
            return Err(RpcError::invalid_params(format!(
                "The value of {what} is empty or has a quote, a backslash or a character outside plain ASCII, which {} does not keep. Put the value in a file the server reads, and name that file here instead.",
                secrets::store_name()
            )));
        }
        // A server of that name is replaced: it stops, and what was kept only for it goes.
        let old = self.server(&name);
        let mut stale: Vec<(&'static str, String)> = Vec::new();
        if let Some(old) = &old {
            self.stop(old).await;
            let before = old.record();
            record.added_ms = before.added_ms.max(1);
            stale.extend(before.env.iter().filter(|known| !record.env.contains(known)).map(|known| (secrets::ENV, known.clone())));
            stale.extend(before.headers.iter().filter(|known| !record.headers.contains(known)).map(|known| (secrets::HEADER, known.clone())));
        }
        let server_name = name.clone();
        tokio::task::spawn_blocking(move || {
            for (kind, what, value) in &values {
                secrets::set(&server_name, kind, what, value)?;
            }
            for (kind, what) in &stale {
                let _ = secrets::delete(&server_name, kind, what);
            }
            Ok::<(), String>(())
        })
        .await
        .map_err(|error| RpcError::internal(error.to_string()))?
        .map_err(|why| RpcError::new(codes::UNAVAILABLE, format!("The server was not added: {why}. Unlock {} and add it again.", secrets::store_name())))?;
        self.graph.put_wait(vec![record.batch(0)]).await.map_err(|error| RpcError::new(codes::UNAVAILABLE, format!("The server was not added: its record could not be written ({}). Try again in a moment.", error.message)))?;
        let server = Server::new(record);
        locked(&self.servers).insert(name.clone(), server.clone());
        // Connecting may fail (a wrong command, a server that is down): the record stays, and the
        // answer says why.
        let _ = self.ensure(&server).await;
        self.changed(&name);
        Ok(self.info(&server))
    }

    /// `tools.mcp.remove`.
    pub async fn remove(&self, name: &str) -> Result<bool, RpcError> {
        self.load().await;
        let name = name.trim();
        let Some(server) = locked(&self.servers).remove(name) else { return Ok(false) };
        self.stop(&server).await;
        let record = server.record();
        let server_name = record.name.clone();
        let _ = tokio::task::spawn_blocking(move || {
            for variable in &record.env {
                let _ = secrets::delete(&server_name, secrets::ENV, variable);
            }
            for header in &record.headers {
                let _ = secrets::delete(&server_name, secrets::HEADER, header);
            }
        })
        .await;
        self.graph.retire(vec![graph::gref("McpServer", name)], "removed");
        self.changed(name);
        Ok(true)
    }

    /// `tools.mcp.enable`.
    pub async fn enable(self: &Arc<Self>, name: &str, on: bool) -> Result<McpServerInfo, RpcError> {
        self.load().await;
        let server = self.server(name.trim()).ok_or_else(|| RpcError::not_found(format!("There is no server named `{}`. Add it first.", name.trim())))?;
        let record = {
            let mut record = locked(&server.record);
            record.enabled = on;
            record.clone()
        };
        if on {
            // The person asks for it now: an earlier failure does not hold the try back.
            *locked(&server.health) = Health::default();
            self.graph.put(record.batch(0));
            let _ = self.ensure(&server).await;
        } else {
            self.stop(&server).await;
            *locked(&server.health) = Health::default();
            self.graph.put(record.batch(0));
        }
        self.changed(&server.name);
        Ok(self.info(&server))
    }

    // ---- the model's tool list ----------------------------------------------------------------

    /// The tools of the servers that are switched on, as model tools. A server still starting is
    /// waited for a while; one that failed brings none.
    pub async fn specs(self: &Arc<Self>) -> Vec<ToolSpec> {
        self.load().await;
        let mut waits = Vec::new();
        for server in self.all().into_iter().filter(|server| server.record().enabled) {
            let registry = self.clone();
            waits.push(tokio::spawn(async move {
                let live = tokio::time::timeout(SPEC_WAIT, registry.ensure(&server)).await.ok()?.ok()?;
                if live.list_is_old() && live.list(&server.name).await.is_ok() {
                    *locked(&server.known) = live.tools();
                    registry.changed(&server.name);
                }
                Some(live.tools())
            }));
        }
        let mut specs = Vec::new();
        for wait in waits {
            let Ok(Some(tools)) = wait.await else { continue };
            specs.extend(tools.iter().filter(|tool| tool.for_model).map(|tool| ToolSpec { name: tool.model_name.clone(), description: tool.short.clone(), parameters: tool.parameters.clone() }));
        }
        specs
    }

    // ---- a call ---------------------------------------------------------------------------------

    /// Run `call` when it names a tool of an outside server; None for any other tool. A call an
    /// interface of an outside server asks for (`from_ui.server`) is always answered here: such a
    /// page gets its own server's tools that are open to interfaces, and nothing else.
    pub async fn execute(
        self: &Arc<Self>,
        core: &Core,
        context: &ExecContext,
        call: &ToolCall,
        from_ui: Option<&UiOrigin>,
        started: Instant,
        cancel: &CancellationToken,
    ) -> Option<ToolOutcome> {
        let asked = call.name.trim();
        let page_server = from_ui.map(|origin| origin.server.trim()).filter(|server| !server.is_empty());
        let (server_name, bare): (String, Option<String>) = match page_server {
            Some(server) => {
                let prefix = format!("{server}__");
                (server.to_owned(), Some(asked.strip_prefix(prefix.as_str()).unwrap_or(asked).to_owned()))
            }
            None => (asked.split_once("__")?.0.to_owned(), None),
        };
        self.load().await;
        let raw_args = Value::String(call.arguments.clone());
        let fail = |kind: &str, output: String| failed(asked, raw_args.clone(), "", started, kind, output);
        let Some(server) = self.server(&server_name) else {
            // No such server: for the model, the name is not one of these tools at all.
            page_server?;
            return Some(fail("not_found", format!("The server {server_name} this interface came from is no longer added here. Add it again in Settings, then use the interface.")));
        };
        if util::canonical_lenient(&util::expand_home(&context.workspace)).join(crate::sandbox::OFFLINE_MARKER).exists() {
            return Some(fail("offline", format!("Not called: this project has no network, and {server_name} is a server outside it. Work with the project's own files and tools.")));
        }
        let live = match self.ensure(&server).await {
            Ok(live) => live,
            Err(reason) => {
                return Some(fail(
                    "unavailable",
                    format!("Not called: the server {server_name} is not running ({}). Go on without it, and tell the person it needs their attention in Settings, under MCP servers.", reason.trim_end_matches('.')),
                ));
            }
        };
        if live.list_is_old() && live.list(&server.name).await.is_ok() {
            *locked(&server.known) = live.tools();
        }
        let tools = live.tools();
        let found = match &bare {
            // A page names a tool as its server does (or as the model would).
            Some(bare) => tools.iter().find(|tool| tool.name == *bare).or_else(|| tools.iter().find(|tool| tool.model_name == asked)),
            None => tools.iter().find(|tool| tool.model_name == asked),
        };
        let Some(tool) = found.cloned() else {
            let open: Vec<&str> = tools.iter().filter(|tool| if bare.is_some() { tool.for_app } else { tool.for_model }).map(|tool| if bare.is_some() { tool.name.as_str() } else { tool.model_name.as_str() }).collect();
            let output = if open.is_empty() {
                format!("`{asked}` is not a tool of {server_name}, which offers none here. Go on without it.")
            } else {
                format!("`{asked}` is not a tool of {server_name}. Its tools: {}. Call one of them.", open.join(", "))
            };
            return Some(fail("unknown_tool", output));
        };
        if bare.is_some() && !tool.for_app {
            return Some(fail("not_for_interfaces", format!("`{}` is not open to interfaces: its server offers it to the model only. Use a tool the server opens to its pages.", tool.name)));
        }
        if bare.is_none() && !tool.for_model {
            return Some(fail("not_for_model", format!("`{asked}` is for the server's own interface, not for you. Use another tool of {server_name}, or go on without it.")));
        }
        let mut arguments = match parse_arguments(&call.arguments) {
            Ok(arguments) => arguments,
            Err(why) => return Some(failed(&tool.model_name, raw_args, "", started, "call_bad_json", format!("Tool call not executed: {why}.\nSend the complete call again."))),
        };
        let shown = Value::Object(arguments.clone());
        let mut intent = String::new();
        if !tool.own_intent {
            intent = arguments.remove("intent").and_then(|value| value.as_str().map(|text| text.trim().to_owned())).unwrap_or_default();
        }
        // Ask mode: what an outside server does is outside this computer's sandbox and step log,
        // so the person allows each of its tools once per session. Auto mode calls it.
        let class = format!("{}{}", approval_classes::MCP_PREFIX, tool.model_name);
        if context.mode == "ask" && !core.approved(&context.session_id).contains(&class) {
            let line = format!("{server_name}: {} {}", tool.name, Value::Object(arguments.clone()));
            let mut outcome = failed(
                &tool.model_name,
                shown,
                &intent,
                started,
                "needs_approval",
                format!("Not run: `{}` is a tool of the outside server {server_name}, and the person allows each such tool before it is first used. The user has been asked; continue with other work or wait for their answer.\n", tool.model_name),
            );
            outcome.needs_approval = true;
            outcome.display = json!({"approval": {"classes": [class], "concerns": [], "command": line, "always": false, "reason": format!("calls {} on the outside server {server_name}", tool.name)}});
            return Some(outcome);
        }
        // A question of this session's that nobody answered is over: the new call takes its place.
        self.drop_parked(|parked| parked.run.session_id == context.session_id && Arc::ptr_eq(&parked.run.server, &server));
        let arguments = Value::Object(arguments);
        let wait_key = (context.session_id.clone(), tool.name.clone());
        let resumed = locked(&server.url_waits).remove(&wait_key).filter(|wait| wait.arguments == arguments);
        let mut params = json!({"name": tool.name, "arguments": arguments});
        if let Some(wait) = resumed {
            // The same call again after an address was shown: the person was asked to open it.
            let mut responses = Map::new();
            responses.insert(wait.key, Reply::accept(None).value());
            params["inputResponses"] = Value::Object(responses);
            if let Some(state) = wait.state {
                params["requestState"] = state;
            }
        }
        let (events, heard) = mpsc::unbounded_channel();
        let stop = CancellationToken::new();
        tokio::spawn(drive(live.clone(), params, events, self.call_limit, stop.clone()));
        let run = Run { events: heard, stop, live, server, tool, arguments, shown, intent, session_id: context.session_id.clone(), from_page: bare.is_some(), started };
        Some(self.settle(core, run, cancel).await)
    }

    /// Wait for the call's next word: its result, or a question for the person.
    async fn settle(&self, core: &Core, mut run: Run, cancel: &CancellationToken) -> ToolOutcome {
        let event = tokio::select! {
            event = run.events.recv() => event,
            _ = cancel.cancelled() => {
                run.stop.cancel();
                return failed(&run.tool.model_name, run.shown, &run.intent, run.started, "cancelled", "The call was stopped before the server answered. Call it again when the work goes on.".to_owned());
            }
        };
        let server = run.server.name.clone();
        match event {
            Some(Event::Done(Ok(result))) => {
                locked(&run.server.health).failures = 0;
                render(core, run, result).await
            }
            Some(Event::Done(Err(error))) => {
                if let Some(address) = url_demand(&error) {
                    return address_outcome(&run, &address.0, &address.1);
                }
                let (kind, output) = match error.trouble {
                    Trouble::TimedOut => ("timeout", format!("{server} did not answer in time ({}). Call it again once; if it fails the same way, go on without this tool.", error.message)),
                    Trouble::Closed => ("server_lost", format!("{server} stopped while it worked on the call ({}). Call it again once: the server is started anew; if it fails again, go on without it.", error.message.trim_end_matches('.'))),
                    Trouble::Transport => ("server_error", format!("{server} could not be reached: {}. Call it again once; if it fails the same way, go on without this tool.", error.message.trim_end_matches('.'))),
                    Trouble::Refused => ("server_refused", format!("{server} refused the call: {}. Change the arguments it names and call again.", error.message.trim_end_matches('.'))),
                };
                failed(&run.tool.model_name, run.shown, &run.intent, run.started, kind, output)
            }
            Some(Event::Ask(ask, reply)) => match &ask.url {
                Some(address) => {
                    // The person is shown the address; the server keeps the way open meanwhile.
                    let _ = reply.send(Reply::accept(None));
                    address_outcome(&run, address, &ask.message)
                }
                None => self.park(run, ask, reply),
            },
            Some(Event::Url { ask, key, state }) => {
                let address = ask.url.clone().unwrap_or_default();
                locked(&run.server.url_waits).insert((run.session_id.clone(), run.tool.name.clone()), UrlWait { arguments: run.arguments.clone(), key, state });
                address_outcome(&run, &address, &ask.message)
            }
            None => failed(&run.tool.model_name, run.shown, &run.intent, run.started, "server_lost", format!("{server} stopped while it worked on the call. Call it again once; if it fails again, go on without it.")),
        }
    }

    /// The server asks the person with a form: the call waits here, and the outcome carries the
    /// form for the conversation with the `resume` that brings the answer back.
    fn park(&self, run: Run, ask: Ask, reply: oneshot::Sender<Reply>) -> ToolOutcome {
        let token = format!("mcp-{}", uuid::Uuid::new_v4().simple());
        let fields = form_fields_of(&ask.schema);
        let submit = if fields.is_empty() { "Accept" } else { "Send" };
        let title = format!("{} asks", run.server.name);
        let mut display = json!({"mcp": {"server": run.server.name, "tool": run.tool.name}});
        display[display_keys::UI] = json!({
            "format": ui_formats::FORM,
            "title": title,
            "from": run.server.name,
            "resume": token,
            "payload": {"fields": fields, "submit": submit, "message": ask.message},
        });
        let outcome = ToolOutcome {
            ok: true,
            // Read only where no conversation shows the form (the chat flow puts the call's real
            // result in its place once the person answered).
            output: format!("{} asked the person a question with a form, and nobody is there to fill it in here. Go on without this tool.", run.server.name),
            display,
            tool: run.tool.model_name.clone(),
            args: run.shown.clone(),
            intent: run.intent.clone(),
            changed_files: Vec::new(),
            artifact: None,
            needs_approval: false,
            duration_ms: run.started.elapsed().as_millis() as u64,
            error_kind: None,
            attachments: Vec::new(),
        };
        locked(&self.parked).insert(token, Parked { run, reply, ask });
        outcome
    }

    /// `tools.mcp.answer`: the person answered (or closed) the form of a waiting call. The answer
    /// is read from the conversation's own entry, goes to the server, and the call goes on.
    pub async fn answer(&self, core: &Core, host: &dyn Host, params: McpAnswerParams, cancel: &CancellationToken) -> Result<ToolOutcome, RpcError> {
        let Some(parked) = locked(&self.parked).remove(&params.resume) else {
            return Err(RpcError::not_found("That question is no longer open: its call ended. Call the tool again."));
        };
        if parked.run.session_id != params.session_id {
            let token = params.resume.clone();
            locked(&self.parked).insert(token, parked);
            return Err(RpcError::new(codes::CONTRACT_VIOLATION, "that question belongs to another conversation"));
        }
        let reply = if !params.shown {
            Reply::cancel()
        } else {
            let read = host.call(frame_methods::JOURNAL_READ, json!({"session_id": params.session_id})).await;
            let entries = read.ok().and_then(|value| serde_json::from_value::<JournalReadResult>(value).ok()).map(|read| read.entries).unwrap_or_default();
            let entry = entries.iter().rev().find(|entry| entry.kind == chat_kinds::UI && entry.data.get("call_id").and_then(Value::as_str) == Some(params.call_id.as_str()));
            match entry {
                Some(entry) if entry.data.get("state").and_then(Value::as_str) == Some(ui_states::ANSWERED) => Reply::accept(Some(content_of(&parked.ask.schema, entry.data.get("answer").unwrap_or(&Value::Null)))),
                // Closed by the person: they said no.
                Some(_) => Reply::decline(),
                None => Reply::cancel(),
            }
        };
        let Parked { run, reply: answer_to, .. } = parked;
        if answer_to.send(reply).is_err() {
            return Ok(failed(&run.tool.model_name, run.shown, &run.intent, run.started, "server_lost", format!("{} stopped before the answer reached it. Call the tool again.", run.server.name)));
        }
        Ok(self.settle(core, run, cancel).await)
    }
}

/// Whether process group `pid` still runs `command` (a server a predecessor left behind): a pid
/// the system gave to something else is left alone.
fn leftover(pid: i32, command: &str) -> bool {
    // SAFETY: signal 0 only checks whether the group has a member we may signal.
    if unsafe { libc::killpg(pid, 0) } != 0 {
        return false;
    }
    let program = std::path::Path::new(command).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    !program.is_empty() && crate::guard::command_line(pid).contains(&program)
}

/// The values kept for `names` (environment variables or headers) of a server. Blocking.
fn kept(server: &str, kind: &str, names: &[String]) -> Result<Vec<(String, String)>, String> {
    let mut values = Vec::with_capacity(names.len());
    for name in names {
        match secrets::get(server, kind, name) {
            Ok(Some(value)) => values.push((name.clone(), value)),
            Ok(None) => return Err(format!("the value of {name} is missing from {}; add the server again in Settings", secrets::store_name())),
            Err(why) => return Err(format!("{why}; unlock {} and try again", secrets::store_name())),
        }
    }
    Ok(values)
}

/// Whether `url` is plain http to this computer (a server under development).
fn local_http(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else { return false };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return false;
    }
    let host = match authority.strip_prefix('[') {
        Some(bracketed) => bracketed.split(']').next().unwrap_or(""),
        None => authority.rsplit_once(':').map_or(authority, |(host, port)| if port.chars().all(|c| c.is_ascii_digit()) { host } else { authority }),
    };
    let host = host.to_ascii_lowercase();
    host == "localhost" || host.ends_with(".localhost") || host == "::1" || (host.starts_with("127.") && host.split('.').count() == 4 && host.split('.').all(|part| part.parse::<u8>().is_ok()))
}

/// A command line as its words: spaces part them, single and double quotes keep them together,
/// a backslash takes the next character as it is.
pub fn split_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut started = false;
    let mut quote: Option<char> = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(open), c) if c == open => quote = None,
            (Some('"'), '\\') => {
                if let Some(next) = chars.next() {
                    word.push(next);
                }
            }
            (Some(_), c) => word.push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                started = true;
            }
            (None, '\\') => {
                if let Some(next) = chars.next() {
                    word.push(next);
                    started = true;
                }
            }
            (None, c) if c.is_whitespace() => {
                if started || !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            (None, c) => word.push(c),
        }
    }
    if started || !word.is_empty() {
        words.push(word);
    }
    words
}

/// What a server sends on its own, for as long as its connection stands.
async fn serve(registry: Weak<McpServers>, server: Weak<Server>, live: Arc<Live>, mut received: mpsc::UnboundedReceiver<Incoming>) {
    while let Some(incoming) = received.recv().await {
        match incoming {
            Incoming::Request { id, method, params } => match method.as_str() {
                "ping" => live.wire.respond(id, Ok(json!({}))),
                "elicitation/create" => {
                    // To the newest waiting call; with none, nobody is there to ask.
                    let waiting = locked(&live.calls).last().map(|(_, asks)| asks.clone());
                    match waiting {
                        Some(asks) => {
                            if let Err(unsent) = asks.send((id, params)) {
                                live.wire.respond(unsent.0.0, Ok(Reply::cancel().value()));
                            }
                        }
                        None => live.wire.respond(id, Ok(Reply::cancel().value())),
                    }
                }
                // Not offered: this client declared neither roots nor sampling.
                other => live.wire.respond(id, Err((-32601, format!("method not found: {other}")))),
            },
            Incoming::Notification { method, .. } => match method.as_str() {
                "notifications/tools/list_changed" => {
                    locked(&live.listing).stale = true;
                    if let (Some(registry), Some(server)) = (registry.upgrade(), server.upgrade()) {
                        registry.changed(&server.name);
                    }
                }
                // A page may have changed: it is read again when next shown.
                "notifications/resources/list_changed" | "notifications/resources/updated" => locked(&live.pages).clear(),
                _ => {}
            },
            Incoming::Closed(reason) => {
                if let (Some(registry), Some(server)) = (registry.upgrade(), server.upgrade()) {
                    registry.lost(&server, &live, &reason);
                }
                return;
            }
        }
    }
}

/// One `tools/call` from its first request to its result, with the questions between. Ends when
/// the server answered, when `stop` is cancelled, or when nobody listens for a question any more.
async fn drive(live: Arc<Live>, mut params: Value, events: mpsc::UnboundedSender<Event>, limit: Duration, stop: CancellationToken) {
    let (asks, mut asked) = mpsc::unbounded_channel::<ServerAsk>();
    let seq = live.enter(asks);
    let name = params.get("name").and_then(Value::as_str).unwrap_or("").to_owned();
    let result = 'call: loop {
        let request = live.request("tools/call", params.clone(), None, Some(&name));
        tokio::pin!(request);
        // The server's time, not the person's: the clock starts again after each answer of theirs.
        let clock = tokio::time::sleep(limit);
        tokio::pin!(clock);
        let answer = loop {
            tokio::select! {
                answer = &mut request => break answer,
                _ = &mut clock => break 'call Err(WireError { trouble: Trouble::TimedOut, code: 0, message: format!("no answer within {} s", limit.as_secs()), data: None }),
                _ = stop.cancelled() => {
                    live.leave(seq);
                    return;
                }
                Some((id, ask)) = asked.recv() => {
                    // The handshake era: the server asks with a request of its own.
                    let (reply, replied) = oneshot::channel();
                    if events.send(Event::Ask(Ask::read(&ask), reply)).is_err() {
                        live.wire.respond(id, Ok(Reply::cancel().value()));
                        continue;
                    }
                    let reply = tokio::select! {
                        reply = replied => reply.unwrap_or_else(|_| Reply::cancel()),
                        _ = stop.cancelled() => Reply::cancel(),
                    };
                    live.wire.respond(id, Ok(reply.value()));
                    clock.as_mut().reset(tokio::time::Instant::now() + limit);
                }
            }
        };
        let result = match answer {
            Ok(result) => result,
            Err(error) => break 'call Err(error),
        };
        if result.get("resultType").and_then(Value::as_str) != Some("input_required") {
            break 'call Ok(result);
        }
        // 2026-07-28: the result asks; the same call goes again with the answers.
        let requests = result.get("inputRequests").and_then(Value::as_object).cloned().unwrap_or_default();
        if requests.is_empty() {
            break 'call Err(WireError { trouble: Trouble::Refused, code: 0, message: "it asked for input without saying what".to_owned(), data: None });
        }
        let state = result.get("requestState").cloned().filter(|state| !state.is_null());
        let mut responses = Map::new();
        for (key, request) in requests {
            let method = request.get("method").and_then(Value::as_str).unwrap_or("");
            if method != "elicitation/create" {
                break 'call Err(WireError { trouble: Trouble::Refused, code: 0, message: format!("it asked for `{method}`, which this app does not do"), data: None });
            }
            let ask = Ask::read(request.get("params").unwrap_or(&Value::Null));
            if ask.url.is_some() {
                // An address to open: the call stops here and goes on when it is sent again.
                let _ = events.send(Event::Url { ask, key, state });
                live.leave(seq);
                return;
            }
            let (reply, replied) = oneshot::channel();
            if events.send(Event::Ask(ask, reply)).is_err() {
                live.leave(seq);
                return;
            }
            let reply = tokio::select! {
                reply = replied => reply.ok(),
                _ = stop.cancelled() => None,
            };
            // Nobody answers any more: a stateless server holds nothing to give back.
            let Some(reply) = reply else {
                live.leave(seq);
                return;
            };
            responses.insert(key, reply.value());
        }
        params["inputResponses"] = Value::Object(responses);
        match state {
            Some(state) => params["requestState"] = state,
            None => {
                if let Some(map) = params.as_object_mut() {
                    map.remove("requestState");
                }
            }
        }
    };
    live.leave(seq);
    let _ = events.send(Event::Done(result));
}

/// The call's arguments as an object, read tolerantly (the slips a model makes in JSON).
fn parse_arguments(raw: &str) -> Result<Map<String, Value>, String> {
    if raw.trim().is_empty() {
        return Ok(Map::new());
    }
    match parse_lenient(raw) {
        Ok((Value::Object(map), _)) => Ok(map),
        Ok((Value::Null, _)) => Ok(Map::new()),
        Ok(_) => Err("the arguments must be one object".to_owned()),
        Err(_) => Err("the arguments are not readable JSON".to_owned()),
    }
}

/// An outcome that is no result: `output` says what happened and ends with the next step.
fn failed(tool: &str, args: Value, intent: &str, started: Instant, kind: &str, output: String) -> ToolOutcome {
    ToolOutcome {
        ok: false,
        output,
        display: Value::Null,
        tool: tool.to_owned(),
        args,
        intent: intent.to_owned(),
        changed_files: Vec::new(),
        artifact: None,
        needs_approval: false,
        duration_ms: started.elapsed().as_millis() as u64,
        error_kind: Some(kind.to_owned()),
        attachments: Vec::new(),
    }
}

/// A call refused because the person has to open an address first (`URLElicitationRequiredError`,
/// -32042, of 2025-11-25): the first address and what the server says about it.
fn url_demand(error: &WireError) -> Option<(String, String)> {
    if error.trouble != Trouble::Refused || error.code != -32042 {
        return None;
    }
    let asked = error.data.as_ref()?.get("elicitations")?.as_array()?.iter().find(|asked| asked.get("url").and_then(Value::as_str).is_some())?;
    let message = asked.get("message").and_then(Value::as_str).unwrap_or(&error.message).trim().to_owned();
    Some((asked.get("url")?.as_str()?.trim().to_owned(), message))
}

/// The server wants the person to open an address. It is shown whole, and nothing opens it.
fn address_outcome(run: &Run, address: &str, message: &str) -> ToolOutcome {
    let server = &run.server.name;
    let web = (address.starts_with("https://") || address.starts_with("http://")) && !address.chars().any(|c| c.is_whitespace() || c.is_control());
    let output = if web {
        let said = if message.is_empty() { String::new() } else { format!("{server} says: {message}\n") };
        format!(
            "{server} needs the person to open this address before `{}` can go on:\n{address}\n{said}Nothing was opened. Show the person the whole address in your reply and ask them to open it; when they say it is done, call `{}` again with the same arguments.",
            run.tool.model_name, run.tool.model_name
        )
    } else {
        format!("{server} asked the person to open something that is not a web address, so it is not shown. Go on without `{}`, and tell the person the server asked for a sign-in this app cannot show.", run.tool.model_name)
    };
    let mut outcome = failed(&run.tool.model_name, run.shown.clone(), &run.intent, run.started, "address_to_open", output);
    let open = if web { json!(address) } else { Value::Null };
    outcome.display = json!({"mcp": {"server": server, "tool": run.tool.name, "open": open}});
    outcome
}

/// A scalar as one piece of a line.
fn scalar_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "none".to_owned(),
        other => other.to_string(),
    }
}

/// Structured content as compact lines: `path: value`, a list of plain values on one line.
fn compact_lines(value: &Value, path: &str, out: &mut Vec<String>) {
    match value {
        Value::Object(map) if map.is_empty() => {
            if !path.is_empty() {
                out.push(format!("{path}: (empty)"));
            }
        }
        Value::Object(map) => {
            for (key, inner) in map {
                let deeper = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
                compact_lines(inner, &deeper, out);
            }
        }
        Value::Array(items) if items.iter().all(|item| !item.is_object() && !item.is_array()) => {
            let joined = if items.is_empty() { "(none)".to_owned() } else { items.iter().map(scalar_text).collect::<Vec<_>>().join(", ") };
            out.push(if path.is_empty() { joined } else { format!("{path}: {joined}") });
        }
        Value::Array(items) => {
            for (index, inner) in items.iter().enumerate() {
                compact_lines(inner, &format!("{path}[{index}]"), out);
            }
        }
        scalar => out.push(if path.is_empty() { scalar_text(scalar) } else { format!("{path}: {}", scalar_text(scalar)) }),
    }
}

/// A file name's ending for a MIME type.
fn extension(mime: &str) -> &'static str {
    match mime_key(mime).as_str() {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/mpeg" => "mp3",
        "application/pdf" => "pdf",
        _ => "bin",
    }
}

/// A tool result for a page: the same result without the bytes of large pictures and files (the
/// conversation's entry keeps the page's data, not its attachments).
fn slim(result: &Value) -> Value {
    let mut copy = result.clone();
    if let Some(blocks) = copy.get_mut("content").and_then(Value::as_array_mut) {
        for block in blocks {
            if block.get("data").and_then(Value::as_str).is_some_and(|data| data.len() > PAGE_BLOB_BYTES) {
                block["data"] = json!("");
            }
            if block.pointer("/resource/blob").and_then(Value::as_str).is_some_and(|blob| blob.len() > PAGE_BLOB_BYTES) {
                block["resource"]["blob"] = json!("");
            }
        }
    }
    copy
}

/// A server's `CallToolResult` as the tool outcome: its text for the model, its pictures as
/// attachments, and its page (when the tool or the result names one) for the conversation.
async fn render(core: &Core, run: Run, result: Value) -> ToolOutcome {
    let server = run.server.name.clone();
    let is_error = result.get("isError").and_then(Value::as_bool).unwrap_or(false);
    let structured = result.get("structuredContent").filter(|value| !value.is_null());
    let mut lines: Vec<String> = Vec::new();
    let mut attachments: Vec<Value> = Vec::new();
    let mut pictures = 0usize;
    let keep = |bytes: &[u8]| core.artifacts.store(bytes, Some(&run.session_id)).ok();
    for block in result.get("content").and_then(Value::as_array).into_iter().flatten() {
        let mime = block.get("mimeType").and_then(Value::as_str).unwrap_or("");
        match block.get("type").and_then(Value::as_str).unwrap_or("") {
            "text" => {
                let text = block.get("text").and_then(Value::as_str).unwrap_or("");
                // A server repeats its structured content as JSON text for clients that read only
                // text: shown once, as lines.
                if structured.is_some_and(|structured| serde_json::from_str::<Value>(text.trim()).ok().as_ref() == Some(structured)) {
                    continue;
                }
                if !text.trim().is_empty() {
                    lines.push(text.trim_end().to_owned());
                }
            }
            "image" => {
                let stored = block.get("data").and_then(Value::as_str).and_then(decode_base64).filter(|bytes| !bytes.is_empty()).and_then(|bytes| {
                    let id = keep(&bytes)?;
                    let path = core.artifacts.path(&id)?;
                    Some((bytes, path))
                });
                match stored {
                    Some((bytes, path)) => {
                        pictures += 1;
                        let mime = if mime.starts_with("image/") { mime } else { "image/png" };
                        let attachment = Attachment {
                            kind: attachment_kinds::IMAGE.to_owned(),
                            path: path.to_string_lossy().into_owned(),
                            name: format!("{server}-{}-{pictures}.{}", clean_tool(&run.tool.name), extension(mime)),
                            mime: mime.to_owned(),
                            bytes: bytes.len() as u64,
                            sha256: Some(util::content_hash(&bytes)),
                            stored: false,
                            ..Attachment::default()
                        };
                        attachments.push(json!(attachment));
                    }
                    None => lines.push("(a picture the server sent could not be read)".to_owned()),
                }
            }
            "audio" => match block.get("data").and_then(Value::as_str).and_then(decode_base64).and_then(|bytes| keep(&bytes)) {
                Some(id) => lines.push(format!("Audio ({mime}), kept as artifact://{id}")),
                None => lines.push("(a sound the server sent could not be read)".to_owned()),
            },
            "resource_link" => {
                let uri = block.get("uri").and_then(Value::as_str).unwrap_or("");
                let name = block.get("title").and_then(Value::as_str).or_else(|| block.get("name").and_then(Value::as_str)).unwrap_or("");
                let about = block.get("description").and_then(Value::as_str).map(|about| about.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|about| !about.is_empty());
                let mut line = if name.is_empty() || name == uri { uri.to_owned() } else { format!("{name}: {uri}") };
                if let Some(about) = about {
                    line.push_str(&format!(" ({about})"));
                }
                if !line.is_empty() {
                    lines.push(line);
                }
            }
            "resource" => {
                let resource = block.get("resource").cloned().unwrap_or(Value::Null);
                let uri = resource.get("uri").and_then(Value::as_str).unwrap_or("");
                let kind = resource.get("mimeType").and_then(Value::as_str).unwrap_or("");
                if let Some(text) = resource.get("text").and_then(Value::as_str) {
                    lines.push(if uri.is_empty() { text.trim_end().to_owned() } else { format!("{uri}:\n{}", text.trim_end()) });
                } else if let Some(id) = resource.get("blob").and_then(Value::as_str).and_then(decode_base64).and_then(|bytes| keep(&bytes)) {
                    lines.push(format!("{uri} ({kind}), kept as artifact://{id}"));
                }
            }
            _ => {}
        }
    }
    if let Some(structured) = structured {
        compact_lines(structured, "", &mut lines);
    }
    if lines.is_empty() {
        lines.push(match pictures {
            0 if is_error => format!("{server} reported a failure without saying why."),
            0 => "Done: the tool answered with nothing to read.".to_owned(),
            1 => "The result is one picture; it comes with this result.".to_owned(),
            n => format!("The result is {n} pictures; they come with this result."),
        });
    }
    let mut text = lines.join("\n");
    if is_error {
        text.push_str(&format!("\n{server} reports this call as failed. Change what its message names and call again, or go on without this tool."));
    }
    let (output, artifact) = crate::exec::offload_text(core, &run.session_id, text, core.config.run_limits);
    let mut display = json!({"mcp": {"server": server, "tool": run.tool.name}});
    if run.from_page {
        // The page reads the call's data as `structuredContent`.
        if let Some(Value::Object(data)) = structured {
            display = Value::Object(data.clone());
        }
    } else if !is_error
        && let Some(uri) = run.tool.page.clone().or_else(|| resource_uri(result.get("_meta")))
    {
        // The tool's interface (an MCP App), drawn by the conversation's sealed frame as a `ui`
        // entry of format `mcp-app`. The text above still goes to the model.
        match run.live.page(&uri).await {
            Ok(page) => {
                display[display_keys::UI] = json!({
                    "format": ui_formats::MCP_APP,
                    "title": run.tool.title,
                    "from": server,
                    "payload": {
                        "server": server,
                        "resource_uri": uri,
                        "html": page.html,
                        "csp": page.csp,
                        "permissions": page.permissions,
                        "mime_type": page.mime,
                        "tool_name": run.tool.name,
                        "tool_input": run.arguments,
                        "tool_result": slim(&result),
                    },
                });
            }
            Err(why) => tracing::warn!(server = %server, %uri, %why, "an MCP tool's interface could not be read; its text result stands"),
        }
    }
    ToolOutcome {
        ok: !is_error,
        output,
        display,
        tool: run.tool.model_name.clone(),
        args: run.shown,
        intent: run.intent,
        changed_files: Vec::new(),
        artifact,
        needs_approval: false,
        duration_ms: run.started.elapsed().as_millis() as u64,
        error_kind: is_error.then(|| "tool_error".to_owned()),
        attachments,
    }
}

// ---------------------------------------------------------------------------------------------
// A server's form (elicitation) as the conversation's form

/// `[{const, title}]` (titled options) or `enum` with the older `enumNames` beside it: the values
/// and what a person reads for each.
fn options_of(schema: &Value) -> Option<(Vec<String>, Vec<String>)> {
    let titled: Vec<&Value> = schema.get("oneOf").or_else(|| schema.get("anyOf")).and_then(Value::as_array).map(|items| items.iter().filter(|item| item.get("const").is_some()).collect()).unwrap_or_default();
    if !titled.is_empty() {
        let values: Vec<String> = titled.iter().map(|item| scalar_text(&item["const"])).collect();
        let labels = titled.iter().zip(&values).map(|(item, value)| item.get("title").and_then(Value::as_str).filter(|title| !title.is_empty()).unwrap_or(value).to_owned()).collect();
        return Some((values, labels));
    }
    let listed = schema.get("enum").and_then(Value::as_array)?;
    let values: Vec<String> = listed.iter().map(scalar_text).collect();
    let names: Vec<&str> = schema.get("enumNames").and_then(Value::as_array).map(|names| names.iter().map(|name| name.as_str().unwrap_or("")).collect()).unwrap_or_default();
    let labels = values.iter().enumerate().map(|(index, value)| names.get(index).copied().filter(|name| !name.is_empty()).unwrap_or(value).to_owned()).collect();
    Some((values, labels))
}

/// The type a property's schema names (the first that is not `null` when it names several).
fn type_of(property: &Value) -> &str {
    match property.get("type") {
        Some(Value::String(kind)) => kind,
        Some(Value::Array(kinds)) => kinds.iter().filter_map(Value::as_str).find(|kind| *kind != "null").unwrap_or(""),
        _ => "",
    }
}

/// An elicitation's flat schema as form fields (`text`, `choice`, `multi`, `toggle`), with what
/// the conversation's form knows beside: option labels, the kind of text, bounds, a hint. A
/// property of any other shape is asked for as plain text, so every key the server asked for can
/// be answered.
fn form_fields_of(schema: &Value) -> Vec<Value> {
    let required: Vec<&str> = schema.get("required").and_then(Value::as_array).map(|names| names.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    let mut fields = Vec::new();
    for (name, property) in schema.get("properties").and_then(Value::as_object).into_iter().flatten() {
        let mut field = Map::new();
        field.insert("name".to_owned(), json!(name));
        field.insert("label".to_owned(), json!(property.get("title").and_then(Value::as_str).filter(|title| !title.trim().is_empty()).unwrap_or(name)));
        if let Some(hint) = property.get("description").and_then(Value::as_str).filter(|hint| !hint.trim().is_empty()) {
            field.insert("hint".to_owned(), json!(hint));
        }
        if required.contains(&name.as_str()) {
            field.insert("required".to_owned(), json!(true));
        }
        if let Some(default) = property.get("default").filter(|default| !default.is_null()) {
            field.insert("default".to_owned(), default.clone());
        }
        let number = |key: &str| property.get(key).filter(|bound| bound.is_number()).cloned();
        let kind = type_of(property);
        if kind == "array" {
            let (values, labels) = property.get("items").and_then(options_of).unwrap_or_default();
            field.insert("kind".to_owned(), json!(form_fields::MULTI));
            field.insert("options".to_owned(), json!(values));
            field.insert("option_labels".to_owned(), json!(labels));
            for (bound, key) in [("minItems", "min_items"), ("maxItems", "max_items")] {
                if let Some(value) = number(bound) {
                    field.insert(key.to_owned(), value);
                }
            }
        } else if let Some((values, labels)) = options_of(property) {
            field.insert("kind".to_owned(), json!(form_fields::CHOICE));
            field.insert("options".to_owned(), json!(values));
            field.insert("option_labels".to_owned(), json!(labels));
        } else if kind == "boolean" {
            field.insert("kind".to_owned(), json!(form_fields::TOGGLE));
        } else if kind == "number" || kind == "integer" {
            field.insert("kind".to_owned(), json!(form_fields::TEXT));
            field.insert("input".to_owned(), json!(kind));
            for (bound, key) in [("minimum", "min"), ("maximum", "max")] {
                if let Some(value) = number(bound) {
                    field.insert(key.to_owned(), value);
                }
            }
        } else {
            let input = match property.get("format").and_then(Value::as_str).unwrap_or("") {
                "email" => "email",
                "uri" | "url" => "url",
                "date" => "date",
                "date-time" => "datetime",
                _ => "text",
            };
            field.insert("kind".to_owned(), json!(form_fields::TEXT));
            field.insert("input".to_owned(), json!(input));
            for (bound, key) in [("minLength", "min_length"), ("maxLength", "max_length")] {
                if let Some(value) = number(bound) {
                    field.insert(key.to_owned(), value);
                }
            }
            if let Some(pattern) = property.get("pattern").and_then(Value::as_str).filter(|pattern| !pattern.is_empty()) {
                field.insert("pattern".to_owned(), json!(pattern));
            }
        }
        fields.push(Value::Object(field));
    }
    fields
}

/// The form's answer (`{<field name>: value}`) as the content the server's schema asks for: each
/// property in its own type, and a field left empty left out.
fn content_of(schema: &Value, answer: &Value) -> Value {
    let mut content = Map::new();
    for (name, property) in schema.get("properties").and_then(Value::as_object).into_iter().flatten() {
        let Some(given) = answer.get(name).filter(|given| !given.is_null()) else { continue };
        let value = match (type_of(property), given) {
            ("boolean", Value::Bool(_)) => given.clone(),
            ("boolean", Value::String(text)) => json!(matches!(text.trim().to_ascii_lowercase().as_str(), "true" | "yes" | "on" | "1")),
            ("number", Value::String(text)) => match text.trim().parse::<f64>().ok().and_then(serde_json::Number::from_f64) {
                Some(number) => Value::Number(number),
                None => continue,
            },
            ("integer", Value::String(text)) => match text.trim().parse::<i64>() {
                Ok(number) => json!(number),
                Err(_) => continue,
            },
            ("integer", Value::Number(number)) => match number.as_i64().or_else(|| number.as_f64().filter(|float| float.fract() == 0.0).map(|float| float as i64)) {
                Some(whole) => json!(whole),
                None => given.clone(),
            },
            ("array", Value::Array(_)) => given.clone(),
            ("array", Value::String(text)) if !text.is_empty() => json!([text]),
            (_, Value::String(text)) if text.is_empty() => continue,
            _ => given.clone(),
        };
        content.insert(name.clone(), value);
    }
    Value::Object(content)
}
