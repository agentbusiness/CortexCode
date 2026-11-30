//! The wire to one outside MCP server: JSON-RPC 2.0 over stdio (a program this plugin starts; one
//! message per line on its stdin and stdout) or over streamable HTTP (each message a POST; the
//! answer comes as JSON or as a stream of server-sent events).
//!
//! The wire knows messages, not MCP: [`crate::mcp_client`] does the handshake, the tools and the
//! questions. A request waits for the answer with its id; what the server sends on its own (its
//! requests and notifications) goes to the `incoming` channel given when the wire is opened.
//!
//! A stdio server runs as the leader of its own session and process group (`setsid`), like the
//! plugin's shells and jobs, so the whole group is stopped at once; its stdin is this plugin's
//! pipe, so a plugin that dies takes the server with it (the pipe closes, and a server ends when
//! its stdin does). It gets a small environment of its own, never this plugin's (which holds the
//! frame's token).

use serde_json::{Value, json};
use std::collections::HashMap;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};

/// How much of a stdio server's stderr is kept to say why it failed.
const STDERR_TAIL: usize = 2 * 1024;
/// How long a stdio server gets to end after its stdin closed, before its group is stopped.
const EXIT_GRACE: Duration = Duration::from_secs(2);
/// How long a connection to an HTTP server may take to open.
const CONNECT_LIMIT: Duration = Duration::from_secs(15);

/// Why a request got no result.
#[derive(Debug, Clone, PartialEq)]
pub enum Trouble {
    /// The server answered with a JSON-RPC error.
    Refused,
    /// The connection is gone (the program ended, the stream broke, the session expired).
    Closed,
    /// No answer within the time given.
    TimedOut,
    /// The HTTP request itself failed (no connection, a status that is no JSON-RPC answer).
    Transport,
}

#[derive(Debug, Clone)]
pub struct WireError {
    pub trouble: Trouble,
    /// The JSON-RPC error code ([`Trouble::Refused`]); 0 otherwise.
    pub code: i64,
    pub message: String,
    pub data: Option<Value>,
}

impl WireError {
    fn new(trouble: Trouble, message: impl Into<String>) -> WireError {
        WireError { trouble, code: 0, message: message.into(), data: None }
    }

    pub fn closed(reason: &str) -> WireError {
        WireError::new(Trouble::Closed, reason)
    }

    /// A JSON-RPC `error` member.
    fn refused(error: &Value) -> WireError {
        WireError {
            trouble: Trouble::Refused,
            code: error.get("code").and_then(Value::as_i64).unwrap_or(0),
            message: error.get("message").and_then(Value::as_str).unwrap_or("the server refused the request").trim().to_owned(),
            data: error.get("data").cloned(),
        }
    }
}

/// What the server sent on its own.
#[derive(Debug)]
pub enum Incoming {
    Request { id: Value, method: String, params: Value },
    Notification { method: String, params: Value },
    /// The connection ended; the text says why.
    Closed(String),
}

/// A program to start as a stdio server.
pub struct Launch {
    pub command: String,
    pub args: Vec<String>,
    /// Added to the small environment every server gets.
    pub env: Vec<(String, String)>,
    pub cwd: PathBuf,
}

type Waiter = oneshot::Sender<Result<Value, WireError>>;

/// What the reading side and the asking side share.
struct Shared {
    pending: Mutex<HashMap<u64, Waiter>>,
    incoming: mpsc::UnboundedSender<Incoming>,
    closed: Mutex<Option<String>>,
}

