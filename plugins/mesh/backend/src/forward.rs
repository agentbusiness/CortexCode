//! A member's running app, shown here (`docs/BUILDER-PLAN.md` 10.1; `cortex/preview/1`, a
//! standard change of 2026-11-30).
//!
//! **Serving side** ([`PreviewHandler`]): a member (or, for `site.forward`, this computer's share
//! gateway) opens one bidirectional stream per TCP connection. The stream starts with one `Req`:
//! `preview.forward {preview_id}`, allowed when the member may work here (`mesh.allow`) and the
//! person shared that preview with it (`preview:<id>`, any role: the switch "Let my mesh see this
//! app"); the port is the preview plugin's own (`preview.get`) and only `127.0.0.1:<port>` is
//! dialed. One `Res` answers; then the stream carries the connection's bytes both ways, copied as
//! they come (QUIC's flow control, nothing buffered whole). Each member's look at a preview is a
//! `(:Forward {side: served})` and two records in stream `mesh.forwards`.
//!
//! **Asking side** ([`Mesh::preview_open`]): a loopback HTTP proxy on one fixed port serves
//! `http://<project>-<port>.localhost:<fixed>/` per forwarded preview: a stable origin, so
//! sign-ins and pinned comments survive between sessions; browsers treat `*.localhost` as secure.
//! Each request's `Host` (and a WebSocket's `Origin`, and `Referer`) is rewritten to
//! `localhost:<the member's port>` so a dev server's own host checks pass; WebSocket upgrades are
//! carried for hot reload; a redirect to the member's own address is written back to ours. A
//! random token per forward, set as a cookie through a one-time path, keeps other programs on
//! this computer out. When the member's port number is free here, a raw forward listens on it as
//! well (for pages that name `localhost:<port>` themselves; no cookie there).

use crate::service::{Mesh, lock};
use crate::store::{FORWARDS_DAYS, FORWARDS_TOPIC, Write};
use cc_protocol::codec::{read_message, write_message};
use cc_protocol::contracts::mesh::{MemberPreview, PreviewOpen, PreviewOpenParams, PreviewsResult, alpns};
use cc_protocol::contracts::now_ms;
use cc_protocol::{Message, RpcError, codes};
use iroh::endpoint::{Connection, RecvStream, SendStream};
use iroh::protocol::{AcceptError, ProtocolHandler};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

/// The proxy's port on this computer (`[config] preview_port` replaces it): one fixed number, so
/// a forwarded app keeps its origin between sessions.
pub const PROXY_PORT: u16 = 41_380;
/// The cookie that carries a forward's token.
const COOKIE: &str = "cx_fwd";
/// The one-time path that sets it.
const ENTER: &str = "/__cx/enter";
/// A request or response head larger than this is refused.
const HEAD_MAX: usize = 64 * 1024;
/// How long opening a stream to the member may take.
const OPEN_STREAM: Duration = Duration::from_secs(8);

/// The forwards open here, by host label.
#[derive(Default)]
pub struct Forwards {
    open: std::sync::Mutex<HashMap<String, Arc<Fwd>>>,
    /// The proxy's port once it listens.
    proxy: std::sync::Mutex<Option<u16>>,
}

pub struct Fwd {
    pub member: String,
    pub preview_id: String,
    pub label: String,
    /// The member's port, for the `Host` its server expects.
    pub remote_port: u16,
    token: String,
    once: std::sync::Mutex<Option<String>>,
    pub key: String,
    pub opened_ms: u64,
    bytes: AtomicU64,
    connection: std::sync::Mutex<Option<Connection>>,
    stop: CancellationToken,
    tab_id: std::sync::Mutex<Option<String>>,
    raw_port: std::sync::Mutex<Option<u16>>,
}

/// A host label from a project's name: lowercase letters, digits and dashes.
fn slug(text: &str) -> String {
    let mut out: String = text.trim().to_ascii_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    while out.contains("--") {
        out = out.replace("--", "-");
    }
    let out = out.trim_matches('-').chars().take(40).collect::<String>();
    if out.is_empty() { "app".to_owned() } else { out }
}

fn refusal(error: RpcError) -> Message {
    Message::Res { id: 1, ok: false, result: None, error: Some(error) }
}

