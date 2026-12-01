//! Addresses and ports on this computer: whether an address answers, which port is free, which
//! process holds a port.

use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// How long one ask of an address may take.
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// The parts of an `http(s)://` address: secure, host name, port, path (with query).
pub struct Address {
    pub secure: bool,
    pub host: String,
    pub port: u16,
    pub path: String,
}

pub fn parse(url: &str) -> Option<Address> {
    let (secure, rest) = match (url.strip_prefix("http://"), url.strip_prefix("https://")) {
        (Some(rest), _) => (false, rest),
        (_, Some(rest)) => (true, rest),
        _ => return None,
    };
    let at = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = rest[..at].rsplit('@').next().unwrap_or("");
    let path = if at < rest.len() { rest[at..].to_owned() } else { "/".to_owned() };
    let (host, port) = match authority.strip_prefix('[') {
        Some(bracketed) => {
            let (name, after) = bracketed.split_once(']').unwrap_or((bracketed, ""));
            (name.to_owned(), after.strip_prefix(':').and_then(|port| port.parse::<u16>().ok()))
        }
        None => match authority.rsplit_once(':') {
            Some((name, port)) => (name.to_owned(), port.parse::<u16>().ok()),
            None => (authority.to_owned(), None),
        },
    };
    if host.is_empty() {
        return None;
    }
    Some(Address { secure, host, port: port.unwrap_or(if secure { 443 } else { 80 }), path })
}

/// Whether `url` is served on this computer: localhost, a `.localhost` name, a loopback or
/// any-address.
pub fn local(url: &str) -> bool {
    parse(url).is_some_and(|address| {
        let host = address.host.to_ascii_lowercase();
        host == "localhost" || host.ends_with(".localhost") || host == "::1" || host == "::" || host == "0.0.0.0" || host.starts_with("127.")
    })
}

/// The origin of an address with its host as a browser on this computer reaches it: `0.0.0.0`,
/// `::` and `[::]` become `localhost`. The path stays.
pub fn reachable_url(url: &str) -> String {
    let Some(address) = parse(url) else { return url.to_owned() };
    let host = match address.host.as_str() {
        "0.0.0.0" | "::" => "localhost".to_owned(),
        host if host.contains(':') => format!("[{host}]"),
        host => host.to_owned(),
    };
    let scheme = if address.secure { "https" } else { "http" };
    format!("{scheme}://{host}:{}{}", address.port, address.path)
}

/// `url`'s scheme, host and port with another path (`/settings?tab=2`).
pub fn with_route(url: &str, route: &str) -> String {
    let Some(address) = parse(url) else { return url.to_owned() };
    let host = if address.host.contains(':') { format!("[{}]", address.host) } else { address.host };
    let scheme = if address.secure { "https" } else { "http" };
    let route = if route.starts_with('/') { route.to_owned() } else { format!("/{route}") };
    format!("{scheme}://{host}:{}{route}", address.port)
}

/// Whether an address answers: for `http://` an HTTP status line comes back (any status), for
/// `https://` the port takes the connection. A refused connection does not answer.
pub async fn answers(url: &str) -> bool {
    let Some(address) = parse(url) else { return false };
    // `localhost` may be served on either loopback address (a dev server often takes only ::1).
    let names: Vec<String> = if address.host.eq_ignore_ascii_case("localhost") || address.host == "0.0.0.0" || address.host == "::" {
        vec!["127.0.0.1".to_owned(), "::1".to_owned()]
    } else {
        vec![address.host.clone()]
    };
    for name in &names {
        if answers_at(&address, name).await {
            return true;
        }
    }
    false
}

async fn answers_at(address: &Address, name: &str) -> bool {
    let ask = async {
        let mut stream = tokio::net::TcpStream::connect((name, address.port)).await.ok()?;
        if address.secure {
            return Some(true);
        }
        let host = if address.host.contains(':') { format!("[{}]", address.host) } else { address.host.clone() };
        let request = format!("GET {} HTTP/1.0\r\nHost: {host}:{}\r\nConnection: close\r\n\r\n", address.path, address.port);
        stream.write_all(request.as_bytes()).await.ok()?;
        let mut head = [0u8; 5];
        stream.read_exact(&mut head).await.ok()?;
        Some(&head == b"HTTP/")
    };
    matches!(tokio::time::timeout(PROBE_TIMEOUT, ask).await, Ok(Some(true)))
}

/// Whether nothing listens on `port` on this computer: it can be taken on 127.0.0.1 and nothing
/// answers on ::1 (a server on `localhost` may hold only one of the two).
pub async fn free(port: u16) -> bool {
    if port == 0 {
        return false;
    }
    if std::net::TcpListener::bind(("127.0.0.1", port)).is_err() {
        return false;
    }
    let ipv6 = tokio::time::timeout(Duration::from_millis(300), tokio::net::TcpStream::connect(("::1", port))).await;
    !matches!(ipv6, Ok(Ok(_)))
}

/// A port nothing listens on, chosen by the system.
pub async fn any_free() -> Option<u16> {
    for _ in 0..20 {
        let port = std::net::TcpListener::bind(("127.0.0.1", 0)).ok()?.local_addr().ok()?.port();
        if free(port).await {
            return Some(port);
        }
    }
    None
}

/// The processes listening on `port` (`lsof`); empty when none or when `lsof` is missing.
pub async fn listeners(port: u16) -> Vec<u32> {
    let output = tokio::process::Command::new("lsof").args(["-nP", &format!("-iTCP:{port}"), "-sTCP:LISTEN", "-t"]).stdin(std::process::Stdio::null()).output().await;
    let Ok(output) = output else { return Vec::new() };
    let mut pids: Vec<u32> = String::from_utf8_lossy(&output.stdout).lines().filter_map(|line| line.trim().parse::<u32>().ok()).collect();
    pids.sort_unstable();
    pids.dedup();
    pids
}

/// Ask `pid` to stop (SIGTERM), then end it (SIGKILL) when it is still there after two seconds.
pub async fn end(pid: u32) {
    let pid = pid.to_string();
    let _ = tokio::process::Command::new("kill").args(["-TERM", &pid]).output().await;
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let alive = tokio::process::Command::new("kill").args(["-0", &pid]).output().await.is_ok_and(|output| output.status.success());
        if !alive {
            return;
        }
    }
    let _ = tokio::process::Command::new("kill").args(["-KILL", &pid]).output().await;
}
