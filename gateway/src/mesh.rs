//! The gateway on the mesh (`cortex/gateway/1`): a computer dials it by its key, and every call on
//! that connection is that computer's (iroh proves the key). The gateway answers the computer's
//! calls (`gateway.hello`, `gateway.site.have`, `gateway.blob.put`, `gateway.site.put`,
//! `gateway.site.delete`, `gateway.guest.put`, `gateway.guest.delete`) and keeps the connection to
//! open streams back on it: a guest's page and calls, a forwarded site's requests. The gateway is
//! not a member of anyone's network; a computer that sleeps leaves its static sites served here.
//! A computer not in `allow` is kept connected and each of its calls is refused with the reason
//! (its app shows it); a file it sends past a quota is stopped with an answer saying why.

use crate::config::Config;
use crate::store::{Guest, Site, SiteFile, Store, valid_hash};
use cc_protocol::codec::{read_message, write_message};
use cc_protocol::contracts::mesh::{SiteAccess, alpns};
use cc_protocol::contracts::now_ms;
use cc_protocol::{Message, RpcError, codes};
use iroh::endpoint::{Connection, RecvStream, SendStream};
use iroh::protocol::{AcceptError, ProtocolHandler, Router};
use iroh::{Endpoint, SecretKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncWriteExt;

/// The relay when the configuration names none (the apps' built-in one).
const BUILT_IN_RELAY: &str = "https://relay.athlera.ai";

pub struct Gateway {
    pub config: Config,
    pub store: Store,
    pub endpoint: Endpoint,
    owners: Mutex<HashMap<String, Connection>>,
}

impl std::fmt::Debug for Gateway {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Gateway").field("domain", &self.config.domain).finish()
    }
}

/// The gateway's key: made once, kept in `<data_dir>/node.key` (hex, readable by its user only).
fn load_key(data_dir: &Path) -> Result<SecretKey, String> {
    let file = data_dir.join("node.key");
    if let Ok(text) = std::fs::read_to_string(&file) {
        let bytes = hex::decode(text.trim()).map_err(|_| format!("{} is not readable", file.display()))?;
        let bytes: [u8; 32] = bytes.try_into().map_err(|_| format!("{} is not a key", file.display()))?;
        return Ok(SecretKey::from_bytes(&bytes));
    }
    let key = SecretKey::generate();
    crate::store::write_private(&file, hex::encode(key.to_bytes()).as_bytes()).map_err(|e| format!("cannot write {}: {e}", file.display()))?;
    Ok(key)
}

/// An invitation's ticket of an address (as the apps read `gateway_addr`): base32 of its JSON.
fn ticket(addr: &iroh::EndpointAddr) -> String {
    data_encoding::BASE32_NOPAD.encode(&serde_json::to_vec(addr).unwrap_or_default()).to_lowercase()
}

fn answer(id: u64, outcome: Result<Value, RpcError>) -> Message {
    match outcome {
        Ok(result) => Message::Res { id, ok: true, result: Some(result), error: None },
        Err(error) => Message::Res { id, ok: false, result: None, error: Some(error) },
    }
}

fn refuse(why: impl Into<String>) -> RpcError {
    RpcError::new(codes::CONTRACT_VIOLATION, why)
}

