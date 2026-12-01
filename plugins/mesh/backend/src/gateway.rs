//! This computer's side of the share gateway (`gateway/` at the repository root,
//! `docs/BUILDER-PLAN.md` 8.5 and 10.3; `cortex/gateway/1`, a standard change of 2026-11-30).
//!
//! The gateway is a server program with a wildcard certificate for `*.<its domain>`. It is not a
//! member of anyone's network (it serves many people's): this computer dials it by its key (the
//! plugin's `[config] gateway`), and every call on that connection is this computer's, proven by
//! its key. Over the connection this computer puts sites (`static` files kept there by content,
//! so they stay up while it sleeps; or `forward`, a port here the gateway reaches back over the
//! same connection) and the hashes of guest links. The gateway opens streams back on the same
//! connection for what only this computer can answer: a guest's page file (`guest.page`), a
//! guest's comment (`guest.call`), a guest's pointer (`guest.presence`), and a request to a
//! forwarded site (`site.forward`, then the TCP bytes).
//!
//! Calls to the gateway: `gateway.hello {}` -> `{domain, node}`; `gateway.site.have {hashes}` ->
//! `{missing}`; `gateway.blob.put {hash, bytes}` and the bytes -> `{}`; `gateway.site.put {site,
//! mode, files?, access}` -> `{url}`; `gateway.site.delete {site}`; `gateway.guest.put {key,
//! until_ms}` -> `{domain}`; `gateway.guest.delete {key}`.

use crate::service::{Mesh, lock};
use crate::store::Write;
use cc_protocol::codec::{read_message, write_message};
use cc_protocol::contracts::mesh::{SiteParams, SitePublishParams, SiteResult, alpns};
use cc_protocol::contracts::now_ms;
use cc_protocol::{Message, RpcError, codes};
use iroh::endpoint::{Connection, RecvStream, SendStream};
use iroh::{EndpointAddr, EndpointId};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncReadExt;

const DIAL_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Default)]
pub struct Gateway {
    connection: std::sync::Mutex<Option<Connection>>,
    domain: std::sync::Mutex<String>,
    /// Sites this computer serves through the gateway by forward: site -> port here.
    forwards: std::sync::Mutex<HashMap<String, u16>>,
    /// Every site put on the gateway from here: site -> mode.
    sites: std::sync::Mutex<HashMap<String, String>>,
}

fn unavailable(why: impl Into<String>) -> RpcError {
    RpcError::new(codes::UNAVAILABLE, why).retryable()
}

/// A call the gateway ended without an answer: with the reason it closed the connection, when
/// it gave one.
fn closed(connection: &Connection, what: &str) -> RpcError {
    match connection.close_reason() {
        Some(reason) => unavailable(format!("{what}: {reason}")),
        None => unavailable(what),
    }
}

/// What a browser is told a file is.
fn content_type(path: &str) -> &'static str {
    match Path::new(path).extension().map(|ext| ext.to_string_lossy().to_ascii_lowercase()).as_deref() {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("json" | "map") => "application/json",
        Some("webmanifest") => "application/manifest+json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("avif") => "image/avif",
        Some("gif") => "image/gif",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        Some("txt") => "text/plain; charset=utf-8",
        Some("xml") => "application/xml",
        Some("wasm") => "application/wasm",
        Some("pdf") => "application/pdf",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        _ => "application/octet-stream",
    }
}

/// Every file under a folder (no `.git`), with its path relative to it in `/` form.
fn walk(root: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_name() == ".git" {
                continue;
            }
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(relative) = path.strip_prefix(root) {
                let relative = relative.components().map(|part| part.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
                out.push((relative, path));
            }
        }
    }
    out.sort();
    out
}

