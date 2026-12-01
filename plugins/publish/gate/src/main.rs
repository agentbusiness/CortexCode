//! `cx-gate`: who may see a site on the person's own server, in front of any app without a change
//! to it (`docs/BUILDER-PLAN.md` 8.6). It runs next to the apps on the server's Docker network
//! (`cortex-gate:9180`), behind Caddy:
//!
//! - `GET /_cx/check`: Caddy's `forward_auth` asks it for every request of a site that is not open
//!   to anyone. A valid cookie passes (200, with `X-Cx-User`, which Caddy copies to the app's
//!   request); otherwise the answer Caddy returns to the visitor: the password form for a site
//!   with a password, "this site is private" for one with invitations. Caddy removes identity
//!   headers a visitor sends before it asks.
//! - `GET|POST /_cx/login`: the password form; a right password sets a signed cookie.
//! - `GET /_cx/invite/<id>.<until_ms>.<signature>`: an invitation link, exchanged for a cookie that
//!   ends with it, unless it was taken back.
//! - `GET /_cx/ask?domain=`: Caddy's on-demand TLS question: 200 when a site lists the domain.
//!
//! Which site a request is for comes from `X-Cx-Site`, set by Caddy itself (never the visitor's:
//! Caddy removes it first). A site's settings are files the publish plugin writes over SSH, read
//! on every request (small, so a change applies at once): `<CX_GATE_DIR>/sites/<site>/mode`
//! (`anyone`, `password`, `invited`, `mesh`), `password` (an Argon2 hash), `key` (hex, the key
//! that signs invitations and cookies), `revoked` (taken-back invitation ids), `domains`. Anything
//! missing or unreadable keeps the site closed.
//!
//! A cookie is `<subject>.<expires_ms>.<signature>`, signed over the site, its mode, the subject,
//! the end and the start of the password's hash: changing the mode or the password ends every
//! cookie given before.

use argon2::{Argon2, PasswordHash, PasswordVerifier};
use axum::Router;
use axum::extract::{Form, Path, Query};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use hmac::{Hmac, Mac};
use serde::Deserialize;
use sha2::Sha256;
use std::collections::HashMap;
use std::path::PathBuf;

const COOKIE: &str = "cx_gate";
/// The longest a cookie lasts.
const COOKIE_DAYS: u64 = 30;

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|elapsed| elapsed.as_millis() as u64).unwrap_or(0)
}

fn root() -> PathBuf {
    PathBuf::from(std::env::var("CX_GATE_DIR").unwrap_or_else(|_| "/gate".to_owned()))
}

/// A site's name from Caddy's header: letters, digits and dashes only.
fn site_of(headers: &HeaderMap) -> Option<String> {
    let site = headers.get("x-cx-site")?.to_str().ok()?.trim().to_owned();
    (!site.is_empty() && site.len() <= 80 && site.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')).then_some(site)
}

/// One site's settings, read now.
struct Site {
    name: String,
    mode: String,
    key: Vec<u8>,
    password: Option<String>,
    revoked: Vec<String>,
}

fn read(site: &str, file: &str) -> Option<String> {
    std::fs::read_to_string(root().join("sites").join(site).join(file)).ok().map(|text| text.trim().to_owned())
}

fn load(name: &str) -> Option<Site> {
    let mode = read(name, "mode")?;
    let key = hex::decode(read(name, "key")?).ok().filter(|key| key.len() >= 16)?;
    Some(Site {
        name: name.to_owned(),
        mode,
        key,
        password: read(name, "password").filter(|hash| !hash.is_empty()),
        revoked: read(name, "revoked").unwrap_or_default().lines().map(str::trim).filter(|line| !line.is_empty()).map(str::to_owned).collect(),
    })
}

fn mac(key: &[u8], message: &str) -> Option<Hmac<Sha256>> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).ok()?;
    mac.update(message.as_bytes());
    Some(mac)
}

fn sign(key: &[u8], message: &str) -> String {
    mac(key, message).map(|mac| hex::encode(mac.finalize().into_bytes())).unwrap_or_default()
}

/// Constant-time check of a hex signature.
fn verify(key: &[u8], message: &str, signature: &str) -> bool {
    let Ok(bytes) = hex::decode(signature) else { return false };
    mac(key, message).is_some_and(|mac| mac.verify_slice(&bytes).is_ok())
}

impl Site {
    /// What a cookie signs: the site, its mode, the subject, the end, the password's hash's start.
    fn cookie_message(&self, subject: &str, expires: u64) -> String {
        let password: String = self.password.as_deref().unwrap_or("").chars().take(24).collect();
        format!("cookie|{}|{}|{subject}|{expires}|{password}", self.name, self.mode)
    }

    fn cookie(&self, subject: &str, expires: u64) -> String {
        format!("{subject}.{expires}.{}", sign(&self.key, &self.cookie_message(subject, expires)))
    }

