//! The local page server: mockups over HTTP on `127.0.0.1`, a free port, under a random secret
//! path segment (`base_url = http://127.0.0.1:<port>/<key>`). One origin for all of it.
//!
//! | Path under `base_url` | What |
//! |---|---|
//! | `/board/<mockup_id>` | the board (`index.html`) |
//! | `/board/assets/<file>` | the board's own files, built into the binary |
//! | `/screen/<mockup_id>/<version or "latest">/<screen_id>` | one screen as a whole page |
//! | `/screen/<mockup_id>/<version or "latest">/assets/<file>` | a file of that version's assets |
//! | `/compare/<mockup_id>/<screen_id>?url=<built url>` | the compare page |
//! | `/present/<mockup_id>` | present mode |
//! | `POST /call` | `{method, params}` -> `{ok: true, result}` or `{ok: false, error}`; with `member` (a member's node id), the member's board through the mesh, read and comment only |
//! | `/events` | server-sent events: each `design.changed` as `data: <json>` |
//! | `/member/<node>/screen/<mockup_id>/<version or "latest">/<screen_id>` and `…/assets/<file>` | a member's screen and its files (`design.boards.*` through `mesh.service.call`) |
//!
//! A screen is served with a content policy that lets it load only from this origin (pictures
//! alone from anywhere) and connect to nothing, so a screen's own scripts cannot reach
//! `POST /call`; `/call` also answers only requests whose `Origin` is this origin (a request
//! with another origin, with `null`, or with none that the browser does not mark same-origin is
//! refused). HTTP/1.1 written by hand: one request per connection.

use crate::service::Core;
use crate::files::{mime_of, valid_file_name, valid_id};
use cc_protocol::{RpcError, codes};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// The board's files, by the name they are asked for.
const BOARD: &[(&str, &str)] = &[
    ("index.html", include_str!("../board/index.html")),
    ("board.css", include_str!("../board/board.css")),
    ("board.js", include_str!("../board/board.js")),
    ("editor.js", include_str!("../board/editor.js")),
    ("comment.js", include_str!("../board/comment.js")),
    ("compare.js", include_str!("../board/compare.js")),
    ("compare.html", include_str!("../board/compare.html")),
    ("present.js", include_str!("../board/present.js")),
    ("present.html", include_str!("../board/present.html")),
    ("vector.js", include_str!("../board/vector.js")),
    ("icons.js", include_str!("../board/icons.js")),
    ("effects.js", include_str!("../board/effects.js")),
    ("notes.js", include_str!("../board/notes.js")),
    ("presence.js", include_str!("../board/presence.js")),
    ("guest.js", include_str!("../board/guest.js")),
];

const HEAD_BYTES: usize = 64 << 10;
const BODY_BYTES: usize = 64 << 20;

/// The board's own pages: this origin only (its scripts, its screens in frames, `/call` and
/// `/events`).
const BOARD_POLICY: &str = "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self'; frame-src 'self'; worker-src 'self' blob:; object-src 'none'; base-uri 'none'; form-action 'none'";
/// The compare page also frames the built page, wherever it is served.
const COMPARE_POLICY: &str = "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self'; frame-src 'self' http: https:; object-src 'none'; base-uri 'none'; form-action 'none'";
/// A screen: its own markup, styles and scripts, files of this origin, and no connection at all.
/// Pictures alone may come from elsewhere: a screen captured from a running page keeps its
/// pictures by their address.
const SCREEN_POLICY: &str = "default-src 'none'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob: http: https:; font-src 'self' data:; media-src 'self' data: blob:; connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'";

struct Server {
    core: Arc<Core>,
    /// `/<key>`: the secret first path segment.
    prefix: String,
    /// `http://127.0.0.1:<port>`.
    origin: String,
}

struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }
}

/// Bind the server and serve until the process ends. Answers `base_url`.
pub async fn start(core: Arc<Core>) -> Result<String, RpcError> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.map_err(|error| RpcError::new(codes::UNAVAILABLE, format!("the design page server could not start on 127.0.0.1: {error}")))?;
    let port = listener.local_addr().map_err(|error| RpcError::internal(format!("the design page server has no address: {error}")))?.port();
    let key = uuid::Uuid::new_v4().simple().to_string();
    let origin = format!("http://127.0.0.1:{port}");
    let base_url = format!("{origin}/{key}");
    let server = Arc::new(Server { core, prefix: format!("/{key}"), origin });
    tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    let server = server.clone();
                    tokio::spawn(async move {
                        if let Err(error) = connection(server, stream).await {
                            tracing::debug!("design: a page request ended early: {error}");
                        }
                    });
                }
                Err(error) => {
                    tracing::warn!("design: the page server could not accept a connection: {error}");
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
        }
    });
    Ok(base_url)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