// --- serving ---------------------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct PreviewHandler(pub Arc<Mesh>);

/// One member's looks at this computer's previews over one connection: preview id -> (record key,
/// bytes so far).
type Served = Arc<std::sync::Mutex<HashMap<String, (String, Arc<AtomicU64>)>>>;

impl ProtocolHandler for PreviewHandler {
    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        let mesh = self.0.clone();
        let node = connection.remote_id().to_string();
        if !mesh.is_member(&node) {
            mesh.refresh_local();
        }
        let gateway = mesh.is_gateway(&node);
        if !mesh.is_member(&node) && !gateway {
            connection.close(1u32.into(), b"not a member");
            return Ok(());
        }
        let path = Mesh::path_of(&connection).0;
        let served: Served = Arc::default();
        while let Ok((send, recv)) = connection.accept_bi().await {
            let (mesh, node, served, path) = (mesh.clone(), node.clone(), served.clone(), path.clone());
            tokio::spawn(async move {
                if let Err(error) = serve_stream(&mesh, &node, gateway, &served, &path, send, recv).await {
                    tracing::debug!(%error, "a forwarded connection ended with an error");
                }
            });
        }
        // The member stopped looking: each preview it looked at is closed, with its bytes.
        let looked: Vec<(String, (String, Arc<AtomicU64>))> = lock(&served).drain().collect();
        for (preview_id, (key, bytes)) in looked {
            mesh.forward_closed(&key, &node, &preview_id, "served", &path, bytes.load(Ordering::Relaxed));
        }
        Ok(())
    }
}

async fn serve_stream(mesh: &Arc<Mesh>, node: &str, gateway: bool, served: &Served, path: &str, mut send: SendStream, mut recv: RecvStream) -> Result<(), String> {
    let first = read_message(&mut recv).await.map_err(|e| e.to_string())?;
    let Some(Message::Req { method, params, .. }) = first else { return Err("the stream did not start with a request".to_owned()) };
    let target = match method.as_str() {
        "preview.forward" if mesh.is_member(node) => {
            let preview_id = params.get("preview_id").and_then(Value::as_str).unwrap_or_default().to_owned();
            let port = mesh.preview_port_for(node, &preview_id).await;
            port.map(|port| (port, Some(preview_id)))
        }
        "site.forward" if gateway => {
            let site = params.get("site").and_then(Value::as_str).unwrap_or_default();
            mesh.site_port(site).map(|port| (port, None)).ok_or_else(|| RpcError::not_found(format!("{site} is not served from this computer any more")))
        }
        _ => Err(RpcError::new(codes::CONTRACT_VIOLATION, format!("`{method}` is not taken on a forward"))),
    };
    let (port, preview_id) = match target {
        Ok(target) => target,
        Err(error) => {
            let _ = write_message(&mut send, &refusal(error)).await;
            let _ = send.finish();
            return Ok(());
        }
    };
    let tcp = match TcpStream::connect(("127.0.0.1", port)).await {
        Ok(tcp) => tcp,
        Err(_) => {
            let error = RpcError::new(codes::UNAVAILABLE, "the app is not answering on that computer now; start it there and try again").retryable();
            let _ = write_message(&mut send, &refusal(error)).await;
            let _ = send.finish();
            return Ok(());
        }
    };
    write_message(&mut send, &Message::Res { id: 1, ok: true, result: Some(json!({ "port": port })), error: None }).await.map_err(|e| e.to_string())?;
    let counter = match &preview_id {
        Some(preview_id) => {
            let opened = {
                let mut looked = lock(served);
                match looked.get(preview_id) {
                    Some((_, bytes)) => (bytes.clone(), None),
                    None => {
                        let key = format!("served:{}:{}:{}", &node[..node.len().min(16)], preview_id, now_ms());
                        let bytes = Arc::new(AtomicU64::new(0));
                        looked.insert(preview_id.clone(), (key.clone(), bytes.clone()));
                        (bytes, Some(key))
                    }
                }
            };
            if let Some(key) = &opened.1 {
                mesh.forward_opened(key, node, preview_id, "served", path);
            }
            opened.0
        }
        None => Arc::new(AtomicU64::new(0)),
    };
    let moved = pipe(tcp, send, recv).await;
    counter.fetch_add(moved, Ordering::Relaxed);
    Ok(())
}