    /// The subject of a valid cookie.
    fn subject(&self, headers: &HeaderMap) -> Option<String> {
        let value = cookie(headers, COOKIE)?;
        let mut parts = value.rsplitn(3, '.');
        let (signature, expires, subject) = (parts.next()?, parts.next()?, parts.next()?);
        let expires: u64 = expires.parse().ok()?;
        if expires < now_ms() || !verify(&self.key, &self.cookie_message(subject, expires), signature) {
            return None;
        }
        match subject.strip_prefix("invite:") {
            Some(id) if self.mode != "invited" || self.revoked.iter().any(|revoked| revoked == id) => None,
            Some(_) => Some(subject.to_owned()),
            None if subject == "password" && self.mode == "password" => Some(subject.to_owned()),
            None => None,
        }
    }

    fn set_cookie(&self, subject: &str, expires: u64) -> HeaderValue {
        let max_age = expires.saturating_sub(now_ms()) / 1000;
        HeaderValue::from_str(&format!("{COOKIE}={}; Path=/; Max-Age={max_age}; HttpOnly; Secure; SameSite=Lax", self.cookie(subject, expires))).unwrap_or(HeaderValue::from_static(""))
    }
}

fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers.get_all(header::COOKIE).iter().filter_map(|value| value.to_str().ok()).flat_map(|value| value.split(';')).find_map(|pair| {
        let (key, value) = pair.trim().split_once('=')?;
        (key == name).then(|| value.to_owned())
    })
}

/// A relative path on the same site, or `/`.
fn safe_next(next: &str) -> String {
    if next.starts_with('/') && !next.starts_with("//") && !next.starts_with("/\\") && !next.contains(['\r', '\n']) { next.to_owned() } else { "/".to_owned() }
}

