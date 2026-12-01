//! HTTPS in front of the sites and guest links (HTTP/1.1, as little as they need):
//!
//! - `https://<site>.<domain>`: the site's gate first ([`crate::access`]); a `static` site's files
//!   from the store (by content, `ETag` the hash; a path without a file falls back to its
//!   `index.html`, then the site's, for single-page apps); a `forward` site's request carried to
//!   its computer over the mesh (`site.forward`, then the bytes, WebSockets included).
//! - `https://g-<token>.<domain>`: a guest link (its token's hash names it): the page and its files
//!   from the computer that shares it (`guest.page`), a comment (`POST /__cx/call` ->
//!   `guest.call`), a pointer (`POST /__cx/presence` -> `guest.presence`). Never a dev server.
//! - Per visitor address and per site, a rate limit (429 past it); a takedown list (451).
//! - `http://` answers with a redirect to `https://`.
//!
//! Each site is its own host under the domain: cookies of one never reach another, once the
//! domain is in the Public Suffix List (README).

use crate::mesh::Gateway;
use cc_protocol::contracts::service::PageFile;
use base64::Engine as _;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;

const HEAD_MAX: usize = 64 * 1024;
/// A body the gateway reads itself (a password, a comment, a pointer).
const BODY_MAX: usize = 1024 * 1024;

// --- requests and replies ----------------------------------------------------------------------

pub struct Request {
    pub method: String,
    pub target: String,
    pub version: String,
    pub headers: Vec<(String, String)>,
}

impl Request {
    fn parse(head: &[u8]) -> Option<Request> {
        let text = std::str::from_utf8(head).ok()?;
        let mut lines = text.split("\r\n");
        let mut first = lines.next()?.split(' ');
        let (method, target, version) = (first.next()?.to_owned(), first.next()?.to_owned(), first.next().unwrap_or("HTTP/1.1").to_owned());
        let headers = lines.filter(|line| !line.is_empty()).filter_map(|line| line.split_once(':')).map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned())).collect();
        Some(Request { method, target, version, headers })
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(known, _)| known.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }

    pub fn path(&self) -> &str {
        self.target.split(['?', '#']).next().unwrap_or("/")
    }

    pub fn cookie(&self, name: &str) -> Option<&str> {
        self.header("cookie")?.split(';').map(str::trim).filter_map(|pair| pair.split_once('=')).find(|(key, _)| *key == name).map(|(_, value)| value)
    }

    fn keep_alive(&self) -> bool {
        self.version == "HTTP/1.1" && !self.header("connection").is_some_and(|value| value.eq_ignore_ascii_case("close"))
    }

    fn head_bytes(&self) -> Vec<u8> {
        let mut out = format!("{} {} {}\r\n", self.method, self.target, self.version);
        for (name, value) in &self.headers {
            out.push_str(&format!("{name}: {value}\r\n"));
        }
        out.push_str("\r\n");
        out.into_bytes()
    }

    fn set(&mut self, name: &str, value: String) {
        self.headers.retain(|(known, _)| !known.eq_ignore_ascii_case(name));
        self.headers.push((name.to_owned(), value));
    }
}

pub struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        303 => "See Other",
        304 => "Not Modified",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        429 => "Too Many Requests",
        451 => "Unavailable For Legal Reasons",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "",
    }
}

impl Reply {
    pub fn text(status: u16, text: &str) -> Reply {
        Reply { status, headers: vec![("Content-Type".into(), "text/plain; charset=utf-8".into())], body: text.as_bytes().to_vec() }
    }

    pub fn html(status: u16, html: String) -> Reply {
        Reply { status, headers: vec![("Content-Type".into(), "text/html; charset=utf-8".into())], body: html.into_bytes() }
    }

    pub fn json(status: u16, value: &Value) -> Reply {
        Reply { status, headers: vec![("Content-Type".into(), "application/json".into())], body: value.to_string().into_bytes() }
    }

    pub fn redirect(to: &str) -> Reply {
        Reply { status: 303, headers: vec![("Location".into(), to.to_owned())], body: Vec::new() }
    }