/// The bytes of one TCP connection and one stream, both ways until both ends close; how many
/// moved.
pub(crate) async fn pipe(tcp: TcpStream, mut send: SendStream, mut recv: RecvStream) -> u64 {
    let (mut read, mut write) = tcp.into_split();
    let up = async {
        let moved = tokio::io::copy(&mut recv, &mut write).await.unwrap_or(0);
        let _ = write.shutdown().await;
        moved
    };
    let down = async {
        let moved = tokio::io::copy(&mut read, &mut send).await.unwrap_or(0);
        let _ = send.finish();
        moved
    };
    let (up, down) = tokio::join!(up, down);
    up + down
}

impl Mesh {
    /// The port of a preview shared with this member, when it runs; a refusal in plain words.
    pub async fn preview_port_for(&self, node: &str, preview_id: &str) -> Result<u16, RpcError> {
        let refuse = |why: &str| RpcError::new(codes::CONTRACT_VIOLATION, why.to_owned());
        if !self.may_work(node) {
            return Err(refuse("this computer has switched yours off; ask the person there to turn it on in Settings > Mesh"));
        }
        if self.role_of(node, &format!("preview:{preview_id}")).is_none() {
            return Err(refuse("that app is not shared with your computer; ask the person there to share it with the mesh"));
        }
        let preview = self.preview_get(preview_id).await?;
        let status = preview.get("status").and_then(Value::as_str).unwrap_or_default();
        let port = preview.get("port").and_then(Value::as_u64).filter(|port| *port > 0 && *port <= u64::from(u16::MAX));
        match (status, port) {
            ("ready", Some(port)) => Ok(port as u16),
            ("starting", _) => Err(RpcError::new(codes::UNAVAILABLE, "the app is starting on that computer; try again in a moment").retryable()),
            _ => Err(RpcError::new(codes::UNAVAILABLE, "the app is not running on that computer now; start it there first")),
        }
    }

    /// A preview as the preview plugin holds it (an app without one shares no running apps).
    async fn preview_get(&self, preview_id: &str) -> Result<Value, RpcError> {
        let ctx = self.ctx()?;
        match ctx.call("preview.get", json!({ "preview_id": preview_id })).await {
            Ok(value) => Ok(value.get("preview").cloned().unwrap_or(Value::Null)),
            Err(error) if matches!(error.code.as_str(), codes::UNKNOWN_METHOD | codes::UNAVAILABLE) => Err(RpcError::new(codes::NOT_FOUND, "this computer shares no running apps")),
            Err(error) => Err(error),
        }
    }

    /// The previews this computer shares with a member, as it asks (`mesh.preview.shared`).
    pub async fn previews_shared_with(&self, node: &str) -> Vec<MemberPreview> {
        if !self.may_work(node) {
            return Vec::new();
        }
        let card = self.my_card().await;
        let mut out = Vec::new();
        for (scope, role) in self.scopes_for(node, "preview") {
            let Some((_, preview_id)) = cc_protocol::contracts::service::split_scope(&scope) else { continue };
            let Ok(preview) = self.preview_get(preview_id).await else { continue };
            let project_id = preview.get("project_id").and_then(Value::as_str).unwrap_or_default().to_owned();
            let project = card.projects.iter().find(|project| project.id == project_id).map(|project| project.name.clone()).unwrap_or_default();
            out.push(MemberPreview {
                member: self.me.hex(),
                computer: self.name(),
                preview_id: preview_id.to_owned(),
                project_id,
                project,
                name: preview.get("name").and_then(Value::as_str).unwrap_or_default().to_owned(),
                status: preview.get("status").and_then(Value::as_str).unwrap_or_default().to_owned(),
                role: role.as_str().to_owned(),
                path: String::new(),
                port: preview.get("port").and_then(Value::as_u64).unwrap_or(0) as u16,
                open: None,
            });
        }
        out
    }

    // --- asking --------------------------------------------------------------------------------