/// Read one request; None when the connection closed first or what came is not HTTP.
async fn read_request(stream: &mut TcpStream) -> std::io::Result<Option<Request>> {
    let mut buffer: Vec<u8> = Vec::with_capacity(4096);
    let mut chunk = [0u8; 8192];
    let head_end = loop {
        if let Some(at) = find(&buffer, b"\r\n\r\n") {
            break at;
        }
        if buffer.len() > HEAD_BYTES {
            return Ok(None);
        }
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            return Ok(None);
        }
        buffer.extend_from_slice(&chunk[..read]);
    };
    let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let (Some(method), Some(target)) = (first.next(), first.next()) else { return Ok(None) };
    let headers: Vec<(String, String)> = lines.filter_map(|line| line.split_once(':')).map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned())).collect();
    let length = headers.iter().find(|(name, _)| name.eq_ignore_ascii_case("content-length")).and_then(|(_, value)| value.parse::<usize>().ok()).unwrap_or(0);
    if length > BODY_BYTES {
        return Ok(None);
    }
    let mut body = buffer[head_end + 4..].to_vec();
    while body.len() < length {
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            return Ok(None);
        }
        body.extend_from_slice(&chunk[..read]);
    }
    body.truncate(length);
    let path = target.split(['?', '#']).next().unwrap_or("").to_owned();
    Ok(Some(Request { method: method.to_owned(), path, headers, body }))
}

