//! The loopback endpoint outside front ends connect to: a conversation as an AG-UI event stream
//! over server-sent events.
//!
//! ```text
//! GET  <base_url>/agui/<session_id>   the conversation: a snapshot, then every change, until the
//!                                     front end goes away
//! POST <base_url>/agui/<session_id>   body: an AG-UI RunAgentInput. Its last user message starts
//!                                     a turn; the answer is that run's events, from RUN_STARTED
//!                                     to RUN_FINISHED or RUN_ERROR, then the stream ends
//! ```
//!
//! `base_url` is `http://127.0.0.1:<port>/<key>`: a free port on this computer only, and a random
//! key in the path that is made at every start and kept nowhere. A request is served only when its
//! `Host` is this address (a page elsewhere cannot reach it by pointing a name here) and its
//! `Origin`, when it has one, is a page on this computer.
//!
//! The frame's own HTTP server has fixed routes and plugins cannot add to it, so this small one
//! lives here. It speaks just enough HTTP/1.1 for these two requests, each on its own connection.

use crate::agui::{Mapper, ends_run};
use cc_protocol::contracts::frame::{flows, methods as frame, topics};
use cc_protocol::contracts::own::flows as own_flows;
use cc_protocol::contracts::now_ms;
use cc_protocol::{Ctx, RpcError};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;
use tokio::time::Instant;

/// One event from the frame, as it arrived: a journal patch or a `chatflow.live`.
pub struct Heard {
    pub topic: String,
    pub data: Value,
}

pub struct Server {
    pub base_url: String,
}

struct Shared {
    ctx: Ctx,
    heard: broadcast::Sender<Arc<Heard>>,
    key: String,
    port: u16,
}

const MAX_HEAD: u64 = 32 * 1024;
const MAX_BODY: usize = 8 * 1024 * 1024;
/// A connection that has not sent its whole request by then is dropped.
const REQUEST_TIME: Duration = Duration::from_secs(15);
/// A comment line this often keeps the stream open through proxies and shows a front end that left.
const KEEP_ALIVE: Duration = Duration::from_secs(15);

/// Open the endpoint on a free loopback port and serve it for as long as the plugin runs.
pub async fn start(ctx: Ctx, heard: broadcast::Sender<Arc<Heard>>) -> Result<Server, RpcError> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|error| RpcError::internal(format!("cannot open a local port for the AG-UI endpoint: {error}")))?;
    let port = listener.local_addr().map_err(|error| RpcError::internal(format!("the AG-UI endpoint has no address: {error}")))?.port();
    let key = uuid::Uuid::new_v4().simple().to_string();
    let base_url = format!("http://127.0.0.1:{port}/{key}");
    let shared = Arc::new(Shared { ctx, heard, key, port });
    tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    let shared = shared.clone();
                    tokio::spawn(async move {
                        if let Err(error) = serve(stream, &shared).await {
                            tracing::debug!(%error, "an AG-UI connection ended");
                        }
                    });
                }
                Err(error) => {
                    tracing::warn!(%error, "the AG-UI endpoint could not take a connection");
                    tokio::task::yield_now().await;
                }
            }
        }
    });
    Ok(Server { base_url })
}

struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> &str {
        self.headers.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str()).unwrap_or("")
    }
}

type Refusal = (u16, String);

fn refusal(status: u16, message: &str) -> Refusal {
    (status, message.to_owned())
}

async fn read_request(reader: &mut BufReader<TcpStream>) -> Result<Request, Refusal> {
    let mut method = String::new();
    let mut path = String::new();
    let mut headers = Vec::new();
    {
        // The request line and the headers together stay under MAX_HEAD.
        let mut head = (&mut *reader).take(MAX_HEAD);
        let mut line = String::new();
        loop {
            line.clear();
            let read = head.read_line(&mut line).await.map_err(|error| refusal(400, &format!("The request could not be read: {error}")))?;
            if read == 0 {
                return Err(refusal(400, "The request ended before its headers did, or they are too long."));
            }
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if method.is_empty() {
                let mut parts = trimmed.split(' ');
                match (parts.next(), parts.next(), parts.next()) {
                    (Some(verb), Some(target), Some(version)) if !verb.is_empty() && target.starts_with('/') && version.starts_with("HTTP/1.") => {
                        method = verb.to_owned();
                        path = target.to_owned();
                    }
                    _ => return Err(refusal(400, "The request line is not HTTP/1.1.")),
                }
            } else if trimmed.is_empty() {
                break;
            } else if let Some((name, value)) = trimmed.split_once(':') {
                headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
            } else {
                return Err(refusal(400, "A header line has no colon."));
            }
        }
    }
    let mut request = Request { method, path, headers, body: Vec::new() };
    if !request.header("transfer-encoding").is_empty() {
        return Err(refusal(411, "Send the body with a Content-Length."));
    }
    let length = match request.header("content-length") {
        "" => 0,
        text => text.parse::<usize>().map_err(|_| refusal(400, "Content-Length is not a number."))?,
    };
    if length > MAX_BODY {
        return Err(refusal(413, "The body is larger than 8 MB."));
    }
    if length > 0 {
        let mut body = vec![0_u8; length];
        reader.read_exact(&mut body).await.map_err(|error| refusal(400, &format!("The body could not be read: {error}")))?;
        request.body = body;
    }
    Ok(request)
}