    /// The running apps members share with this computer (one member's, or every reachable one's).
    pub async fn preview_list(&self, member: &str) -> Result<PreviewsResult, RpcError> {
        let nodes: Vec<String> = if member.trim().is_empty() {
            self.connections().into_keys().filter(|node| !self.local_only(node)).collect()
        } else {
            vec![self.resolve_node(member).ok_or_else(|| RpcError::not_found("no such member"))?]
        };
        let asked = futures_util::future::join_all(nodes.iter().map(|node| async move {
            let answer = tokio::time::timeout(Duration::from_secs(5), self.call_member(node, "mesh.preview.shared", json!({}), None, CancellationToken::new())).await;
            (node.clone(), answer)
        }))
        .await;
        let open: Vec<Arc<Fwd>> = lock(&self.forwards.open).values().cloned().collect();
        let mut previews = Vec::new();
        for (node, answer) in asked {
            let Ok(Ok(value)) = answer else { continue };
            let listed: Vec<MemberPreview> = serde_json::from_value(value.get("previews").cloned().unwrap_or(Value::Null)).unwrap_or_default();
            let path = self.connection(&node).map(|connection| Self::path_of(&connection).0).unwrap_or_default();
            let name = self.member(&node).map(|member| member.name).unwrap_or_default();
            for mut preview in listed {
                preview.member = node.clone();
                preview.computer = name.clone();
                preview.path = path.clone();
                preview.open = open.iter().find(|fwd| fwd.member == node && fwd.preview_id == preview.preview_id).map(|fwd| self.open_of(fwd, None));
                previews.push(preview);
            }
        }
        Ok(PreviewsResult { previews })
    }

    fn proxy_port(&self) -> u16 {
        self.config.lock().unwrap_or_else(|p| p.into_inner()).preview_port.unwrap_or(PROXY_PORT)
    }

    fn open_of(&self, fwd: &Fwd, enter: Option<&str>) -> PreviewOpen {
        let port = lock(&self.forwards.proxy).unwrap_or_else(|| self.proxy_port());
        let url = format!("http://{}.localhost:{port}/", fwd.label);
        let enter_url = enter.map(|once| format!("http://{}.localhost:{port}{ENTER}?once={once}", fwd.label)).unwrap_or_default();
        let path = lock(&fwd.connection).as_ref().map(|connection| Self::path_of(connection).0).unwrap_or_default();
        PreviewOpen {
            url,
            enter_url,
            tab_id: lock(&fwd.tab_id).clone(),
            raw_url: lock(&fwd.raw_port).map(|port| format!("http://127.0.0.1:{port}/")),
            path,
            forward: fwd.key.clone(),
        }
    }