    pub fn with_header(mut self, name: &str, value: String) -> Reply {
        self.headers.push((name.to_owned(), value));
        self
    }

    fn head(&self, length: u64, keep: bool) -> Vec<u8> {
        let mut out = format!("HTTP/1.1 {} {}\r\nContent-Length: {length}\r\nX-Content-Type-Options: nosniff\r\n", self.status, reason(self.status));
        if !keep {
            out.push_str("Connection: close\r\n");
        }
        for (name, value) in &self.headers {
            out.push_str(&format!("{name}: {value}\r\n"));
        }
        out.push_str("\r\n");
        out.into_bytes()
    }
}

async fn send<S: AsyncWrite + Unpin>(stream: &mut S, reply: Reply, keep: bool) -> bool {
    let head = reply.head(reply.body.len() as u64, keep);
    stream.write_all(&head).await.is_ok() && stream.write_all(&reply.body).await.is_ok() && stream.flush().await.is_ok()
}

/// A head from the stream (after what is buffered already), leaving what follows it buffered.
async fn read_head<S: AsyncRead + Unpin>(stream: &mut S, buffer: &mut Vec<u8>) -> Option<Vec<u8>> {
    let mut chunk = [0u8; 8192];
    loop {
        if let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            let rest = buffer.split_off(end + 4);
            let head = std::mem::replace(buffer, rest);
            return Some(head);
        }
        if buffer.len() > HEAD_MAX {
            return None;
        }
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
}

/// A body of `Content-Length` bytes (at most [`BODY_MAX`]).
async fn read_body<S: AsyncRead + Unpin>(stream: &mut S, buffer: &mut Vec<u8>, request: &Request) -> Option<Vec<u8>> {
    let length: usize = request.header("content-length").and_then(|value| value.parse().ok()).unwrap_or(0);
    if length > BODY_MAX {
        return None;
    }
    let mut chunk = [0u8; 8192];
    while buffer.len() < length {
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
    let rest = buffer.split_off(length);
    Some(std::mem::replace(buffer, rest))
}

pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' && at + 2 < bytes.len() {
            if let Ok(byte) = u8::from_str_radix(std::str::from_utf8(&bytes[at + 1..at + 3]).unwrap_or(""), 16) {
                out.push(byte);
                at += 3;
                continue;
            }
        }
        out.push(bytes[at]);
        at += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

// --- limits and takedowns ----------------------------------------------------------------------

/// Token buckets: per visitor address and per site.
#[derive(Default)]
pub struct Limits {
    ips: Mutex<HashMap<IpAddr, (f64, Instant)>>,
    sites: Mutex<HashMap<String, (f64, Instant)>>,
}

fn take<K: std::hash::Hash + Eq + Clone>(buckets: &Mutex<HashMap<K, (f64, Instant)>>, key: &K, rate: f64, burst: f64) -> bool {
    let mut buckets = buckets.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let now = Instant::now();
    if buckets.len() > 100_000 {
        buckets.retain(|_, (_, at)| now.duration_since(*at).as_secs() < 60);
    }
    let (tokens, at) = buckets.entry(key.clone()).or_insert((burst, now));
    *tokens = (*tokens + now.duration_since(*at).as_secs_f64() * rate).min(burst);
    *at = now;
    if *tokens >= 1.0 {
        *tokens -= 1.0;
        true
    } else {
        false
    }
}

static TAKEDOWN: Mutex<Option<(SystemTime, HashSet<String>)>> = Mutex::new(None);

/// Whether a site is on the takedown list (read again when the file changes).
pub fn taken_down(config: &crate::config::Config, site: &str) -> bool {
    let Some(file) = &config.takedown_file else { return false };
    let Ok(modified) = std::fs::metadata(file).and_then(|meta| meta.modified()) else { return false };
    let mut cached = TAKEDOWN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if cached.as_ref().is_none_or(|(at, _)| *at != modified) {
        let names: HashSet<String> = std::fs::read_to_string(file)
            .unwrap_or_default()
            .lines()
            .map(|line| line.split('#').next().unwrap_or("").trim().to_ascii_lowercase())
            .filter(|line| !line.is_empty())
            .collect();
        *cached = Some((modified, names));
    }
    cached.as_ref().is_some_and(|(_, names)| names.contains(site))
}