/// `Some(port)` when an authority (`host[:port]`) names this computer.
fn loopback(authority: &str) -> Option<Option<u16>> {
    let (host, port) = match authority.strip_prefix("[::1]") {
        Some(rest) => ("[::1]", if rest.is_empty() { None } else { Some(rest.strip_prefix(':')?) }),
        None => match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        },
    };
    if !matches!(host, "localhost" | "127.0.0.1" | "[::1]") {
        return None;
    }
    match port {
        None => Some(None),
        Some(port) if !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()) => port.parse::<u16>().ok().map(Some),
        Some(_) => None,
    }
}

/// Whether an `Origin` is a page served from this computer.
fn local_origin(origin: &str) -> bool {
    origin.strip_prefix("http://").or_else(|| origin.strip_prefix("https://")).is_some_and(|authority| loopback(authority).is_some())
}

fn same_bytes(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0_u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        411 => "Length Required",
        413 => "Payload Too Large",
        502 => "Bad Gateway",
        _ => "Error",
    }
}

async fn respond(stream: &mut TcpStream, status: u16, cors: &str, body: &Value) -> std::io::Result<()> {
    let body = if status == 204 { String::new() } else { body.to_string() };
    let head = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n{cors}\r\n",
        reason(status),
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    stream.shutdown().await
}

async fn refuse(stream: &mut TcpStream, status: u16, cors: &str, message: &str) -> std::io::Result<()> {
    respond(stream, status, cors, &json!({"error": message})).await
}

/// What a posted run asks for.
struct Posted {
    text: String,
    thread_id: String,
    run_id: String,
    mode: &'static str,
    flow: String,
}

/// The text of the last user message of a RunAgentInput: a string, or the text parts of a list.
fn user_text(input: &Value) -> String {
    let Some(messages) = input.get("messages").and_then(Value::as_array) else { return String::new() };
    let Some(message) = messages.iter().rev().find(|message| message.get("role").and_then(Value::as_str) == Some("user")) else { return String::new() };
    match message.get("content") {
        Some(Value::String(text)) => text.trim().to_owned(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n\n")
            .trim()
            .to_owned(),
        _ => String::new(),
    }
}

async fn serve(stream: TcpStream, shared: &Shared) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let request = match tokio::time::timeout(REQUEST_TIME, read_request(&mut reader)).await {
        Ok(Ok(request)) => request,
        Ok(Err((status, message))) => return refuse(reader.get_mut(), status, "", &message).await,
        Err(_) => return Ok(()),
    };
    let mut stream = reader.into_inner();

    // Only this address, and only pages of this computer.
    if loopback(request.header("host")) != Some(Some(shared.port)) {
        return refuse(&mut stream, 403, "", "This endpoint answers only at its own local address.").await;
    }
    let origin = request.header("origin");
    if !origin.is_empty() && !local_origin(origin) {
        return refuse(&mut stream, 403, "", "This endpoint answers only pages served from this computer.").await;
    }
    let cors = if origin.is_empty() { String::new() } else { format!("Access-Control-Allow-Origin: {origin}\r\nVary: Origin\r\n") };

    let path = request.path.split(['?', '#']).next().unwrap_or("");
    let mut parts = path.split('/');
    let (Some(""), Some(key), Some("agui"), Some(session_id), None) = (parts.next(), parts.next(), parts.next(), parts.next(), parts.next()) else {
        return refuse(&mut stream, 404, &cors, "Nothing is served here. The address is <base_url>/agui/<session_id>.").await;
    };
    if !same_bytes(key.as_bytes(), shared.key.as_bytes()) {
        return refuse(&mut stream, 404, &cors, "Nothing is served here. Ask agentui.server for the current address.").await;
    }
    if session_id.is_empty() || session_id.len() > 128 || !session_id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_') {
        return refuse(&mut stream, 404, &cors, "That is not a session id.").await;
    }

    match request.method.as_str() {
        "OPTIONS" => {
            let allow = format!("{cors}Access-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: content-type, accept, cache-control, last-event-id\r\nAccess-Control-Max-Age: 600\r\n");
            respond(&mut stream, 204, &allow, &Value::Null).await
        }
        "GET" | "POST" => {
            let session = match shared.ctx.call(frame::SESSION_GET, json!({"id": session_id})).await {
                Ok(session) => session,
                Err(error) => return refuse(&mut stream, 404, &cors, &format!("No such conversation: {}", error.message)).await,
            };
            if request.method == "GET" {
                return stream_events(stream, shared, session_id, &cors, None).await;
            }
            let Ok(input) = serde_json::from_slice::<Value>(&request.body) else {
                return refuse(&mut stream, 400, &cors, "The body is not JSON. Send an AG-UI RunAgentInput.").await;
            };
            let text = user_text(&input);
            if text.is_empty() {
                return refuse(&mut stream, 400, &cors, "The run input has no user message with text. Put the request in messages, with role user.").await;
            }
            let word = |key: &str| input.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
            // Ask mode unless the front end says otherwise: steps that change something then wait
            // for the person, in the app.
            let auto = input.get("forwardedProps").and_then(|props| props.get("mode")).and_then(Value::as_str) == Some("auto");
            let posted = Posted {
                text,
                thread_id: word("threadId"),
                run_id: word("runId"),
                mode: if auto { "auto" } else { "ask" },
                flow: own_flows::flow_or_default(session.get("flow").and_then(Value::as_str).unwrap_or_default()).to_owned(),
            };
            stream_events(stream, shared, session_id, &cors, Some(posted)).await
        }
        _ => refuse(&mut stream, 405, &cors, "Use GET to follow the conversation or POST to start a run.").await,
    }
}