    /// A member's running app, reachable here: the proxy (started once), a forward with its
    /// token, the raw same-number forward when that port is free, an owned tab.
    pub async fn preview_open(self: &Arc<Self>, params: PreviewOpenParams) -> Result<PreviewOpen, RpcError> {
        let node = self.resolve_node(&params.member).ok_or_else(|| RpcError::not_found("no such member"))?;
        let name = self.member(&node).map(|member| member.name).unwrap_or_else(|| "The computer".to_owned());
        if self.connection(&node).is_none() {
            return Err(RpcError::new(codes::UNAVAILABLE, format!("{name} is not reachable now")).retryable());
        }
        let listed = self.preview_list(&node).await?.previews;
        let preview = listed
            .into_iter()
            .find(|preview| preview.preview_id == params.preview_id)
            .ok_or_else(|| RpcError::not_found(format!("{name} does not share that app with this computer (any more)")))?;
        if preview.port == 0 || preview.status != "ready" {
            return Err(RpcError::new(codes::UNAVAILABLE, format!("the app is not running on {name} now; it can be started there")).retryable());
        }
        self.start_proxy().await?;
        let label = format!("{}-{}", slug(if preview.project.is_empty() { &preview.project_id } else { &preview.project }), preview.port);
        let once = crate::shares::new_token()[..24].to_owned();
        let existing = lock(&self.forwards.open).get(&label).cloned();
        let fwd = match existing {
            Some(fwd) if fwd.member == node && fwd.preview_id == preview.preview_id => {
                *lock(&fwd.once) = Some(once.clone());
                fwd
            }
            other => {
                if let Some(old) = other {
                    self.close_forward(&old).await;
                }
                let fwd = Arc::new(Fwd {
                    member: node.clone(),
                    preview_id: preview.preview_id.clone(),
                    label: label.clone(),
                    remote_port: preview.port,
                    token: crate::shares::new_token(),
                    once: std::sync::Mutex::new(Some(once.clone())),
                    key: format!("opened:{}:{}:{}", &node[..node.len().min(16)], preview.preview_id, now_ms()),
                    opened_ms: now_ms(),
                    bytes: AtomicU64::new(0),
                    connection: std::sync::Mutex::new(None),
                    stop: CancellationToken::new(),
                    tab_id: std::sync::Mutex::new(None),
                    raw_port: std::sync::Mutex::new(None),
                });
                // Connected now, so the path is known and a refusal comes before the tab opens.
                fwd_stream(self, &fwd).await.map_err(|why| RpcError::new(codes::UNAVAILABLE, why).retryable())?;
                lock(&self.forwards.open).insert(label.clone(), fwd.clone());
                self.start_raw(&fwd).await;
                let path = lock(&fwd.connection).as_ref().map(|connection| Self::path_of(connection).0).unwrap_or_default();
                self.forward_opened(&fwd.key, &node, &fwd.preview_id, "opened", &path);
                fwd
            }
        };
        if !params.no_tab {
            let known = lock(&fwd.tab_id).clone();
            let enter_url = format!("http://{label}.localhost:{}{ENTER}?once={once}", lock(&self.forwards.proxy).unwrap_or_else(|| self.proxy_port()));
            let ctx = self.ctx()?;
            let tab = match known {
                Some(tab_id) => ctx.call("browser.navigate", json!({ "tab_id": tab_id, "url": enter_url })).await.map(|_| tab_id),
                None => ctx
                    .call("browser.open", json!({ "url": enter_url, "background": true, "owner": format!("preview:{node}/{}", fwd.preview_id) }))
                    .await
                    .map(|tab| tab.get("tab_id").and_then(Value::as_str).unwrap_or_default().to_owned()),
            };
            match tab {
                Ok(tab_id) if !tab_id.is_empty() => *lock(&fwd.tab_id) = Some(tab_id),
                Ok(_) => {}
                Err(error) => tracing::debug!(error = %error.message, "the forwarded app's tab did not open"),
            }
            self.notify("forwards");
            return Ok(self.open_of(&fwd, Some(&once)));
        }
        self.notify("forwards");
        Ok(self.open_of(&fwd, Some(&once)))
    }

    pub async fn preview_close(&self, params: PreviewOpenParams) -> Result<(), RpcError> {
        let node = self.resolve_node(&params.member).unwrap_or_else(|| params.member.clone());
        let found: Vec<Arc<Fwd>> = lock(&self.forwards.open).values().filter(|fwd| fwd.member == node && fwd.preview_id == params.preview_id).cloned().collect();
        if found.is_empty() {
            return Err(RpcError::not_found("that app is not open here"));
        }
        for fwd in found {
            self.close_forward(&fwd).await;
        }
        self.notify("forwards");
        Ok(())
    }

    /// Every forward to a member that went away is closed (its tab stays, showing the error).
    pub fn forwards_of_gone(self: &Arc<Self>, node: &str) {
        let gone: Vec<Arc<Fwd>> = lock(&self.forwards.open).values().filter(|fwd| fwd.member == node).cloned().collect();
        if gone.is_empty() {
            return;
        }
        let mesh = self.clone();
        tokio::spawn(async move {
            for fwd in gone {
                mesh.close_forward(&fwd).await;
            }
            mesh.notify("forwards");
        });
    }

    async fn close_forward(&self, fwd: &Fwd) {
        lock(&self.forwards.open).retain(|_, open| open.key != fwd.key);
        fwd.stop.cancel();
        if let Some(connection) = lock(&fwd.connection).take() {
            connection.close(0u32.into(), b"closed");
        }
        let tab = lock(&fwd.tab_id).take();
        if let (Some(tab_id), Some(ctx)) = (tab, self.ctx.get()) {
            let _ = ctx.call("browser.close", json!({ "tab_id": tab_id })).await;
        }
        self.forward_closed(&fwd.key, &fwd.member, &fwd.preview_id, "opened", "", fwd.bytes.load(Ordering::Relaxed));
    }

    // --- records -------------------------------------------------------------------------------