fn encode(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn page(status: StatusCode, title: &str, body: &str) -> Response {
    let html = format!(
        "<!doctype html><html lang=en><meta charset=utf-8><meta name=viewport content=\"width=device-width,initial-scale=1\"><meta name=robots content=noindex><title>{title}</title>\
<style>body{{font:16px/1.5 system-ui,sans-serif;margin:0;display:grid;place-items:center;min-height:100vh;background:#f6f5f2;color:#1b1b1b}}main{{max-width:22rem;padding:2rem}}h1{{font-size:1.25rem;font-weight:600;margin:0 0 .75rem}}input{{font:inherit;width:100%;box-sizing:border-box;padding:.6rem .7rem;border:1px solid #bbb;border-radius:6px;margin:.25rem 0 .75rem}}button{{font:inherit;padding:.6rem 1rem;border:0;border-radius:6px;background:#1b1b1b;color:#fff;cursor:pointer}}.err{{color:#a12}}@media(prefers-color-scheme:dark){{body{{background:#161616;color:#eee}}input{{background:#222;color:#eee;border-color:#444}}button{{background:#eee;color:#111}}}}</style>\
<main>{body}</main></html>"
    );
    let mut response = (status, html).into_response();
    response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn closed() -> Response {
    page(StatusCode::SERVICE_UNAVAILABLE, "Not available", "<h1>Not available</h1><p>This site is not set up yet.</p>")
}

fn login_form(next: &str, wrong: bool) -> Response {
    let message = if wrong { "<p class=err>That is not the password.</p>" } else { "" };
    let status = if wrong { StatusCode::UNAUTHORIZED } else { StatusCode::OK };
    page(
        status,
        "Password",
        &format!(
            "<h1>This site has a password</h1>{message}<form method=post action=\"/_cx/login\"><label for=p>Password</label><input id=p name=password type=password autocomplete=current-password autofocus required><input type=hidden name=next value=\"{}\"><button type=submit>Open</button></form>",
            escape(next)
        ),
    )
}

/// Members of the person's mesh pass with their key (later: section 8.3/8.5 of the plan).
fn mesh_member(_headers: &HeaderMap) -> Option<String> {
    None
}

async fn check(headers: HeaderMap) -> Response {
    let Some(name) = site_of(&headers) else { return closed() };
    let Some(site) = load(&name) else { return closed() };
    if site.mode == "anyone" {
        return StatusCode::OK.into_response();
    }
    let user = if site.mode == "mesh" { mesh_member(&headers) } else { site.subject(&headers) };
    if let Some(user) = user {
        let mut response = StatusCode::OK.into_response();
        if let Ok(value) = HeaderValue::from_str(&user) {
            response.headers_mut().insert("x-cx-user", value);
        }
        return response;
    }
    match site.mode.as_str() {
        "password" => {
            let uri = headers.get("x-forwarded-uri").and_then(|value| value.to_str().ok()).unwrap_or("/");
            let mut response = StatusCode::FOUND.into_response();
            if let Ok(location) = HeaderValue::from_str(&format!("/_cx/login?next={}", encode(&safe_next(uri)))) {
                response.headers_mut().insert(header::LOCATION, location);
            }
            response
        }
        "invited" => page(StatusCode::FORBIDDEN, "Private", "<h1>This site is private</h1><p>Open it with the invitation link you were sent. A link that no longer works was taken back or has ended: ask for a new one.</p>"),
        "mesh" => page(StatusCode::FORBIDDEN, "Private", "<h1>This site is private</h1><p>It is open to the members of its owner's mesh only.</p>"),
        _ => closed(),
    }
}

#[derive(Deserialize)]
struct NextQuery {
    #[serde(default)]
    next: String,
}

async fn login_page(headers: HeaderMap, Query(query): Query<NextQuery>) -> Response {
    let Some(name) = site_of(&headers) else { return closed() };
    let Some(site) = load(&name) else { return closed() };
    if site.mode != "password" {
        return redirect(&safe_next(&query.next), None);
    }
    login_form(&safe_next(&query.next), false)
}

#[derive(Deserialize)]
struct LoginForm {
    password: String,
    #[serde(default)]
    next: String,
}

fn redirect(to: &str, cookie: Option<HeaderValue>) -> Response {
    let mut response = StatusCode::SEE_OTHER.into_response();
    if let Ok(location) = HeaderValue::from_str(to) {
        response.headers_mut().insert(header::LOCATION, location);
    }
    if let Some(cookie) = cookie {
        response.headers_mut().insert(header::SET_COOKIE, cookie);
    }
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn login(headers: HeaderMap, Form(form): Form<LoginForm>) -> Response {
    let Some(name) = site_of(&headers) else { return closed() };
    let Some(site) = load(&name) else { return closed() };
    let next = safe_next(&form.next);
    if site.mode != "password" {
        return redirect(&next, None);
    }
    let Some(hash) = site.password.clone() else { return closed() };
    let password = form.password;
    // Argon2 is slow on purpose; it runs off the async threads.
    let right = tokio::task::spawn_blocking(move || PasswordHash::new(&hash).is_ok_and(|parsed| Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok())).await.unwrap_or(false);
    if !right {
        return login_form(&next, true);
    }
    let expires = now_ms() + COOKIE_DAYS * 86_400_000;
    redirect(&next, Some(site.set_cookie("password", expires)))
}

async fn invite(headers: HeaderMap, Path(token): Path<String>) -> Response {
    let Some(name) = site_of(&headers) else { return closed() };
    let Some(site) = load(&name) else { return closed() };
    let refused = || page(StatusCode::FORBIDDEN, "Link not valid", "<h1>This link does not open the site</h1><p>It was taken back or has ended. Ask the person who sent it for a new one.</p>");
    let mut parts = token.splitn(3, '.');
    let (Some(id), Some(until), Some(signature)) = (parts.next(), parts.next(), parts.next()) else { return refused() };
    let Ok(until) = until.parse::<u64>() else { return refused() };
    if site.mode != "invited" || until < now_ms() || site.revoked.iter().any(|revoked| revoked == id) || !verify(&site.key, &format!("invite|{id}|{until}"), signature) {
        return refused();
    }
    let expires = until.min(now_ms() + COOKIE_DAYS * 86_400_000);
    redirect("/", Some(site.set_cookie(&format!("invite:{id}"), expires)))
}

async fn ask(Query(query): Query<HashMap<String, String>>) -> StatusCode {
    let Some(domain) = query.get("domain").map(|domain| domain.trim().trim_end_matches('.').to_ascii_lowercase()) else { return StatusCode::BAD_REQUEST };
    let Ok(entries) = std::fs::read_dir(root().join("sites")) else { return StatusCode::NOT_FOUND };
    for entry in entries.flatten() {
        let Ok(text) = std::fs::read_to_string(entry.path().join("domains")) else { continue };
        if text.lines().any(|line| line.trim().eq_ignore_ascii_case(&domain)) {
            return StatusCode::OK;
        }
    }
    StatusCode::NOT_FOUND
}

#[tokio::main]
async fn main() {
    let listen = std::env::var("CX_GATE_LISTEN").unwrap_or_else(|_| "0.0.0.0:9180".to_owned());
    let app = Router::new()
        .route("/_cx/check", get(check))
        .route("/_cx/login", get(login_page).post(login))
        .route("/_cx/invite/{token}", get(invite))
        .route("/_cx/ask", get(ask));
    let listener = match tokio::net::TcpListener::bind(&listen).await {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("cx-gate: cannot listen on {listen}: {error}");
            std::process::exit(1);
        }
    };
    if let Err(error) = axum::serve(listener, app).await {
        eprintln!("cx-gate: {error}");
        std::process::exit(1);
    }
}