impl Gateway {
    pub async fn start(config: Config, store: Store) -> Result<(Arc<Gateway>, Router), String> {
        std::fs::create_dir_all(&config.data_dir).map_err(|e| format!("cannot create {}: {e}", config.data_dir.display()))?;
        let key = load_key(&config.data_dir)?;
        let mut relays: Vec<iroh::RelayUrl> = config.relays.iter().filter_map(|url| url.parse().ok()).collect();
        if relays.is_empty() {
            relays.extend(BUILT_IN_RELAY.parse::<iroh::RelayUrl>().ok());
        }
        // `Minimal`, not iroh's `N0` preset: that one publishes the gateway's address to n0's
        // public directory and looks computers up there. The gateway only takes connections, and
        // the apps reach it by its key through the relays here.
        let endpoint = Endpoint::builder(iroh::endpoint::presets::Minimal)
            .secret_key(key)
            .alpns(vec![alpns::GATEWAY.to_vec()])
            .relay_mode(iroh::RelayMode::custom(relays))
            .bind()
            .await
            .map_err(|e| format!("cannot bind the mesh endpoint: {e}"))?;
        let gateway = Arc::new(Gateway { config, store, endpoint: endpoint.clone(), owners: Mutex::new(HashMap::new()) });
        let router = Router::builder(endpoint.clone()).accept(alpns::GATEWAY, Handler(gateway.clone())).spawn();
        tracing::info!(key = %endpoint.id(), "the gateway's key: the apps' mesh plugin `gateway`");
        // Its address, once the relay is known, for the apps' `gateway_addr`.
        let shown = endpoint.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(5)).await;
            tracing::info!(ticket = %ticket(&shown.addr()), "the gateway's address: the apps' mesh plugin `gateway_addr` (optional)");
        });
        Ok((gateway, router))
    }

    fn owners(&self) -> std::sync::MutexGuard<'_, HashMap<String, Connection>> {
        self.owners.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A computer's connection, while it is online.
    pub fn owner(&self, node: &str) -> Option<Connection> {
        self.owners().get(node).cloned().filter(|connection| connection.close_reason().is_none())
    }

    /// A stream back to a computer, its request written and its answer's `Res` read: the stream
    /// for what follows (a forwarded site's bytes), or the answer.
    pub async fn ask(&self, node: &str, method: &str, params: Value) -> Result<(Value, SendStream, RecvStream), RpcError> {
        let connection = self.owner(node).ok_or_else(|| RpcError::new(codes::UNAVAILABLE, "The computer that shares this is asleep or offline. Try again later.").retryable())?;
        let (mut send, mut recv) = tokio::time::timeout(Duration::from_secs(8), connection.open_bi())
            .await
            .map_err(|_| RpcError::new(codes::UNAVAILABLE, "The computer that shares this did not answer in time. Try again.").retryable())?
            .map_err(|e| RpcError::new(codes::UNAVAILABLE, e.to_string()).retryable())?;
        write_message(&mut send, &Message::Req { id: 1, method: method.to_owned(), params }).await.map_err(|e| RpcError::new(codes::UNAVAILABLE, e.to_string()))?;
        loop {
            match read_message(&mut recv).await {
                Ok(Some(Message::Res { ok: true, result, .. })) => return Ok((result.unwrap_or(Value::Null), send, recv)),
                Ok(Some(Message::Res { error, .. })) => return Err(error.unwrap_or_else(|| RpcError::internal("refused"))),
                Ok(Some(_)) => {}
                _ => return Err(RpcError::new(codes::UNAVAILABLE, "The computer that shares this closed the request.").retryable()),
            }
        }
    }

    /// Whether a computer may put sites and guest links here (`allow`; empty: any computer).
    pub fn allowed(&self, node: &str) -> bool {
        self.config.allow.is_empty() || self.config.allow.iter().any(|allowed| allowed.trim() == node)
    }

    async fn serve(&self, node: &str, mut send: SendStream, mut recv: RecvStream) -> Result<(), String> {
        let first = read_message(&mut recv).await.map_err(|e| e.to_string())?;
        let Some(Message::Req { id, method, params }) = first else { return Err("the stream did not start with a request".to_owned()) };
        if !self.allowed(node) {
            // Answered per call with the reason, so the computer can say it; a file it was
            // sending is not read.
            let _ = recv.stop(0u32.into());
            let why = format!("this gateway takes sites only from the computers its operator lists; ask them to add this computer's key ({node}) to `allow`");
            write_message(&mut send, &answer(id, Err(refuse(why)))).await.map_err(|e| e.to_string())?;
            let _ = send.finish();
            return Ok(());
        }
        let outcome = match method.as_str() {
            "gateway.hello" => Ok(json!({ "domain": self.config.domain, "node": self.endpoint.id().to_string() })),
            "gateway.site.have" => {
                let hashes: Vec<String> = serde_json::from_value(params.get("hashes").cloned().unwrap_or(Value::Null)).unwrap_or_default();
                let missing: Vec<&String> = hashes.iter().filter(|hash| !self.store.has_blob(hash)).collect();
                Ok(json!({ "missing": missing }))
            }
            "gateway.blob.put" => {
                let outcome = self.blob_put(node, &params, &mut recv).await;
                if outcome.is_err() {
                    // The rest of the file is not read; the computer reads this answer.
                    let _ = recv.stop(0u32.into());
                }
                write_message(&mut send, &answer(id, outcome.map(|()| json!({})))).await.map_err(|e| e.to_string())?;
                let _ = send.finish();
                return Ok(());
            }
            "gateway.site.put" => self.site_put(node, &params),
            "gateway.site.delete" => {
                let name = params.get("site").and_then(Value::as_str).unwrap_or_default();
                match self.store.site(name) {
                    Some(site) if site.owner == node => {
                        self.store.delete_site(name);
                        Ok(json!({}))
                    }
                    Some(_) => Err(refuse("that site is another computer's")),
                    None => Ok(json!({})),
                }
            }
            "gateway.guest.put" => {
                let key = params.get("key").and_then(Value::as_str).unwrap_or_default().to_owned();
                let until_ms = params.get("until_ms").and_then(Value::as_u64).unwrap_or(0);
                if !valid_hash(&key) || until_ms <= now_ms() {
                    Err(RpcError::invalid_params("a guest link is its token's SHA-256 and a moment to come"))
                } else if self.store.guest(&key).is_some_and(|guest| guest.owner != node) {
                    Err(refuse("that link is another computer's"))
                } else {
                    self.store.put_guest(Guest { key, owner: node.to_owned(), until_ms });
                    Ok(json!({ "domain": self.config.domain }))
                }
            }
            "gateway.guest.delete" => {
                let key = params.get("key").and_then(Value::as_str).unwrap_or_default();
                if self.store.guest(key).is_some_and(|guest| guest.owner == node) {
                    self.store.delete_guest(key);
                }
                Ok(json!({}))
            }
            other => Err(RpcError::unknown_method(other)),
        };
        write_message(&mut send, &answer(id, outcome)).await.map_err(|e| e.to_string())?;
        let _ = send.finish();
        Ok(())
    }

    /// One file of a site, as a stream: checked against its hash and the computer's quota.
    async fn blob_put(&self, node: &str, params: &Value, recv: &mut RecvStream) -> Result<(), RpcError> {
        let hash = params.get("hash").and_then(Value::as_str).unwrap_or_default().to_owned();
        let bytes = params.get("bytes").and_then(Value::as_u64).unwrap_or(0);
        if !valid_hash(&hash) {
            return Err(RpcError::invalid_params("`hash` is the file's SHA-256, lowercase hex"));
        }
        if self.store.bytes_of(node).saturating_add(bytes) > self.config.max_bytes_per_node {
            return Err(refuse("this gateway keeps no more of your files; take a site off first"));
        }
        if !self.store.has_blob(&hash) && self.store.unreferenced_of(node).saturating_add(bytes) > self.config.max_unreferenced_bytes_per_node {
            return Err(refuse("this gateway holds too many of your files that no site uses yet; publish the site they are for, or wait an hour and send again"));
        }
        if self.store.has_blob(&hash) {
            // Drained, not kept twice.
            let mut sink = tokio::io::sink();
            let _ = tokio::io::copy(recv, &mut sink).await;
            return Ok(());
        }
        let partial = self.store.blob_path(&format!("{hash}.part"));
        let mut file = tokio::fs::File::create(&partial).await.map_err(|e| RpcError::internal(e.to_string()))?;
        let mut hasher = Sha256::new();
        let mut left = bytes;
        let mut chunk = vec![0u8; 256 * 1024];
        while left > 0 {
            let want = chunk.len().min(usize::try_from(left).unwrap_or(usize::MAX));
            let read = recv.read(&mut chunk[..want]).await.map_err(|e| RpcError::new(codes::CONNECTION_CLOSED, e.to_string()))?;
            let Some(read) = read.filter(|read| *read > 0) else {
                let _ = tokio::fs::remove_file(&partial).await;
                return Err(RpcError::new(codes::CONNECTION_CLOSED, "the file stopped arriving"));
            };
            hasher.update(&chunk[..read]);
            file.write_all(&chunk[..read]).await.map_err(|e| RpcError::internal(e.to_string()))?;
            left -= read as u64;
        }
        file.flush().await.map_err(|e| RpcError::internal(e.to_string()))?;
        if hex::encode(hasher.finalize()) != hash {
            let _ = tokio::fs::remove_file(&partial).await;
            return Err(RpcError::invalid_params("the file arrived changed; send it again"));
        }
        tokio::fs::rename(&partial, self.store.blob_path(&hash)).await.map_err(|e| RpcError::internal(e.to_string()))?;
        self.store.note_sent(node, &hash, bytes);
        Ok(())
    }

    fn site_put(&self, node: &str, params: &Value) -> Result<Value, RpcError> {
        let name = params.get("site").and_then(Value::as_str).unwrap_or_default().trim().to_ascii_lowercase();
        let valid = !name.is_empty() && name.len() <= 50 && !name.starts_with("g-") && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') && !name.starts_with('-') && !name.ends_with('-');
        if !valid {
            return Err(RpcError::invalid_params("a site's name is lowercase letters, digits and dashes (at most 50), not starting with g-"));
        }
        if crate::http::taken_down(&self.config, &name) {
            return Err(refuse(format!("{name} was taken down here and cannot be published again")));
        }
        let existing = self.store.site(&name);
        if existing.as_ref().is_some_and(|site| site.owner != node) {
            return Err(refuse(format!("{name} is taken; choose another name")));
        }
        if existing.is_none() && self.store.sites_of(node).len() >= self.config.max_sites_per_node {
            return Err(refuse("this gateway keeps no more sites of yours; take one off first"));
        }
        let mode = params.get("mode").and_then(Value::as_str).unwrap_or_default().to_owned();
        let access: SiteAccess = serde_json::from_value(params.get("access").cloned().unwrap_or(Value::Null)).unwrap_or_default();
        let mut files = BTreeMap::new();
        match mode.as_str() {
            "static" => {
                let listed = params.get("files").and_then(Value::as_array).cloned().unwrap_or_default();
                for file in listed {
                    let path = file.get("path").and_then(Value::as_str).unwrap_or_default().trim_start_matches('/').to_owned();
                    let hash = file.get("hash").and_then(Value::as_str).unwrap_or_default().to_owned();
                    if path.is_empty() || path.split('/').any(|part| part == ".." || part.is_empty()) {
                        return Err(RpcError::invalid_params(format!("`{path}` is not a site's path")));
                    }
                    if !self.store.has_blob(&hash) {
                        return Err(RpcError::invalid_params(format!("{path} was not sent; send it first")));
                    }
                    let content_type = file.get("content_type").and_then(Value::as_str).unwrap_or("application/octet-stream").to_owned();
                    files.insert(path, SiteFile { hash, bytes: file.get("bytes").and_then(Value::as_u64).unwrap_or(0), content_type });
                }
                if files.is_empty() {
                    return Err(RpcError::invalid_params("a static site needs its files"));
                }
            }
            "forward" => {}
            _ => return Err(RpcError::invalid_params("`mode` is static or forward")),
        }
        self.store.put_site(Site { site: name.clone(), owner: node.to_owned(), mode, files, access, updated_ms: now_ms() });
        self.store.sweep_blobs();
        Ok(json!({ "url": format!("https://{name}.{}/", self.config.domain) }))
    }
}

#[derive(Debug, Clone)]
struct Handler(Arc<Gateway>);

impl ProtocolHandler for Handler {
    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        let gateway = self.0.clone();
        let node = connection.remote_id().to_string();
        // A computer not in `allow` is kept connected and refused per call, with the reason
        // ([`Gateway::serve`]); it is never an owner the gateway reaches back to.
        let allowed = gateway.allowed(&node);
        if allowed
            && let Some(old) = gateway.owners().insert(node.clone(), connection.clone())
            && old.stable_id() != connection.stable_id()
        {
            old.close(0u32.into(), b"replaced");
        }
        while let Ok((send, recv)) = connection.accept_bi().await {
            let (gateway, node) = (gateway.clone(), node.clone());
            tokio::spawn(async move {
                if let Err(error) = gateway.serve(&node, send, recv).await {
                    tracing::debug!(%error, "a computer's call ended with an error");
                }
            });
        }
        let mut owners = gateway.owners();
        if allowed && owners.get(&node).is_some_and(|known| known.stable_id() == connection.stable_id()) {
            owners.remove(&node);
        }
        Ok(())
    }
}