impl Shared {
    fn pending(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Waiter>> {
        self.pending.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn closed(&self) -> Option<String> {
        self.closed.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
    }

    /// The connection ended: every waiting request fails with the reason, once.
    fn close(&self, reason: &str) {
        {
            let mut closed = self.closed.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            if closed.is_some() {
                return;
            }
            *closed = Some(reason.to_owned());
        }
        let waiting: Vec<Waiter> = self.pending().drain().map(|(_, waiter)| waiter).collect();
        for waiter in waiting {
            let _ = waiter.send(Err(WireError::closed(reason)));
        }
        let _ = self.incoming.send(Incoming::Closed(reason.to_owned()));
    }

    /// One message from the server: an answer to a request of ours, or something of its own.
    /// `own` is the id of the request whose HTTP answer stream this message came on: its answer is
    /// returned instead of being looked up.
    fn take(&self, message: Value, own: Option<u64>) -> Option<Result<Value, WireError>> {
        if let Value::Array(batch) = message {
            // Batches left the protocol in 2025-06-18; an older server may still send one.
            let mut answer = None;
            for item in batch {
                if let Some(found) = self.take(item, own) {
                    answer = Some(found);
                }
            }
            return answer;
        }
        let method = message.get("method").and_then(Value::as_str).map(str::to_owned);
        let id = message.get("id").filter(|id| !id.is_null()).cloned();
        match (method, id) {
            (Some(method), Some(id)) => {
                let _ = self.incoming.send(Incoming::Request { id, method, params: message.get("params").cloned().unwrap_or(Value::Null) });
                None
            }
            (Some(method), None) => {
                let _ = self.incoming.send(Incoming::Notification { method, params: message.get("params").cloned().unwrap_or(Value::Null) });
                None
            }
            (None, Some(id)) => {
                // Our ids are numbers; an id of another shape answers nothing we asked.
                let key = id.as_u64()?;
                let answer = match message.get("error").filter(|error| !error.is_null()) {
                    Some(error) => Err(WireError::refused(error)),
                    None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                };
                if own == Some(key) {
                    return Some(answer);
                }
                if let Some(waiter) = self.pending().remove(&key) {
                    let _ = waiter.send(answer);
                }
                None
            }
            (None, None) => None,
        }
    }
}

struct StdioLink {
    /// Lines for the server's stdin; taken away to close it.
    out: Mutex<Option<mpsc::UnboundedSender<String>>>,
    /// The server's process id, which is its process group's id too.
    pid: i32,
    exited: Arc<AtomicBool>,
}

struct HttpLink {
    client: reqwest::Client,
    url: String,
    /// The person's headers for this server (an `Authorization`).
    headers: Vec<(String, String)>,
    /// `Mcp-Session-Id`, when the server gave one (the handshake era).
    session: Mutex<Option<String>>,
    /// The agreed revision, sent as `MCP-Protocol-Version` once known.
    version: Mutex<Option<String>>,
    /// 2026-07-28: no session, and no message of its own for a wait given up.
    stateless: AtomicBool,
    /// The task that listens for what the server sends between requests.
    listener: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

enum Link {
    Stdio(StdioLink),
    Http(Arc<HttpLink>),
}

pub struct Wire {
    link: Link,
    shared: Arc<Shared>,
    next: AtomicU64,
}

/// A request that is waited for: when the wait is given up (a time limit, a cancelled call) the
/// server is told, and the answer is no longer kept for.
struct Waiting<'a> {
    wire: &'a Wire,
    id: u64,
    answered: bool,
    /// Whether the server is told when the wait is given up.
    tell: bool,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if self.answered {
            return;
        }
        self.wire.shared.pending().remove(&self.id);
        if self.tell && self.wire.closed().is_none() && !self.wire.stateless_http() {
            self.wire.notify("notifications/cancelled", json!({"requestId": self.id, "reason": "the call was stopped"}));
        }
    }
}

/// The folders a server's program is looked for in, and its `PATH`: this process's, then what the
/// person's login shell adds (an app opened from the Dock lacks `~/.zshrc`'s additions, where
/// `npx` and `uvx` usually are).
fn search_path() -> String {
    let mut dirs: Vec<String> = std::env::var("PATH").unwrap_or_default().split(':').filter(|dir| !dir.is_empty()).map(str::to_owned).collect();
    for dir in crate::util::login_path() {
        if !dirs.contains(dir) {
            dirs.push(dir.clone());
        }
    }
    dirs.join(":")
}

/// The program `command` names: a path as it is (`~/` opened), a bare name looked up on `path`.
fn program(command: &str, path: &str) -> PathBuf {
    if command.contains('/') {
        return crate::util::expand_home(command);
    }
    use std::os::unix::fs::PermissionsExt;
    path.split(':')
        .map(|dir| Path::new(dir).join(command))
        .find(|candidate| std::fs::metadata(candidate).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0))
        .unwrap_or_else(|| PathBuf::from(command))
}