fn hash_file(path: &Path) -> Result<(String, u64), String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut chunk = vec![0u8; 256 * 1024];
    let mut bytes = 0u64;
    loop {
        let read = file.read(&mut chunk).map_err(|e| e.to_string())?;
        if read == 0 {
            break;
        }
        bytes += read as u64;
        hasher.update(&chunk[..read]);
    }
    Ok((hex::encode(hasher.finalize()), bytes))
}

impl Mesh {
    /// The configured gateway's node id (empty: none set up).
    fn gateway_node(&self) -> String {
        self.config.lock().unwrap_or_else(|p| p.into_inner()).gateway.trim().to_owned()
    }

    /// Whether a connection comes from this computer's gateway.
    pub fn is_gateway(&self, node: &str) -> bool {
        let gateway = self.gateway_node();
        !gateway.is_empty() && gateway == node
    }

    /// The connection to the gateway, dialed when there is none (its streams back are served).
    async fn gateway_connection(self: &Arc<Self>, given: &str) -> Result<Connection, RpcError> {
        let configured = self.gateway_node();
        let node = if given.trim().is_empty() { configured.clone() } else { given.trim().to_owned() };
        if node.is_empty() {
            return Err(RpcError::new(codes::UNAVAILABLE, "no share gateway is set up for this app yet; publish to your own server instead, or set the mesh plugin's `gateway`"));
        }
        if node != configured {
            return Err(RpcError::invalid_params("only the gateway in the mesh plugin's configuration is used"));
        }
        if let Some(connection) = lock(&self.gateway.connection).clone().filter(|connection| connection.close_reason().is_none()) {
            return Ok(connection);
        }
        let endpoint = self.endpoint.get().ok_or_else(|| unavailable("the mesh is not started"))?;
        let id: EndpointId = node.parse().map_err(|_| RpcError::invalid_params("the gateway's key in the configuration is not readable"))?;
        let addr = {
            let config = self.config.lock().unwrap_or_else(|p| p.into_inner());
            if config.gateway_addr.trim().is_empty() { EndpointAddr::new(id) } else { crate::net::decode_ticket(&config.gateway_addr).unwrap_or_else(|_| EndpointAddr::new(id)) }
        };
        let connection = tokio::time::timeout(DIAL_TIMEOUT, endpoint.connect(addr, alpns::GATEWAY))
            .await
            .map_err(|_| unavailable("the share gateway does not answer now; try again in a minute"))?
            .map_err(|e| unavailable(format!("the share gateway does not answer now ({e}); try again in a minute")))?;
        *lock(&self.gateway.connection) = Some(connection.clone());
        let mesh = self.clone();
        let served = connection.clone();
        tokio::spawn(async move { mesh.serve_gateway(served).await });
        match self.gateway_call_on(&connection, "gateway.hello", json!({})).await {
            Ok(hello) => *lock(&self.gateway.domain) = hello.get("domain").and_then(Value::as_str).unwrap_or_default().to_owned(),
            // The gateway refuses this computer (not in its `allow`): its reason is the answer.
            Err(error) if error.code == codes::CONTRACT_VIOLATION => return Err(error),
            Err(_) => {}
        }
        Ok(connection)
    }

    async fn gateway_call_on(&self, connection: &Connection, method: &str, params: Value) -> Result<Value, RpcError> {
        let (mut send, mut recv) = tokio::time::timeout(Duration::from_secs(8), connection.open_bi()).await.map_err(|_| unavailable("the share gateway did not take the call in time"))?.map_err(|e| unavailable(e.to_string()))?;
        write_message(&mut send, &Message::Req { id: 1, method: method.to_owned(), params }).await.map_err(|e| unavailable(e.to_string()))?;
        let _ = send.finish();
        loop {
            match read_message(&mut recv).await {
                Ok(Some(Message::Res { ok: true, result, .. })) => return Ok(result.unwrap_or(Value::Null)),
                Ok(Some(Message::Res { error, .. })) => return Err(error.unwrap_or_else(|| RpcError::internal("the share gateway refused"))),
                Ok(Some(_)) => {}
                _ => return Err(closed(connection, "the share gateway closed the call")),
            }
        }
    }

