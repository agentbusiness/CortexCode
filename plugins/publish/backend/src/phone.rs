//! On my phone (`docs/BUILDER-PLAN.md` 8.1): the running preview served on the local network
//! through a small reverse proxy in this plugin, bound to this computer's address on the network,
//! only while the person keeps the phone panel open (the card asks `publish.phone` every 10
//! seconds; 30 seconds after the last ask the proxy stops), off by default.
//!
//! - A stranger on the network cannot browse it: the link carries a random secret
//!   (`/_cx/<secret>`), exchanged once for a cookie; a request without it is refused.
//! - Every request goes to the dev server as if it came from this computer (`Host` rewritten), on
//!   a connection of its own (`Connection: close`), so each one is checked; a WebSocket upgrade
//!   (the dev server's live reload) keeps its connection and is spliced both ways.
//! - Plain HTTP: a phone allows the camera, location, offline mode and the clipboard only on a
//!   secure link. When the source uses one, the answer says so and points at Share.
//!
//! One task, the keeper, holds the running proxies: asks come through its channel, in order. No
//! lock.

use crate::service::Core;
use cc_protocol::contracts::publish::PhoneResult;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

/// A proxy stops this long after the last ask.
const LEASE: Duration = Duration::from_secs(30);
/// The longest request head read.
const MAX_HEAD: usize = 64 * 1024;
const COOKIE: &str = "cx_phone";

pub const SECURE_NOTE: &str = "Some features need a secure link: use Share instead.";

pub enum PhoneMsg {
    /// Start (or keep) the proxy of a project to `upstream` (`host:port` of the dev server).
    Touch { project_id: String, upstream: (String, u16), secure_note: bool, reply: oneshot::Sender<Result<PhoneResult, String>> },
    Stop { project_id: String },
    /// Every few seconds: stop the proxies nobody asked for.
    Sweep,
}

struct Running {
    upstream: (String, u16),
    result: PhoneResult,
    touched: Instant,
    task: JoinHandle<()>,
}

/// Start the keeper; its channel.
pub fn start() -> mpsc::UnboundedSender<PhoneMsg> {
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(keep(rx));
    let sweeper = tx.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            if sweeper.send(PhoneMsg::Sweep).is_err() {
                return;
            }
        }
    });
    tx
}

async fn keep(mut rx: mpsc::UnboundedReceiver<PhoneMsg>) {
    let mut running: HashMap<String, Running> = HashMap::new();
    while let Some(msg) = rx.recv().await {
        match msg {
            PhoneMsg::Touch { project_id, upstream, secure_note, reply } => {
                if let Some(kept) = running.get_mut(&project_id)
                    && kept.upstream == upstream
                    && !kept.task.is_finished()
                {
                    kept.touched = Instant::now();
                    let _ = reply.send(Ok(kept.result.clone()));
                    continue;
                }
                if let Some(old) = running.remove(&project_id) {
                    old.task.abort();
                }
                match open(upstream.clone(), secure_note).await {
                    Ok((result, task)) => {
                        running.insert(project_id, Running { upstream, result: result.clone(), touched: Instant::now(), task });
                        let _ = reply.send(Ok(result));
                    }
                    Err(error) => {
                        let _ = reply.send(Err(error));
                    }
                }
            }
            PhoneMsg::Stop { project_id } => {
                if let Some(old) = running.remove(&project_id) {
                    old.task.abort();
                }
            }
            PhoneMsg::Sweep => {
                running.retain(|_, kept| {
                    let alive = kept.touched.elapsed() < LEASE && !kept.task.is_finished();
                    if !alive {
                        kept.task.abort();
                    }
                    alive
                });
            }
        }
    }
}

/// This computer's address on the local network (IPv4, not loopback): the one the system would
/// send from. A UDP `connect` sends nothing.
fn lan_address() -> Option<IpAddr> {
    for probe in ["8.8.8.8:80", "192.168.0.1:80", "10.0.0.1:80", "172.16.0.1:80"] {
        let Ok(socket) = std::net::UdpSocket::bind("0.0.0.0:0") else { continue };
        if socket.connect(probe).is_err() {
            continue;
        }
        if let Ok(local) = socket.local_addr()
            && let IpAddr::V4(ip) = local.ip()
            && !ip.is_loopback()
            && !ip.is_unspecified()
        {
            return Some(IpAddr::V4(ip));
        }
    }
    None
}

fn secret() -> String {
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        return uuid::Uuid::new_v4().simple().to_string();
    }
    hex::encode(bytes)
}

/// The QR code of `text`, as an SVG document.
pub fn qr_svg(text: &str) -> Result<String, String> {
    use qrcode::render::svg;
    let code = qrcode::QrCode::new(text.as_bytes()).map_err(|error| error.to_string())?;
    Ok(code.render::<svg::Color>().min_dimensions(232, 232).quiet_zone(true).dark_color(svg::Color("#000000")).light_color(svg::Color("#ffffff")).build())
}

async fn open(upstream: (String, u16), secure_note: bool) -> Result<(PhoneResult, JoinHandle<()>), String> {
    let ip = lan_address().ok_or_else(|| "This computer is not on a local network. Join the same Wi-Fi as your phone, then try again.".to_owned())?;
    let listener = TcpListener::bind(SocketAddr::new(ip, 0)).await.map_err(|error| format!("No port could be opened on {ip}: {error}"))?;
    let port = listener.local_addr().map_err(|error| error.to_string())?.port();
    let token: Arc<str> = Arc::from(secret());
    let url = format!("http://{ip}:{port}/_cx/{token}");
    let result = PhoneResult { qr_svg: qr_svg(&url)?, url, secure_note: secure_note.then(|| SECURE_NOTE.to_owned()) };
    let upstream = Arc::new(upstream);
    let task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else { continue };
            let (token, upstream) = (token.clone(), upstream.clone());
            tokio::spawn(async move {
                let _ = serve(stream, &upstream, &token).await;
            });
        }
    });
    Ok((result, task))
}