    pub fn forward_opened(&self, key: &str, member: &str, preview_id: &str, side: &str, path: &str) {
        let at = now_ms();
        let node = json!({ "label": "Forward", "key": key, "props": { "member": member, "preview_id": preview_id, "side": side, "path": path, "opened_ms": at, "bytes": 0 } });
        // The member's node exists for a member of the network's log (an app on this machine only
        // has none): the forward hangs off this machine either way.
        let edges = if self.in_log(member) { vec![json!({ "from": crate::store::node("Forward", key), "rel": "WITH", "to": crate::store::node("Member", member) })] } else { Vec::new() };
        self.write(Write::Put(vec![node], edges));
        self.write(Write::Append(FORWARDS_TOPIC, vec![json!({ "key": key, "member": member, "preview_id": preview_id, "side": side, "event": "opened", "path": path, "bytes": 0, "at_ms": at })], FORWARDS_DAYS));
    }

    pub fn forward_closed(&self, key: &str, member: &str, preview_id: &str, side: &str, path: &str, bytes: u64) {
        let at = now_ms();
        self.write(Write::Put(vec![json!({ "label": "Forward", "key": key, "props": { "closed_ms": at, "bytes": bytes } })], Vec::new()));
        self.write(Write::Retire(vec![crate::store::node("Forward", key)], "closed"));
        self.write(Write::Append(FORWARDS_TOPIC, vec![json!({ "key": key, "member": member, "preview_id": preview_id, "side": side, "event": "closed", "path": path, "bytes": bytes, "at_ms": at })], FORWARDS_DAYS));
    }

    // --- the proxy -------------------------------------------------------------------------------

    async fn start_proxy(self: &Arc<Self>) -> Result<(), RpcError> {
        if lock(&self.forwards.proxy).is_some() {
            return Ok(());
        }
        let port = self.proxy_port();
        let listener = TcpListener::bind(("127.0.0.1", port)).await.map_err(|error| {
            RpcError::new(codes::UNAVAILABLE, format!("another program holds port {port} on this computer ({error}); quit it, or set the mesh plugin's `preview_port`"))
        })?;
        *lock(&self.forwards.proxy) = Some(port);
        let mesh = self.clone();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let mesh = mesh.clone();
                tokio::spawn(async move { serve_client(mesh, tcp).await });
            }
            *lock(&mesh.forwards.proxy) = None;
        });
        Ok(())
    }

    /// The same port number as the member's, here, when it is free: raw, no cookie.
    async fn start_raw(self: &Arc<Self>, fwd: &Arc<Fwd>) {
        let Ok(listener) = TcpListener::bind(("127.0.0.1", fwd.remote_port)).await else { return };
        *lock(&fwd.raw_port) = Some(fwd.remote_port);
        let (mesh, fwd) = (self.clone(), fwd.clone());
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((tcp, _)) = accepted else { break };
                        let (mesh, fwd) = (mesh.clone(), fwd.clone());
                        tokio::spawn(async move {
                            let Ok((send, recv)) = fwd_stream(&mesh, &fwd).await else { return };
                            let moved = pipe(tcp, send, recv).await;
                            fwd.bytes.fetch_add(moved, Ordering::Relaxed);
                        });
                    }
                    _ = fwd.stop.cancelled() => break,
                }
            }
        });
    }
}

/// A stream to the member for one connection of a forward, past its `preview.forward` answer.
async fn fwd_stream(mesh: &Arc<Mesh>, fwd: &Fwd) -> Result<(SendStream, RecvStream), String> {
    let current = lock(&fwd.connection).clone().filter(|connection| connection.close_reason().is_none());
    let connection = match current {
        Some(connection) => connection,
        None => {
            let connection = mesh.dial_alpn(&fwd.member, alpns::PREVIEW).await.map_err(|error| error.message)?;
            *lock(&fwd.connection) = Some(connection.clone());
            connection
        }
    };
    let opened = tokio::time::timeout(OPEN_STREAM, connection.open_bi()).await.map_err(|_| "the other computer did not take the connection in time".to_owned())?;
    let (mut send, mut recv) = opened.map_err(|error| format!("the other computer closed the forward: {error}"))?;
    write_message(&mut send, &Message::Req { id: 1, method: "preview.forward".to_owned(), params: json!({ "preview_id": fwd.preview_id }) }).await.map_err(|e| e.to_string())?;
    match read_message(&mut recv).await {
        Ok(Some(Message::Res { ok: true, .. })) => Ok((send, recv)),
        Ok(Some(Message::Res { error, .. })) => Err(error.map(|error| error.message).unwrap_or_else(|| "the other computer refused".to_owned())),
        _ => Err("the other computer closed the forward".to_owned()),
    }
}