// --- serving ---------------------------------------------------------------------------------------

pub struct Http {
    pub gateway: Arc<Gateway>,
    pub limits: Limits,
    /// The gateway's secret (signs password cookies): `<data_dir>/secret.key`.
    pub secret: Vec<u8>,
}

/// `http://`: every request is sent to `https://` with the same host and path.
pub async fn serve_plain(address: String) {
    let listener = match TcpListener::bind(&address).await {
        Ok(listener) => listener,
        Err(error) => {
            tracing::error!(%address, %error, "cannot listen for http");
            return;
        }
    };
    while let Ok((mut tcp, _)) = listener.accept().await {
        tokio::spawn(async move {
            let mut buffer = Vec::new();
            let Some(head) = read_head(&mut tcp, &mut buffer).await else { return };
            let Some(request) = Request::parse(&head) else { return };
            let host = request.header("host").unwrap_or_default().split(':').next().unwrap_or_default().to_owned();
            let reply = Reply { status: 308, headers: vec![("Location".into(), format!("https://{host}{}", request.target))], body: Vec::new() };
            let _ = send(&mut tcp, reply, false).await;
        });
    }
}

/// `https://`: TLS, then requests on the connection until it closes.
pub async fn serve_tls(http: Arc<Http>, address: String, tls: Arc<rustls::ServerConfig>) {
    let listener = match TcpListener::bind(&address).await {
        Ok(listener) => listener,
        Err(error) => {
            tracing::error!(%address, %error, "cannot listen for https");
            return;
        }
    };
    let acceptor = tokio_rustls::TlsAcceptor::from(tls);
    while let Ok((tcp, peer)) = listener.accept().await {
        let (http, acceptor) = (http.clone(), acceptor.clone());
        tokio::spawn(async move {
            let Ok(Ok(stream)) = tokio::time::timeout(std::time::Duration::from_secs(10), acceptor.accept(tcp)).await else { return };
            http.connection(stream, peer.ip()).await;
        });
    }
}

impl Http {
    async fn connection<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(&self, mut stream: S, ip: IpAddr) {
        let config = &self.gateway.config;
        let mut buffer = Vec::new();
        loop {
            let Some(head) = read_head(&mut stream, &mut buffer).await else { return };
            let Some(request) = Request::parse(&head) else {
                let _ = send(&mut stream, Reply::text(400, "That request could not be read."), false).await;
                return;
            };
            let keep = request.keep_alive();
            if !take(&self.limits.ips, &ip, config.ip_rate, config.ip_burst) {
                let _ = send(&mut stream, Reply::text(429, "Too many requests from your address. Wait a moment.").with_header("Retry-After", "5".into()), false).await;
                return;
            }
            let host = request.header("host").unwrap_or_default().split(':').next().unwrap_or_default().to_ascii_lowercase();
            let label = host.strip_suffix(&format!(".{}", config.domain)).filter(|label| !label.is_empty() && !label.contains('.')).map(str::to_owned);
            let Some(label) = label else {
                if !send(&mut stream, Reply::text(404, "Nothing is published at this address."), keep).await || !keep {
                    return;
                }
                continue;
            };
            // The gateway reads a body itself only for a guest's call and a password; any other
            // stays in the stream for the site's own app.
            let own_body = label.starts_with("g-") || request.path() == "/_cx/login";
            let body = if own_body && matches!(request.method.as_str(), "POST" | "PUT") {
                match read_body(&mut stream, &mut buffer, &request).await {
                    Some(body) => body,
                    None => {
                        let _ = send(&mut stream, Reply::text(400, "That request's body could not be read."), false).await;
                        return;
                    }
                }
            } else {
                Vec::new()
            };
            // A body left in the stream cannot be skipped reliably: an answer to such a request
            // ends the connection (a forwarded site takes it on).
            let unread = !own_body && (request.header("content-length").is_some_and(|length| length.trim() != "0") || request.header("transfer-encoding").is_some());
            let keep = keep && !unread;
            if let Some(token) = label.strip_prefix("g-") {
                let reply = self.guest(token, &request, &body).await;
                if !send(&mut stream, reply, keep).await || !keep {
                    return;
                }
                continue;
            }
            let Some(site) = self.gateway.store.site(&label) else {
                if !send(&mut stream, Reply::text(404, "Nothing is published at this address."), keep).await || !keep {
                    return;
                }
                continue;
            };
            if taken_down(config, &label) {
                let _ = send(&mut stream, Reply::text(451, &config.takedown_notice), false).await;
                return;
            }
            if !take(&self.limits.sites, &label, config.site_rate, config.site_burst) {
                let _ = send(&mut stream, Reply::text(429, "This site has too many visitors right now. Try again in a moment.").with_header("Retry-After", "5".into()), false).await;
                return;
            }
            if let Some(reply) = crate::access::check(&self.secret, &label, &site.access, &request, &body).await {
                if !send(&mut stream, reply, keep).await || !keep {
                    return;
                }
                continue;
            }
            if site.mode == "forward" {
                self.forward(&site.owner, &label, request, ip, &host, stream, buffer).await;
                return;
            }
            // A static site takes no bodies: a request with one ends the connection.
            let keep = keep && matches!(request.method.as_str(), "GET" | "HEAD");
            if !self.file(&site, &request, &mut stream, keep).await || !keep {
                return;
            }
        }
    }