    async fn gateway_call(self: &Arc<Self>, method: &str, params: Value) -> Result<Value, RpcError> {
        let connection = self.gateway_connection("").await?;
        self.gateway_call_on(&connection, method, params).await
    }

    /// A guest link's hash at the gateway; the gateway's domain for the link.
    pub async fn gateway_guest_put(self: &Arc<Self>, key: &str, until_ms: u64) -> Result<String, RpcError> {
        let answer = self.gateway_call("gateway.guest.put", json!({ "key": key, "until_ms": until_ms })).await?;
        let domain = answer.get("domain").and_then(Value::as_str).map(str::to_owned).unwrap_or_else(|| lock(&self.gateway.domain).clone());
        if domain.is_empty() {
            return Err(unavailable("the share gateway did not say its address; try again in a minute"));
        }
        Ok(domain)
    }

    pub async fn gateway_guest_delete(self: &Arc<Self>, key: &str) {
        if let Err(error) = self.gateway_call("gateway.guest.delete", json!({ "key": key })).await {
            tracing::debug!(error = %error.message, "the gateway was not told a guest link was revoked (this computer refuses it anyway)");
        }
    }

    /// The sites recorded here, at start.
    pub fn sites_loaded(&self, sites: Vec<(String, String, String, u16)>) {
        let mut forwards = lock(&self.gateway.forwards);
        let mut all = lock(&self.gateway.sites);
        for (site, _gateway, mode, port) in sites {
            if mode == "forward" && port > 0 {
                forwards.insert(site.clone(), port);
            }
            all.insert(site, mode);
        }
    }

    /// The port a forwarded site answers on here.
    pub fn site_port(&self, site: &str) -> Option<u16> {
        lock(&self.gateway.forwards).get(site).copied()
    }

    /// Kept connected while the gateway needs to reach back: a forwarded site, or a guest link
    /// that still works (called every 15 s).
    pub async fn keep_gateway(self: &Arc<Self>) {
        let needed = !lock(&self.gateway.forwards).is_empty() || !self.guest_list("").is_empty();
        if needed && !self.gateway_node().is_empty() && let Err(error) = self.gateway_connection("").await {
            tracing::debug!(error = %error.message, "the share gateway is not reachable now");
        }
    }