// --- HTTP, as little as the proxy needs ----------------------------------------------------------

/// A head (up to and with its blank line) and what came after it.
async fn read_head<R: AsyncRead + Unpin>(reader: &mut R) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut buffer = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            let rest = buffer.split_off(end + 4);
            return Some((buffer, rest));
        }
        if buffer.len() > HEAD_MAX {
            return None;
        }
        let read = reader.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
}

struct Head {
    /// The request or status line.
    first: String,
    headers: Vec<(String, String)>,
}

impl Head {
    fn parse(bytes: &[u8]) -> Option<Head> {
        let text = std::str::from_utf8(bytes).ok()?;
        let mut lines = text.split("\r\n");
        let first = lines.next()?.to_owned();
        let headers = lines.filter(|line| !line.is_empty()).filter_map(|line| line.split_once(':')).map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned())).collect();
        Some(Head { first, headers })
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(known, _)| known.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }

    fn set(&mut self, name: &str, value: String) {
        self.headers.retain(|(known, _)| !known.eq_ignore_ascii_case(name));
        self.headers.push((name.to_owned(), value));
    }

    fn remove(&mut self, name: &str) {
        self.headers.retain(|(known, _)| !known.eq_ignore_ascii_case(name));
    }

    fn bytes(&self) -> Vec<u8> {
        let mut out = String::with_capacity(512);
        out.push_str(&self.first);
        out.push_str("\r\n");
        for (name, value) in &self.headers {
            out.push_str(name);
            out.push_str(": ");
            out.push_str(value);
            out.push_str("\r\n");
        }
        out.push_str("\r\n");
        out.into_bytes()
    }

    fn target(&self) -> &str {
        self.first.split(' ').nth(1).unwrap_or("/")
    }
}

async fn respond(tcp: &mut TcpStream, status: &str, headers: &[(&str, String)], body: &str) {
    let mut out = format!("HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n", body.len());
    for (name, value) in headers {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    out.push_str("\r\n");
    out.push_str(body);
    let _ = tcp.write_all(out.as_bytes()).await;
    let _ = tcp.shutdown().await;
}

fn query_value<'a>(target: &'a str, name: &str) -> Option<&'a str> {
    let query = target.split_once('?')?.1;
    query.split('&').filter_map(|pair| pair.split_once('=')).find(|(key, _)| *key == name).map(|(_, value)| value)
}

fn cookie_value<'a>(cookies: &'a str, name: &str) -> Option<&'a str> {
    cookies.split(';').map(str::trim).filter_map(|pair| pair.split_once('=')).find(|(key, _)| *key == name).map(|(_, value)| value)
}