async fn write_event(stream: &mut TcpStream, event: &Value) -> std::io::Result<()> {
    stream.write_all(format!("data: {event}\n\n").as_bytes()).await?;
    stream.flush().await
}

/// The stream itself. With a posted run it starts the turn and ends with the run; without one it
/// starts from a snapshot and goes on until the front end leaves.
async fn stream_events(mut stream: TcpStream, shared: &Shared, session_id: &str, cors: &str, posted: Option<Posted>) -> std::io::Result<()> {
    // Listen first, then read: a patch written in between is held here and told apart by its revision.
    let mut heard = shared.heard.subscribe();
    let journal = match shared.ctx.call(frame::JOURNAL_READ, json!({"session_id": session_id})).await {
        Ok(journal) => journal,
        Err(error) => return refuse(&mut stream, 502, cors, &format!("The conversation could not be read: {}", error.message)).await,
    };
    let entries = journal.get("entries").and_then(Value::as_array).cloned().unwrap_or_default();
    let rev = journal.get("rev").and_then(Value::as_u64).unwrap_or(0);
    let mut mapper = Mapper::new(session_id);
    let ends_with_run = posted.is_some();
    let first = match posted {
        None => mapper.snapshot(&entries, now_ms()),
        Some(posted) => {
            mapper.set_thread(&posted.thread_id);
            mapper.prime(&entries);
            let turn = shared.ctx.call(&flows::method(&posted.flow, "turn"), json!({"session_id": session_id, "text": posted.text, "mode": posted.mode})).await;
            match turn {
                Ok(turn) => {
                    let run_id = if posted.run_id.is_empty() { turn.get("run_id").and_then(Value::as_str).unwrap_or("").to_owned() } else { posted.run_id };
                    vec![mapper.open_run(&run_id, now_ms())]
                }
                Err(error) => return refuse(&mut stream, 502, cors, &format!("The run did not start: {}", error.message)).await,
            }
        }
    };

    let head = format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: close\r\nX-Accel-Buffering: no\r\n{cors}\r\n");
    stream.write_all(head.as_bytes()).await?;
    for event in &first {
        write_event(&mut stream, event).await?;
    }

    let journal_topic = format!("{}{session_id}", topics::JOURNAL_PREFIX);
    let mut keep_alive = tokio::time::interval_at(Instant::now() + KEEP_ALIVE, KEEP_ALIVE);
    loop {
        tokio::select! {
            received = heard.recv() => {
                let heard_event = match received {
                    Ok(heard_event) => heard_event,
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        // Said, never skipped: the front end connects again and gets the state as it is.
                        let lost = json!({"type": "RUN_ERROR", "timestamp": now_ms(), "message": "The stream fell behind the conversation. Connect again for its current state.", "code": "lagged"});
                        write_event(&mut stream, &lost).await?;
                        break;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                };
                let events = if heard_event.topic == journal_topic {
                    let patch_rev = heard_event.data.get("rev").and_then(Value::as_u64).unwrap_or(0);
                    if patch_rev != 0 && patch_rev <= rev {
                        continue;
                    }
                    mapper.patch(&heard_event.data, now_ms())
                } else if heard_event.topic == crate::LIVE_TOPIC {
                    mapper.live(&heard_event.data, now_ms())
                } else {
                    continue;
                };
                let mut ended = false;
                for event in &events {
                    write_event(&mut stream, event).await?;
                    ended = ended || ends_run(event);
                }
                if ended && ends_with_run {
                    break;
                }
            }
            _ = keep_alive.tick() => {
                stream.write_all(b": keep-alive\n\n").await?;
                stream.flush().await?;
            }
        }
    }
    stream.shutdown().await
}