async fn answer(stream: &mut TcpStream, status: &str, headers: &[(&str, String)], body: &str) -> std::io::Result<()> {
    let mut head = format!("HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n", body.len());
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    stream.shutdown().await
}

/// One connection from the phone.
async fn serve(mut client: TcpStream, upstream: &(String, u16), token: &str) -> std::io::Result<()> {
    let mut buffer = Vec::with_capacity(4096);
    let head_end = loop {
        let mut chunk = [0u8; 4096];
        let read = client.read(&mut chunk).await?;
        if read == 0 {
            return Ok(());
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(at) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
        if buffer.len() > MAX_HEAD {
            return answer(&mut client, "431 Request Header Fields Too Large", &[], "").await;
        }
    };
    let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default().to_owned();
    let path = request_line.split(' ').nth(1).unwrap_or("/").to_owned();

    // The link from the QR code: its secret becomes a cookie, then the app.
    let entry = format!("/_cx/{token}");
    if path == entry || path.starts_with(&format!("{entry}/")) || path.starts_with(&format!("{entry}?")) {
        let rest = &path[entry.len()..];
        let location = if rest.starts_with('/') { rest.to_owned() } else { format!("/{rest}") };
        return answer(
            &mut client,
            "302 Found",
            &[("Set-Cookie", format!("{COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age=86400")), ("Location", location)],
            "",
        )
        .await;
    }

    let mut headers: Vec<(String, String)> = lines.filter(|line| !line.is_empty()).filter_map(|line| line.split_once(':').map(|(n, v)| (n.trim().to_owned(), v.trim().to_owned()))).collect();
    let has_secret = headers.iter().any(|(name, value)| name.eq_ignore_ascii_case("cookie") && value.split(';').any(|pair| pair.trim() == format!("{COOKIE}={token}")));
    if !has_secret {
        return answer(&mut client, "403 Forbidden", &[], "<!doctype html><meta name=viewport content=\"width=device-width\"><p style=\"font:16px system-ui;padding:24px\">This app is private to the computer that runs it. Scan its QR code again.</p>").await;
    }
    let upgrade = headers.iter().any(|(name, value)| name.eq_ignore_ascii_case("upgrade") && value.eq_ignore_ascii_case("websocket"));
    let (host, port) = upstream;
    for (name, value) in headers.iter_mut() {
        if name.eq_ignore_ascii_case("host") {
            *value = format!("{host}:{port}");
        } else if name.eq_ignore_ascii_case("cookie") {
            *value = value.split(';').map(str::trim).filter(|pair| !pair.starts_with(&format!("{COOKIE}="))).collect::<Vec<_>>().join("; ");
        }
    }
    headers.retain(|(name, value)| !(name.eq_ignore_ascii_case("cookie") && value.is_empty()));
    if !upgrade {
        headers.retain(|(name, _)| !name.eq_ignore_ascii_case("connection") && !name.eq_ignore_ascii_case("keep-alive"));
        headers.push(("Connection".to_owned(), "close".to_owned()));
    }
    let mut rewritten = format!("{request_line}\r\n");
    for (name, value) in &headers {
        rewritten.push_str(&format!("{name}: {value}\r\n"));
    }
    rewritten.push_str("\r\n");

    let names: Vec<String> = if host == "localhost" { vec!["127.0.0.1".to_owned(), "::1".to_owned()] } else { vec![host.clone()] };
    let mut server = None;
    for name in &names {
        if let Ok(stream) = TcpStream::connect((name.as_str(), *port)).await {
            server = Some(stream);
            break;
        }
    }
    let Some(mut server) = server else {
        return answer(&mut client, "502 Bad Gateway", &[], "<!doctype html><meta name=viewport content=\"width=device-width\"><p style=\"font:16px system-ui;padding:24px\">The app is not answering on the computer right now.</p>").await;
    };
    server.write_all(rewritten.as_bytes()).await?;
    server.write_all(&buffer[head_end..]).await?;
    tokio::io::copy_bidirectional(&mut client, &mut server).await.map(|_| ())
}

/// The running preview's host and port, starting the app when it is not running.
pub async fn upstream(core: &Core, project_id: &str) -> Result<(String, u16), String> {
    use cc_protocol::contracts::preview::{ListResult, status};
    let list = |value: serde_json::Value| cc_protocol::parse_params::<ListResult>(value).map(|result| result.previews).unwrap_or_default();
    let mut previews = core.frame.call("preview.list", serde_json::json!({ "project_id": project_id })).await.map(list).map_err(|error| format!("The running app could not be read: {}", error.message))?;
    if !previews.iter().any(|p| p.status == status::READY && p.workspace.is_none()) {
        previews = core
            .frame
            .call("preview.start.run", serde_json::json!({ "project_id": project_id, "wait": true }))
            .await
            .map(list)
            .map_err(|_| "The app is not running. Run it from the Preview section first, then open this again.".to_owned())?;
    }
    let ready = previews.iter().find(|p| p.status == status::READY && p.workspace.is_none() && !p.url.is_empty()).ok_or_else(|| "The app is not running. Run it from the Preview section first, then open this again.".to_owned())?;
    let rest = ready.url.split("://").nth(1).unwrap_or(&ready.url);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host.trim_matches(['[', ']']).to_owned(), port.parse::<u16>().unwrap_or(80)),
        None => (authority.to_owned(), if ready.url.starts_with("https") { 443 } else { 80 }),
    };
    let host = if host == "0.0.0.0" || host == "::" || host.is_empty() { "localhost".to_owned() } else { host };
    Ok((host, port))
}