/// `%20` and the like as the bytes they stand for.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |at: usize| bytes.get(at).and_then(|byte| (*byte as char).to_digit(16));
        match (bytes[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                i += 3;
            }
            (byte, _, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

async fn respond(stream: &mut TcpStream, status: &str, content_type: &str, policy: Option<&str>, body: &[u8]) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n",
        body.len()
    );
    if let Some(policy) = policy {
        head.push_str(&format!("Content-Security-Policy: {policy}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.shutdown().await
}

async fn respond_text(stream: &mut TcpStream, status: &str, text: &str) -> std::io::Result<()> {
    respond(stream, status, "text/plain; charset=utf-8", None, text.as_bytes()).await
}

async fn respond_error(stream: &mut TcpStream, error: &RpcError) -> std::io::Result<()> {
    let status = match error.code.as_str() {
        codes::NOT_FOUND => "404 Not Found",
        codes::INVALID_PARAMS => "400 Bad Request",
        codes::UNAVAILABLE => "503 Service Unavailable",
        _ => "500 Internal Server Error",
    };
    respond_text(stream, status, &error.message).await
}

pub(crate) fn board_file(name: &str) -> Option<&'static str> {
    BOARD.iter().find(|(file, _)| *file == name).map(|(_, content)| *content)
}

/// `latest` -> the current version; a number -> that version.
fn version_of(segment: &str) -> Result<Option<u32>, RpcError> {
    if segment == "latest" {
        return Ok(None);
    }
    segment.parse::<u32>().map(Some).map_err(|_| RpcError::invalid_params(format!("`{segment}` is not a version: use a number or `latest`.")))
}

/// Every `design.changed` to one listener, until it goes away.
async fn events(server: &Server, stream: &mut TcpStream) -> std::io::Result<()> {
    let mut changes = server.core.events.subscribe();
    stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: keep-alive\r\n\r\nretry: 2000\n\n").await?;
    let mut keep_alive = tokio::time::interval(Duration::from_secs(15));
    loop {
        tokio::select! {
            change = changes.recv() => match change {
                Ok(text) => stream.write_all(format!("data: {text}\n\n").as_bytes()).await?,
                // A listener that fell behind missed changes: tell it to read everything again.
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => stream.write_all(b"event: resync\ndata: {}\n\n").await?,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return Ok(()),
            },
            _ = keep_alive.tick() => stream.write_all(b": keep-alive\n\n").await?,
        }
        stream.flush().await?;
    }
}

/// `POST /call`: any `design.*` method, for the board. Only a page of this origin may call.
async fn call(server: &Server, request: &Request) -> Value {
    let refused = |message: &str| json!({ "ok": false, "error": RpcError::new(codes::INVALID_PARAMS, message) });
    // The board's pages are of this origin, and a browser names the origin of every POST it
    // sends. Anything else is refused: another site, a sandboxed frame or a local file (`null`),
    // and a caller that names no origin at all unless the browser itself says it is this origin's.
    let same_origin = match request.header("origin") {
        Some(origin) => origin == server.origin,
        None => request.header("sec-fetch-site") == Some("same-origin"),
    };
    if !same_origin || request.header("sec-fetch-site").is_some_and(|site| site != "same-origin") {
        return refused("only the design board may call this");
    }
    if !request.header("content-type").is_some_and(|kind| kind.to_ascii_lowercase().starts_with("application/json")) {
        return refused("send the call as application/json: {method, params}");
    }
    let Ok(body) = serde_json::from_slice::<Value>(&request.body) else {
        return refused("the body is not JSON: send {method, params}");
    };
    let Some(method) = body.get("method").and_then(Value::as_str).filter(|method| method.starts_with("design.")) else {
        return refused("`method` must be a design.* method");
    };
    let params = body.get("params").cloned().filter(|params| !params.is_null()).unwrap_or_else(|| json!({}));
    if let Some(member) = body.get("member").and_then(Value::as_str).filter(|member| !member.is_empty()) {
        return match member_method(&server.core, member, method, params).await {
            Ok(result) => json!({ "ok": true, "result": result }),
            Err(error) => json!({ "ok": false, "error": error }),
        };
    }
    match server.core.dispatch(method, params).await {
        Ok(result) => json!({ "ok": true, "result": result }),
        Err(error) => json!({ "ok": false, "error": error }),
    }
}

/// A node id as the mesh writes it: hex.
fn valid_node(node: &str) -> bool {
    !node.is_empty() && node.len() <= 128 && node.chars().all(|c| c.is_ascii_alphanumeric())
}

/// A board call for a member's mockup, carried to the member's shared service: looking and
/// commenting only (the member's own board edits it). Every call the read-only board makes
/// (`board.js`, `comment.js`, `notes.js`, `icons.js`, `compare.js`, `present.js`; `presence.js`
/// goes through the pane, not here) is mapped to its `design.boards.*` method or refused plainly.
async fn member_method(core: &Core, member: &str, method: &str, params: Value) -> Result<Value, RpcError> {
    use cc_protocol::contracts::design::{boards, methods};
    if !valid_node(member) {
        return Err(RpcError::invalid_params("`member` is not a computer of your network"));
    }
    let changed_there = |what: &str| Err(RpcError::new(codes::CONTRACT_VIOLATION, format!("This board is on another computer: {what} there. Here you can look at it and comment.")));
    let shared = match method {
        methods::MOCKUP_GET => boards::GET,
        methods::SCREEN_READ => boards::SCREEN_READ,
        methods::COMMENT_LIST => boards::COMMENT_LIST,
        methods::COMMENT_CREATE => boards::COMMENT_SEND,
        // The member's styles stay there: the board offers none for a board it only shows.
        methods::STYLES_READ => return Ok(json!({ "tokens": [], "parts": [] })),
        // A comment that lost its part is marked by the board that holds it.
        methods::COMMENT_EDIT | methods::COMMENT_DELETE => return changed_there("its comments are changed"),
        methods::SCREEN_EDIT | methods::SCREENS_EDIT | methods::SCREEN_WRITE | methods::SCREEN_DELETE | methods::VERSION_RESTORE | methods::APPROVE => return changed_there("its screens are changed"),
        methods::NOTE_CREATE | methods::NOTE_EDIT | methods::NOTE_DELETE => return changed_there("its notes are written"),
        methods::ICONS_LIST | methods::ICONS_READ => return changed_there("icons are added"),
        methods::COMPARE_RUN => return changed_there("it is compared with the built app"),
        _ => return changed_there("it is changed"),
    };
    core.member_call(member, shared, params).await
}

/// A member's screen as a whole page, or one of its files.
async fn member_screen(core: &Core, member: &str, mockup_id: &str, version: &str, screen_id: &str) -> Result<String, RpcError> {
    use cc_protocol::contracts::design::boards;
    let mut params = json!({ "mockup_id": mockup_id, "screen_id": screen_id });
    if let Some(n) = version_of(version)? {
        params["version"] = json!(n);
    }
    let read = core.member_call(member, boards::SCREEN_READ, params).await?;
    let text = |name: &str| read.get(name).and_then(Value::as_str).unwrap_or_default().to_owned();
    let name = read.get("screen").and_then(|screen| screen.get("name")).and_then(Value::as_str).unwrap_or("Screen").to_owned();
    Ok(crate::html::Document::parse(&text("html")).page(&text("css"), &name))
}

async fn member_asset(core: &Core, member: &str, mockup_id: &str, version: &str, file: &str) -> Result<(String, Vec<u8>), RpcError> {
    use cc_protocol::contracts::design::boards;
    let mut params = json!({ "mockup_id": mockup_id, "name": file });
    if let Some(n) = version_of(version)? {
        params["version"] = json!(n);
    }
    let read = core.member_call(member, boards::ASSET_READ, params).await?;
    let bytes = read.get("data").and_then(Value::as_str).and_then(crate::browser::base64_decode).ok_or_else(|| RpcError::not_found("no such file"))?;
    let mime = read.get("mime").and_then(Value::as_str).filter(|mime| !mime.is_empty()).map(str::to_owned).unwrap_or_else(|| mime_of(file).to_owned());
    Ok((mime, bytes))
}

async fn connection(server: Arc<Server>, mut stream: TcpStream) -> std::io::Result<()> {
    let Some(request) = read_request(&mut stream).await? else { return Ok(()) };
    // Nothing is said to a request without the key: not even that a server is here for it.
    let Some(rest) = request.path.strip_prefix(server.prefix.as_str()).filter(|rest| rest.is_empty() || rest.starts_with('/')) else {
        return respond_text(&mut stream, "404 Not Found", "not found").await;
    };
    let segments: Vec<String> = rest.split('/').filter(|segment| !segment.is_empty()).map(percent_decode).collect();
    let segments: Vec<&str> = segments.iter().map(String::as_str).collect();
    let get = request.method == "GET" || request.method == "HEAD";
    match (request.method.as_str(), segments.as_slice()) {
        ("POST", ["call"]) => {
            let answer = call(&server, &request).await;
            respond(&mut stream, "200 OK", "application/json", None, answer.to_string().as_bytes()).await
        }
        (_, ["events"]) if get => events(&server, &mut stream).await,
        (_, ["board", "assets", file]) if get => match board_file(file) {
            Some(content) => respond(&mut stream, "200 OK", mime_of(file), None, content.as_bytes()).await,
            None => respond_text(&mut stream, "404 Not Found", "no such board file").await,
        },
        (_, ["board", mockup_id]) if get && valid_id(mockup_id) => respond(&mut stream, "200 OK", "text/html; charset=utf-8", Some(BOARD_POLICY), board_file("index.html").unwrap_or("").as_bytes()).await,
        (_, ["present", mockup_id]) if get && valid_id(mockup_id) => respond(&mut stream, "200 OK", "text/html; charset=utf-8", Some(BOARD_POLICY), board_file("present.html").unwrap_or("").as_bytes()).await,
        (_, ["compare", mockup_id, screen_id]) if get && valid_id(mockup_id) && valid_id(screen_id) => {
            respond(&mut stream, "200 OK", "text/html; charset=utf-8", Some(COMPARE_POLICY), board_file("compare.html").unwrap_or("").as_bytes()).await
        }
        (_, ["member", member, "screen", mockup_id, version, "assets", file]) if get && valid_node(member) && valid_id(mockup_id) && valid_file_name(file) => {
            match member_asset(&server.core, member, mockup_id, version, file).await {
                Ok((mime, bytes)) => respond(&mut stream, "200 OK", &mime, Some(SCREEN_POLICY), &bytes).await,
                Err(error) => respond_error(&mut stream, &error).await,
            }
        }
        (_, ["member", member, "screen", mockup_id, version, screen_id]) if get && valid_node(member) && valid_id(mockup_id) && valid_id(screen_id) => {
            match member_screen(&server.core, member, mockup_id, version, screen_id).await {
                Ok(page) => respond(&mut stream, "200 OK", "text/html; charset=utf-8", Some(SCREEN_POLICY), page.as_bytes()).await,
                Err(error) => respond_error(&mut stream, &error).await,
            }
        }
        (_, ["screen", mockup_id, version, "assets", file]) if get && valid_id(mockup_id) && valid_file_name(file) => {
            let found = match version_of(version) {
                Ok(Some(n)) => Ok(n),
                Ok(None) => server.core.store.mockup(mockup_id).await.map(|record| record.mockup.version),
                Err(error) => Err(error),
            };
            match found.map(|n| server.core.files.asset(mockup_id, n, file)) {
                Ok(Some(path)) => match std::fs::read(&path) {
                    Ok(bytes) => respond(&mut stream, "200 OK", mime_of(file), Some(SCREEN_POLICY), &bytes).await,
                    Err(_) => respond_text(&mut stream, "404 Not Found", "no such file").await,
                },
                Ok(None) => respond_text(&mut stream, "404 Not Found", "no such file").await,
                Err(error) => respond_error(&mut stream, &error).await,
            }
        }
        (_, ["screen", mockup_id, version, screen_id]) if get && valid_id(mockup_id) && valid_id(screen_id) => {
            let page = match version_of(version) {
                Ok(version) => server.core.screen_page(mockup_id, screen_id, version).await,
                Err(error) => Err(error),
            };
            match page {
                Ok(page) => respond(&mut stream, "200 OK", "text/html; charset=utf-8", Some(SCREEN_POLICY), page.as_bytes()).await,
                Err(error) => respond_error(&mut stream, &error).await,
            }
        }
        _ => respond_text(&mut stream, "404 Not Found", "not found").await,
    }
}