    pub async fn site_publish(self: &Arc<Self>, params: SitePublishParams) -> Result<SiteResult, RpcError> {
        let site = params.site.trim().to_ascii_lowercase();
        let valid = !site.is_empty() && site.len() <= 50 && !site.starts_with("g-") && site.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') && !site.starts_with('-') && !site.ends_with('-');
        if !valid {
            return Err(RpcError::invalid_params("a site's name is lowercase letters, digits and dashes (at most 50), not starting with g-"));
        }
        self.gateway_connection(&params.gateway).await?;
        let access = serde_json::to_value(&params.access).unwrap_or(Value::Null);
        let (mode, port, kept, sent, answer) = match (&params.dir, params.port) {
            (Some(dir), None) => {
                let root = PathBuf::from(dir);
                if !root.is_dir() {
                    return Err(RpcError::invalid_params(format!("{dir} is not a folder on this computer")));
                }
                let listed = {
                    let root = root.clone();
                    tokio::task::spawn_blocking(move || -> Result<Vec<(String, PathBuf, String, u64)>, String> {
                        walk(&root).into_iter().map(|(relative, path)| hash_file(&path).map(|(hash, bytes)| (relative, path, hash, bytes))).collect()
                    })
                    .await
                    .map_err(|e| RpcError::internal(e.to_string()))?
                    .map_err(RpcError::internal)?
                };
                if listed.is_empty() {
                    return Err(RpcError::invalid_params(format!("{dir} holds no files; build the site first")));
                }
                let hashes: Vec<&String> = listed.iter().map(|(_, _, hash, _)| hash).collect();
                let answer = self.gateway_call("gateway.site.have", json!({ "hashes": hashes })).await?;
                let missing: std::collections::HashSet<String> = serde_json::from_value(answer.get("missing").cloned().unwrap_or(Value::Null)).unwrap_or_default();
                let mut sent = 0u32;
                let mut done = std::collections::HashSet::new();
                for (_, path, hash, bytes) in &listed {
                    if missing.contains(hash) && done.insert(hash.clone()) {
                        self.blob_put(path, hash, *bytes).await?;
                        sent += 1;
                    }
                }
                let files: Vec<Value> = listed.iter().map(|(relative, _, hash, bytes)| json!({ "path": relative, "hash": hash, "bytes": bytes, "content_type": content_type(relative) })).collect();
                let kept = (listed.len() as u32).saturating_sub(sent);
                let answer = self.gateway_call("gateway.site.put", json!({ "site": site, "mode": "static", "files": files, "access": access })).await?;
                ("static", 0u16, kept, sent, answer)
            }
            (None, Some(port)) => {
                if tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_err() {
                    return Err(RpcError::invalid_params(format!("nothing answers on port {port} here; start the app first")));
                }
                lock(&self.gateway.forwards).insert(site.clone(), port);
                let answer = self.gateway_call("gateway.site.put", json!({ "site": site, "mode": "forward", "access": access })).await;
                let answer = match answer {
                    Ok(answer) => answer,
                    Err(error) => {
                        lock(&self.gateway.forwards).remove(&site);
                        return Err(error);
                    }
                };
                ("forward", port, 0, 0, answer)
            }
            _ => return Err(RpcError::invalid_params("give the built site's folder (`dir`) or the port it answers on (`port`), one of them")),
        };
        lock(&self.gateway.sites).insert(site.clone(), mode.to_owned());
        let node = json!({ "label": "Site", "key": site, "props": { "gateway": self.gateway_node(), "mode": mode, "port": if port > 0 { json!(port) } else { Value::Null }, "published_ms": now_ms() } });
        self.write(Write::Put(vec![node], Vec::new()));
        let url = answer.get("url").and_then(Value::as_str).map(str::to_owned).unwrap_or_else(|| format!("https://{site}.{}/", lock(&self.gateway.domain)));
        Ok(SiteResult { url, kept, sent })
    }

    pub async fn site_unpublish(self: &Arc<Self>, params: SiteParams) -> Result<(), RpcError> {
        let site = params.site.trim().to_ascii_lowercase();
        self.gateway_connection(&params.gateway).await?;
        self.gateway_call("gateway.site.delete", json!({ "site": site })).await?;
        lock(&self.gateway.forwards).remove(&site);
        lock(&self.gateway.sites).remove(&site);
        self.write(Write::Retire(vec![crate::store::node("Site", &site)], "unpublished"));
        Ok(())
    }

    /// One file to the gateway's store, as a stream.
    async fn blob_put(self: &Arc<Self>, path: &Path, hash: &str, bytes: u64) -> Result<(), RpcError> {
        let connection = self.gateway_connection("").await?;
        let (mut send, mut recv) = connection.open_bi().await.map_err(|e| unavailable(e.to_string()))?;
        write_message(&mut send, &Message::Req { id: 1, method: "gateway.blob.put".to_owned(), params: json!({ "hash": hash, "bytes": bytes }) }).await.map_err(|e| unavailable(e.to_string()))?;
        let mut file = tokio::fs::File::open(path).await.map_err(|e| RpcError::internal(format!("{}: {e}", path.display())))?;
        let mut chunk = vec![0u8; 256 * 1024];
        loop {
            let read = file.read(&mut chunk).await.map_err(|e| RpcError::internal(e.to_string()))?;
            if read == 0 {
                break;
            }
            if let Err(error) = send.write_all(&chunk[..read]).await {
                // The gateway stops a file it refuses and says why: its answer, when it gave one.
                return match read_message(&mut recv).await {
                    Ok(Some(Message::Res { ok: false, error: Some(refused), .. })) => Err(refused),
                    _ => Err(closed(&connection, &format!("the share gateway stopped taking the site: {error}"))),
                };
            }
        }
        let _ = send.finish();
        match read_message(&mut recv).await {
            Ok(Some(Message::Res { ok: true, .. })) => Ok(()),
            Ok(Some(Message::Res { error, .. })) => Err(error.unwrap_or_else(|| RpcError::internal("the share gateway refused a file"))),
            _ => Err(closed(&connection, "the share gateway closed the stream")),
        }
    }