/// One browser connection through the proxy: one request (its upstream answer closes it), or a
/// WebSocket for as long as it lives.
async fn serve_client(mesh: Arc<Mesh>, mut tcp: TcpStream) {
    let Some((head_bytes, rest)) = read_head(&mut tcp).await else { return };
    let Some(mut head) = Head::parse(&head_bytes) else { return };
    let host = head.get("host").unwrap_or_default().to_owned();
    let label = host.split(':').next().unwrap_or_default().strip_suffix(".localhost").unwrap_or_default().to_owned();
    let found = lock(&mesh.forwards.open).get(&label).cloned();
    let Some(fwd) = found else {
        respond(&mut tcp, "404 Not Found", &[], "No app of another computer is open at this address. Open it again from the Design view.").await;
        return;
    };
    let target = head.target().to_owned();
    if target == ENTER || target.starts_with(&format!("{ENTER}?")) {
        let given = query_value(&target, "once").unwrap_or_default();
        let fits = {
            let mut once = lock(&fwd.once);
            let fits = once.as_deref().is_some_and(|expected| !given.is_empty() && expected == given);
            if fits {
                *once = None;
            }
            fits
        };
        if !fits {
            respond(&mut tcp, "403 Forbidden", &[], "This link was used already. Open the app again from the Design view.").await;
            return;
        }
        let cookie = format!("{COOKIE}={}; Path=/; HttpOnly; SameSite=Lax", fwd.token);
        respond(&mut tcp, "302 Found", &[("Set-Cookie", cookie), ("Location", "/".to_owned())], "").await;
        return;
    }
    let cookies = head.get("cookie").unwrap_or_default().to_owned();
    if cookie_value(&cookies, COOKIE) != Some(fwd.token.as_str()) {
        respond(&mut tcp, "403 Forbidden", &[], "This address is open only to the window that opened it. Open the app again from the Design view.").await;
        return;
    }
    // The member's dev server sees itself asked at its own address.
    let ours = format!("http://{host}");
    let theirs = format!("localhost:{}", fwd.remote_port);
    head.set("Host", theirs.clone());
    if head.get("origin").is_some() {
        head.set("Origin", format!("http://{theirs}"));
    }
    if let Some(referer) = head.get("referer").map(str::to_owned) {
        head.set("Referer", referer.replacen(&ours, &format!("http://{theirs}"), 1));
    }
    let kept: Vec<&str> = cookies.split(';').map(str::trim).filter(|pair| !pair.is_empty() && !pair.starts_with(&format!("{COOKIE}="))).collect();
    if kept.is_empty() {
        head.remove("Cookie");
    } else {
        head.set("Cookie", kept.join("; "));
    }
    let upgrade = head.get("upgrade").is_some();
    if !upgrade {
        // One request per connection upstream: each answer ends its connection, so no second
        // request passes unrewritten.
        head.set("Connection", "close".to_owned());
        head.remove("Keep-Alive");
    }
    let (mut send, mut recv) = match fwd_stream(&mesh, &fwd).await {
        Ok(stream) => stream,
        Err(why) => {
            respond(&mut tcp, "502 Bad Gateway", &[], &format!("The other computer's app did not answer: {why}")).await;
            return;
        }
    };
    if send.write_all(&head.bytes()).await.is_err() || send.write_all(&rest).await.is_err() {
        return;
    }
    let (mut read, mut write) = tcp.into_split();
    let moved = AtomicU64::new((head_bytes.len() + rest.len()) as u64);
    if upgrade {
        let up = async {
            let n = tokio::io::copy(&mut read, &mut send).await.unwrap_or(0);
            let _ = send.finish();
            n
        };
        let down = async {
            let n = tokio::io::copy(&mut recv, &mut write).await.unwrap_or(0);
            let _ = write.shutdown().await;
            n
        };
        let (up, down) = tokio::join!(up, down);
        moved.fetch_add(up + down, Ordering::Relaxed);
    } else {
        let up = async {
            let n = tokio::io::copy(&mut read, &mut send).await.unwrap_or(0);
            let _ = send.finish();
            n
        };
        let down = async {
            let Some((response, body)) = read_head(&mut recv).await else { return 0 };
            let response = match Head::parse(&response) {
                Some(mut parsed) => {
                    // A redirect to the member's own address comes back to ours.
                    if let Some(location) = parsed.get("location").map(str::to_owned) {
                        let rewritten = location.replacen(&format!("http://{theirs}"), &ours, 1).replacen(&format!("http://127.0.0.1:{}", fwd.remote_port), &ours, 1);
                        parsed.set("Location", rewritten);
                    }
                    parsed.bytes()
                }
                None => response,
            };
            if write.write_all(&response).await.is_err() || write.write_all(&body).await.is_err() {
                return 0;
            }
            let n = tokio::io::copy(&mut recv, &mut write).await.unwrap_or(0);
            let _ = write.shutdown().await;
            n + (response.len() + body.len()) as u64
        };
        // The answer decides: once it is through, the browser's side is closed too.
        tokio::pin!(up);
        let down_moved = tokio::select! {
            n = down => n,
            _ = &mut up => 0,
        };
        moved.fetch_add(down_moved, Ordering::Relaxed);
    }
    fwd.bytes.fetch_add(moved.load(Ordering::Relaxed), Ordering::Relaxed);
}