    /// A guest link's request.
    async fn guest(&self, token: &str, request: &Request, body: &[u8]) -> Reply {
        let key = hex::encode(Sha256::digest(token.as_bytes()));
        let Some(guest) = self.gateway.store.guest(&key) else { return Reply::text(404, "This link does not work any more. Ask for a new one.") };
        let path = request.path().to_owned();
        let (method, params) = match (request.method.as_str(), path.as_str()) {
            ("POST", "/__cx/call") => {
                let given: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
                ("guest.call", json!({ "key": key, "method": given.get("method").cloned().unwrap_or(Value::Null), "params": given.get("params").cloned().unwrap_or(Value::Null) }))
            }
            ("POST", "/__cx/presence") => {
                let given: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
                ("guest.presence", json!({ "key": key, "name": given.get("name").cloned().unwrap_or(Value::Null), "data": given.get("data").cloned().unwrap_or(Value::Null) }))
            }
            ("GET" | "HEAD", _) => ("guest.page", json!({ "key": key, "path": percent_decode(path.trim_start_matches('/')) })),
            _ => return Reply::text(400, "A guest link only shows a page and takes comments."),
        };
        let private = |reply: Reply| reply.with_header("Cache-Control", "no-store".into()).with_header("Referrer-Policy", "no-referrer".into()).with_header("X-Robots-Tag", "noindex".into());
        match self.gateway.ask(&guest.owner, method, params).await {
            Ok((result, _, _)) if method == "guest.page" => {
                let Ok(file) = serde_json::from_value::<PageFile>(result) else { return private(Reply::text(502, "The page could not be read.")) };
                let bytes = base64::engine::general_purpose::STANDARD.decode(file.data.as_bytes()).unwrap_or_default();
                let status = if file.status == 0 { 200 } else { file.status };
                let content_type = if file.content_type.is_empty() { "application/octet-stream".to_owned() } else { file.content_type };
                private(Reply { status, headers: vec![("Content-Type".into(), content_type)], body: bytes })
            }
            Ok((result, _, _)) => private(Reply::json(200, &result)),
            Err(error) => {
                let status = if error.code == cc_protocol::codes::UNAVAILABLE { 503 } else if error.code == cc_protocol::codes::NOT_FOUND { 404 } else { 403 };
                private(Reply::text(status, &error.message))
            }
        }
    }