/// What of this process's environment a server gets: where the person's files and settings are,
/// their language, a proxy. Nothing of the app's own (no `CORTEX_*`).
const PASSED_ENV: &[&str] = &[
    "HOME", "USER", "LOGNAME", "SHELL", "LANG", "LC_ALL", "LC_CTYPE", "TMPDIR", "TZ", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS",
    "SSL_CERT_FILE", "SSL_CERT_DIR", "NODE_EXTRA_CA_CERTS", "HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "no_proxy", "all_proxy",
];

impl Wire {
    /// Start `launch` and speak with it over its stdin and stdout. Blocking for a moment the first
    /// time (the login shell is asked for its PATH once): call it from `spawn_blocking`, inside
    /// the runtime.
    pub fn spawn(launch: &Launch, incoming: mpsc::UnboundedSender<Incoming>) -> Result<Arc<Wire>, String> {
        let path = search_path();
        let program = program(&launch.command, &path);
        let mut command = tokio::process::Command::new(&program);
        command.args(&launch.args).env_clear().env("PATH", &path);
        for name in PASSED_ENV {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command.envs(launch.env.iter().map(|(name, value)| (name.as_str(), value.as_str())));
        command.current_dir(&launch.cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        // SAFETY: setsid is async-signal-safe; the server becomes the leader of its own session and
        // process group, so the group is stopped as a whole and nothing of it can read a terminal.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = command.spawn().map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => format!("the program `{}` was not found on this computer", launch.command),
            std::io::ErrorKind::PermissionDenied => format!("`{}` may not be run (it is not executable)", program.display()),
            _ => format!("`{}` did not start: {error}", launch.command),
        })?;
        let pid = child.id().map(|pid| pid as i32).unwrap_or(0);
        let (stdin, stdout, stderr) = match (child.stdin.take(), child.stdout.take(), child.stderr.take()) {
            (Some(stdin), Some(stdout), Some(stderr)) => (stdin, stdout, stderr),
            _ => return Err(format!("`{}` started without its pipes", launch.command)),
        };
        let shared = Arc::new(Shared { pending: Mutex::new(HashMap::new()), incoming, closed: Mutex::new(None) });
        let exited = Arc::new(AtomicBool::new(false));

        // Writing: one line per message. The task ends when the sender is taken away, and the
        // stdin it owns closes with it: the server's cue to end.
        let (out, mut lines) = mpsc::unbounded_channel::<String>();
        tokio::spawn(async move {
            let mut stdin = stdin;
            while let Some(line) = lines.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err() || stdin.write_all(b"\n").await.is_err() || stdin.flush().await.is_err() {
                    break;
                }
            }
        });