    /// What the gateway asks of this computer on its connection.
    async fn serve_gateway(self: Arc<Self>, connection: Connection) {
        while let Ok((send, recv)) = connection.accept_bi().await {
            let mesh = self.clone();
            tokio::spawn(async move {
                if let Err(error) = mesh.serve_gateway_stream(send, recv).await {
                    tracing::debug!(%error, "a gateway request ended with an error");
                }
            });
        }
        let mut current = lock(&self.gateway.connection);
        if current.as_ref().is_some_and(|known| known.stable_id() == connection.stable_id()) {
            *current = None;
        }
    }

    async fn serve_gateway_stream(&self, mut send: SendStream, mut recv: RecvStream) -> Result<(), String> {
        let first = read_message(&mut recv).await.map_err(|e| e.to_string())?;
        let Some(Message::Req { id, method, params }) = first else { return Err("the stream did not start with a request".to_owned()) };
        let text = |name: &str| params.get(name).and_then(Value::as_str).unwrap_or_default().to_owned();
        let outcome: Result<Value, RpcError> = match method.as_str() {
            "guest.page" => self.guest_page(&text("key"), &text("path")).await,
            "guest.call" => self.guest_call(&text("key"), &text("method"), params.get("params").cloned().unwrap_or(Value::Null)).await,
            "guest.presence" => {
                let key = text("key");
                match self.guest(&key) {
                    // A pointer on the one thing the link shows.
                    Some(guest) => {
                        let name = text("name");
                        let name = if name.trim().is_empty() { "Guest".to_owned() } else { name.chars().take(40).collect() };
                        self.presence_publish(&guest.scope, &format!("guest:{}", &key[..key.len().min(12)]), &name, params.get("data").cloned().unwrap_or(Value::Null));
                        Ok(json!({}))
                    }
                    _ => Err(RpcError::new(codes::CONTRACT_VIOLATION, "this link does not work any more")),
                }
            }
            "site.forward" => {
                let site = text("site");
                let Some(port) = self.site_port(&site) else {
                    let message = Message::Res { id, ok: false, result: None, error: Some(RpcError::not_found(format!("{site} is not served from this computer any more"))) };
                    return write_message(&mut send, &message).await.map_err(|e| e.to_string());
                };
                let Ok(tcp) = tokio::net::TcpStream::connect(("127.0.0.1", port)).await else {
                    let message = Message::Res { id, ok: false, result: None, error: Some(unavailable("the site's app is not running on its computer now")) };
                    return write_message(&mut send, &message).await.map_err(|e| e.to_string());
                };
                write_message(&mut send, &Message::Res { id, ok: true, result: Some(json!({})), error: None }).await.map_err(|e| e.to_string())?;
                crate::forward::pipe(tcp, send, recv).await;
                return Ok(());
            }
            other => Err(RpcError::unknown_method(other)),
        };
        let message = match outcome {
            Ok(result) => Message::Res { id, ok: true, result: Some(result), error: None },
            Err(error) => Message::Res { id, ok: false, result: None, error: Some(error) },
        };
        write_message(&mut send, &message).await.map_err(|e| e.to_string())?;
        let _ = send.finish();
        Ok(())
    }
}