    /// A static site's file.
    async fn file<S: AsyncWrite + Unpin>(&self, site: &crate::store::Site, request: &Request, stream: &mut S, keep: bool) -> bool {
        if !matches!(request.method.as_str(), "GET" | "HEAD") {
            return send(stream, Reply::text(405, "A published site is read only."), keep).await;
        }
        let path = percent_decode(request.path().trim_start_matches('/'));
        let has_extension = path.rsplit('/').next().is_some_and(|name| name.contains('.'));
        let candidates = [
            if path.is_empty() || path.ends_with('/') { format!("{path}index.html") } else { path.clone() },
            format!("{}/index.html", path.trim_end_matches('/')),
            format!("{path}.html"),
        ];
        let found = candidates.iter().find_map(|candidate| site.files.get(candidate.as_str()).map(|file| (candidate.clone(), file.clone())));
        let (status, file) = match found {
            Some((_, file)) => (200, file),
            // A path of a single-page app: its index; else the site's 404 page.
            None if !has_extension && site.files.contains_key("index.html") => (200, site.files["index.html"].clone()),
            None => match site.files.get("404.html") {
                Some(file) => (404, file.clone()),
                None => return send(stream, Reply::text(404, "There is no such page on this site."), keep).await,
            },
        };
        let etag = format!("\"{}\"", file.hash);
        if request.header("if-none-match") == Some(etag.as_str()) {
            return send(stream, Reply { status: 304, headers: vec![("ETag".into(), etag)], body: Vec::new() }, keep).await;
        }
        let cache = if file.content_type.starts_with("text/html") { "no-cache" } else { "public, max-age=3600" };
        let reply = Reply { status, headers: vec![("Content-Type".into(), file.content_type.clone()), ("ETag".into(), etag), ("Cache-Control".into(), cache.into())], body: Vec::new() };
        let blob: PathBuf = self.gateway.store.blob_path(&file.hash);
        let Ok(mut handle) = tokio::fs::File::open(&blob).await else {
            return send(stream, Reply::text(503, "This file is missing here; publish the site again."), false).await;
        };
        let length = handle.metadata().await.map(|meta| meta.len()).unwrap_or(file.bytes);
        if stream.write_all(&reply.head(length, keep)).await.is_err() {
            return false;
        }
        if request.method == "HEAD" {
            return stream.flush().await.is_ok();
        }
        tokio::io::copy(&mut handle, stream).await.is_ok() && stream.flush().await.is_ok()
    }

    /// A forwarded site's request, carried to its computer; the connection ends with it.
    #[allow(clippy::too_many_arguments)]
    async fn forward<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(&self, owner: &str, site: &str, mut request: Request, ip: IpAddr, host: &str, mut stream: S, buffer: Vec<u8>) {
        let (_, mut send_stream, mut recv) = match self.gateway.ask(owner, "site.forward", json!({ "site": site })).await {
            Ok(opened) => opened,
            Err(error) => {
                let _ = send(&mut stream, Reply::text(503, &error.message), false).await;
                return;
            }
        };
        let upgrade = request.header("upgrade").is_some();
        let forwarded_for = match request.header("x-forwarded-for") {
            Some(earlier) => format!("{earlier}, {ip}"),
            None => ip.to_string(),
        };
        request.set("X-Forwarded-For", forwarded_for);
        request.set("X-Forwarded-Proto", "https".into());
        request.set("X-Forwarded-Host", host.to_owned());
        if !upgrade {
            request.set("Connection", "close".into());
        }
        if send_stream.write_all(&request.head_bytes()).await.is_err() || send_stream.write_all(&buffer).await.is_err() {
            return;
        }
        let (mut read, mut write) = tokio::io::split(stream);
        let up = async {
            let _ = tokio::io::copy(&mut read, &mut send_stream).await;
            let _ = send_stream.finish();
        };
        let down = async {
            let _ = tokio::io::copy(&mut recv, &mut write).await;
            let _ = write.shutdown().await;
        };
        if upgrade {
            tokio::join!(up, down);
        } else {
            tokio::pin!(up);
            tokio::select! {
                _ = down => {}
                _ = &mut up => {}
            }
        }
    }
}