        // What the server says beside the protocol, kept to explain a failure.
        let said = Arc::new(Mutex::new(String::new()));
        let keep = said.clone();
        tokio::spawn(async move {
            let mut stderr = stderr;
            let mut buffer = vec![0u8; 4096];
            loop {
                match stderr.read(&mut buffer).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let mut tail = keep.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                        tail.push_str(&String::from_utf8_lossy(&buffer[..n]));
                        if tail.len() > STDERR_TAIL {
                            let mut cut = tail.len() - STDERR_TAIL;
                            while !tail.is_char_boundary(cut) {
                                cut += 1;
                            }
                            tail.drain(..cut);
                        }
                    }
                }
            }
        });

        // Reading: one message per line. A line that is no JSON is a server printing to stdout;
        // it is left out.
        let (ended, mut output_ended) = mpsc::unbounded_channel::<()>();
        let reading = shared.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                match serde_json::from_str::<Value>(line) {
                    Ok(message) => {
                        reading.take(message, None);
                    }
                    Err(_) => tracing::debug!(line = %line.chars().take(200).collect::<String>(), "an MCP server wrote a line that is no message"),
                }
            }
            let _ = ended.send(());
        });

        // The end: the program exits, or closes its output (then it gets a moment to exit and its
        // group is stopped). The reason names the exit and what the program last said.
        let ending = shared.clone();
        let gone = exited.clone();
        let name = launch.command.clone();
        tokio::spawn(async move {
            let status = tokio::select! {
                status = child.wait() => status.ok(),
                _ = output_ended.recv() => match tokio::time::timeout(EXIT_GRACE, child.wait()).await {
                    Ok(status) => status.ok(),
                    Err(_) => {
                        crate::shell::kill_group(pid).await;
                        child.wait().await.ok()
                    }
                },
            };
            gone.store(true, Ordering::SeqCst);
            // Whatever of its group is left (helpers it started) goes with it.
            crate::shell::kill_group(pid).await;
            let how = match status {
                Some(status) => match (status.code(), status.signal()) {
                    (Some(0), _) => "ended".to_owned(),
                    (Some(code), _) => format!("ended with exit code {code}"),
                    (None, Some(signal)) => format!("was stopped by signal {signal}"),
                    (None, None) => "ended".to_owned(),
                },
                None => "ended".to_owned(),
            };
            let last = said.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).trim().lines().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(" | ");
            let reason = if last.is_empty() { format!("`{name}` {how}") } else { format!("`{name}` {how}; it said: {last}") };
            ending.close(&reason);
        });

        Ok(Arc::new(Wire { link: Link::Stdio(StdioLink { out: Mutex::new(Some(out)), pid, exited }), shared, next: AtomicU64::new(1) }))
    }

    /// Speak with the server at `url` (streamable HTTP). Nothing is sent yet.
    pub fn http(url: &str, headers: Vec<(String, String)>, incoming: mpsc::UnboundedSender<Incoming>) -> Result<Arc<Wire>, String> {
        let client = reqwest::Client::builder()
            .connect_timeout(CONNECT_LIMIT)
            .user_agent(concat!("CortexCode/", env!("CARGO_PKG_VERSION"), " (MCP client)"))
            .build()
            .map_err(|error| format!("no HTTPS client could be made: {error}"))?;
        let shared = Arc::new(Shared { pending: Mutex::new(HashMap::new()), incoming, closed: Mutex::new(None) });
        let link = HttpLink { client, url: url.to_owned(), headers, session: Mutex::new(None), version: Mutex::new(None), stateless: AtomicBool::new(false), listener: Mutex::new(None) };
        Ok(Arc::new(Wire { link: Link::Http(Arc::new(link)), shared, next: AtomicU64::new(1) }))
    }

    /// Why the connection is gone; None while it stands.
    pub fn closed(&self) -> Option<String> {
        self.shared.closed()
    }

    /// The process group of a stdio server while it runs.
    pub fn pid(&self) -> Option<i32> {
        match &self.link {
            Link::Stdio(stdio) if !stdio.exited.load(Ordering::SeqCst) && stdio.pid > 1 => Some(stdio.pid),
            _ => None,
        }
    }

    fn stateless_http(&self) -> bool {
        matches!(&self.link, Link::Http(http) if http.stateless.load(Ordering::SeqCst))
    }

    /// The revision spoken with the server (None: not known yet): an HTTP server gets it as a
    /// header from now on. `stateless` (2026-07-28): a wait given up is not told to an HTTP server
    /// in a message of its own (its answer stream closing says it). Nothing to do on stdio.
    pub fn agreed(&self, version: Option<&str>, stateless: bool) {
        if let Link::Http(http) = &self.link {
            *http.version.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = version.map(str::to_owned);
            http.stateless.store(stateless, Ordering::SeqCst);
        }
    }

    /// Send one line to a stdio server; false when its stdin is closed.
    fn write(&self, stdio: &StdioLink, message: &Value) -> bool {
        let out = stdio.out.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        out.as_ref().is_some_and(|out| out.send(message.to_string()).is_ok())
    }

    /// One request and its result. `limit`: how long the answer may take (None: as long as the
    /// caller waits; dropping the future gives the wait up and tells the server). `about`: what
    /// the request is about (a tool's name, a resource's address), for the HTTP headers of
    /// 2026-07-28.
    pub async fn request(&self, method: &str, params: Value, limit: Option<Duration>, about: Option<&str>) -> Result<Value, WireError> {
        self.ask(method, params, limit, about, true).await
    }

    /// A request a server of an earlier revision may not know (`server/discover`, asked before
    /// any handshake): like [`Wire::request`], but a wait given up is not told to the server, which
    /// has seen no `initialize` yet.
    pub async fn probe(&self, method: &str, params: Value, limit: Duration) -> Result<Value, WireError> {
        self.ask(method, params, Some(limit), None, false).await
    }

    async fn ask(&self, method: &str, params: Value, limit: Option<Duration>, about: Option<&str>, tell: bool) -> Result<Value, WireError> {
        if let Some(reason) = self.closed() {
            return Err(WireError::closed(&reason));
        }
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let mut message = json!({"jsonrpc": "2.0", "id": id, "method": method});
        if !params.is_null() {
            message["params"] = params;
        }
        let mut waiting = Waiting { wire: self, id, answered: false, tell };
        let answer = match &self.link {
            Link::Stdio(stdio) => {
                let (waiter, answered) = oneshot::channel();
                self.shared.pending().insert(id, waiter);
                if !self.write(stdio, &message) {
                    self.shared.pending().remove(&id);
                    waiting.answered = true;
                    return Err(WireError::closed(&self.closed().unwrap_or_else(|| "the server's input is closed".to_owned())));
                }
                let got = async { answered.await.unwrap_or_else(|_| Err(WireError::closed("the connection ended before the answer"))) };
                match limit {
                    Some(limit) => match tokio::time::timeout(limit, got).await {
                        Ok(answer) => answer,
                        // The guard tells the server and forgets the request.
                        Err(_) => return Err(WireError::new(Trouble::TimedOut, format!("no answer to {method} within {} s", limit.as_secs()))),
                    },
                    None => got.await,
                }
            }
            Link::Http(http) => {
                let exchange = http.exchange(&self.shared, &message, Some(id), method, about);
                match limit {
                    Some(limit) => match tokio::time::timeout(limit, exchange).await {
                        Ok(answer) => answer,
                        Err(_) => return Err(WireError::new(Trouble::TimedOut, format!("no answer to {method} within {} s", limit.as_secs()))),
                    },
                    None => exchange.await,
                }
            }
        };
        waiting.answered = true;
        answer
    }

    /// Tell the server something that takes no answer. Never waits.
    pub fn notify(&self, method: &str, params: Value) {
        let mut message = json!({"jsonrpc": "2.0", "method": method});
        if !params.is_null() {
            message["params"] = params;
        }
        self.send(message, method);
    }

    /// Answer a request the server made: its result, or a JSON-RPC error (code and message).
    pub fn respond(&self, id: Value, answer: Result<Value, (i64, String)>) {
        let message = match answer {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err((code, text)) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": text}}),
        };
        self.send(message, "");
    }

    fn send(&self, message: Value, method: &str) {
        match &self.link {
            Link::Stdio(stdio) => {
                self.write(stdio, &message);
            }
            Link::Http(http) => {
                // Without a runtime (the process is ending) nothing is sent.
                if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                    let (http, shared, method) = (http.clone(), self.shared.clone(), method.to_owned());
                    runtime.spawn(async move {
                        if let Err(error) = http.exchange(&shared, &message, None, &method, None).await {
                            tracing::debug!(error = %error.message, "a message to an MCP server was not taken");
                        }
                    });
                }
            }
        }
    }

    /// Listen for what an HTTP server of the handshake era sends between requests (its GET stream:
    /// a changed tool list). A server without such a stream answers 405 and nothing listens; a
    /// stream that ends is not opened again (the list is then read anew when the server says so in
    /// an answer stream, or when it is started again). Nothing to do on stdio.
    pub fn listen(&self) {
        let Link::Http(http) = &self.link else { return };
        let (link, shared) = (http.clone(), self.shared.clone());
        let task = tokio::spawn(async move {
            let mut request = link.client.get(&link.url).header("Accept", "text/event-stream");
            request = link.dress(request);
            let Ok(mut response) = request.send().await else { return };
            if !response.status().is_success() || !is_event_stream(&response) {
                return;
            }
            let mut events = Events::default();
            while let Ok(Some(chunk)) = response.chunk().await {
                for message in events.push(&chunk) {
                    shared.take(message, None);
                }
            }
        });
        if let Some(old) = http.listener.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).replace(task) {
            old.abort();
        }
    }

    /// End the connection in order: a stdio server's stdin closes, it gets a moment to end, then
    /// its group is stopped; an HTTP session of the handshake era is given back.
    pub async fn shutdown(&self) {
        match &self.link {
            Link::Stdio(stdio) => {
                stdio.out.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take();
                let deadline = tokio::time::Instant::now() + EXIT_GRACE;
                while !stdio.exited.load(Ordering::SeqCst) && tokio::time::Instant::now() < deadline {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                if !stdio.exited.load(Ordering::SeqCst) {
                    crate::shell::kill_group(stdio.pid).await;
                }
            }
            Link::Http(http) => {
                if let Some(listener) = http.listener.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take() {
                    listener.abort();
                }
                let session = http.session.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take();
                if session.is_some() {
                    let mut request = http.client.delete(&http.url);
                    request = http.dress(request);
                    if let Some(session) = &session {
                        request = request.header("Mcp-Session-Id", session);
                    }
                    let _ = tokio::time::timeout(Duration::from_secs(3), request.send()).await;
                }
            }
        }
        self.shared.close("the server was stopped");
    }
}

fn is_event_stream(response: &reqwest::Response) -> bool {
    response.headers().get("content-type").and_then(|value| value.to_str().ok()).is_some_and(|kind| kind.trim().to_ascii_lowercase().starts_with("text/event-stream"))
}

/// A header value this client may send: visible ASCII (a tool's name with other characters is
/// left out of the headers; the message's body still names it).
fn header_safe(text: &str) -> bool {
    !text.is_empty() && text.len() <= 512 && text.bytes().all(|b| (0x20..0x7f).contains(&b))
}

impl HttpLink {
    /// The headers every request to this server carries: the person's, the session and the revision.
    fn dress(&self, mut request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        for (name, value) in &self.headers {
            request = request.header(name.as_str(), value.as_str());
        }
        if let Some(session) = self.session.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).as_deref() {
            request = request.header("Mcp-Session-Id", session);
        }
        if let Some(version) = self.version.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).as_deref() {
            request = request.header("MCP-Protocol-Version", version);
        }
        request
    }

    /// POST one message. With `own` (a request's id) the answer to it is returned, from a JSON
    /// body or from the stream of events the server answers with; what else comes on that stream
    /// (the server's own requests and notifications) goes to `shared`. Without `own` (a
    /// notification, an answer of ours) the server takes it with 202 and `Null` is returned.
    async fn exchange(&self, shared: &Shared, message: &Value, own: Option<u64>, method: &str, about: Option<&str>) -> Result<Value, WireError> {
        let mut request = self.client.post(&self.url).header("Content-Type", "application/json").header("Accept", "application/json, text/event-stream");
        request = self.dress(request);
        // uncertain: 2026-07-28 asks for `Mcp-Method` on every POST and `Mcp-Name` where the
        // request is about one named thing; taken here as the tool's name and the resource's URI.
        // Sent to every server: one of an earlier revision does not read them.
        if header_safe(method) {
            request = request.header("Mcp-Method", method);
            if let Some(about) = about.filter(|about| header_safe(about)) {
                request = request.header("Mcp-Name", about);
            }
        }
        let mut response = request.body(message.to_string()).send().await.map_err(|error| {
            let why = if error.is_timeout() {
                "the server did not answer in time".to_owned()
            } else if error.is_connect() {
                "no connection to the server".to_owned()
            } else {
                error.to_string()
            };
            WireError::new(Trouble::Transport, why)
        })?;
        if let Some(session) = response.headers().get("mcp-session-id").and_then(|value| value.to_str().ok()) {
            *self.session.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(session.to_owned());
        }
        let status = response.status();
        if !status.is_success() {
            // A session the server no longer knows: the connection is over, and the next use
            // opens a new one.
            let had_session = self.session.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).is_some();
            if status == reqwest::StatusCode::NOT_FOUND && had_session {
                shared.close("the server ended the session");
                return Err(WireError::closed("the server ended the session"));
            }
            // An error status may still carry the JSON-RPC error that explains it.
            let body = response.text().await.unwrap_or_default();
            if let Ok(value) = serde_json::from_str::<Value>(&body)
                && let Some(error) = value.get("error").filter(|error| error.is_object())
            {
                return Err(WireError::refused(error));
            }
            let why = match status.as_u16() {
                401 | 403 => format!("the server refused the request ({}): it wants a sign-in or another key", status.as_u16()),
                404 => "nothing answers at that address (404)".to_owned(),
                code => format!("the server answered {code}"),
            };
            return Err(WireError::new(Trouble::Transport, why));
        }
        let Some(own) = own else { return Ok(Value::Null) };
        if is_event_stream(&response) {
            let mut events = Events::default();
            loop {
                match response.chunk().await {
                    Ok(Some(chunk)) => {
                        for message in events.push(&chunk) {
                            if let Some(answer) = shared.take(message, Some(own)) {
                                return answer;
                            }
                        }
                    }
                    Ok(None) => return Err(WireError::new(Trouble::Closed, "the server's answer stream ended before the answer")),
                    Err(error) => return Err(WireError::new(Trouble::Closed, format!("the server's answer stream broke: {error}"))),
                }
            }
        }
        let body = response.text().await.map_err(|error| WireError::new(Trouble::Transport, format!("the server's answer could not be read: {error}")))?;
        let value: Value = serde_json::from_str(&body).map_err(|_| WireError::new(Trouble::Transport, "the server's answer is not JSON"))?;
        shared.take(value, Some(own)).unwrap_or_else(|| Err(WireError::new(Trouble::Transport, "the server answered without a result for the request")))
    }
}

/// Server-sent events, read as they come: each event's `data` lines are one JSON-RPC message.
#[derive(Default)]
struct Events {
    buffer: Vec<u8>,
}

impl Events {
    /// The messages completed by `chunk`.
    fn push(&mut self, chunk: &[u8]) -> Vec<Value> {
        self.buffer.extend_from_slice(chunk);
        let mut messages = Vec::new();
        // An event ends at an empty line; lines end with LF, CRLF or CR.
        loop {
            let Some((end, skip)) = event_end(&self.buffer) else { break };
            let event: Vec<u8> = self.buffer.drain(..end + skip).take(end).collect();
            let text = String::from_utf8_lossy(&event);
            let mut data = String::new();
            for line in text.split(['\n', '\r']) {
                if let Some(rest) = line.strip_prefix("data:") {
                    if !data.is_empty() {
                        data.push('\n');
                    }
                    data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
                }
            }
            if !data.trim().is_empty()
                && let Ok(message) = serde_json::from_str::<Value>(&data)
            {
                messages.push(message);
            }
        }
        messages
    }
}

/// Where the first complete event of `buffer` ends, and how many bytes its closing empty line takes.
fn event_end(buffer: &[u8]) -> Option<(usize, usize)> {
    let mut best: Option<(usize, usize)> = None;
    for pattern in [&b"\r\n\r\n"[..], &b"\n\n"[..], &b"\r\r"[..]] {
        if let Some(at) = buffer.windows(pattern.len()).position(|window| window == pattern)
            && best.is_none_or(|(found, _)| at < found)
        {
            best = Some((at, pattern.len()));
        }
    }
    best
}
