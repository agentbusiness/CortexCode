//! Who may see a site, checked here in front of it: the publish gate's rules and formats
//! (`plugins/publish/backend/src/access.rs`, `contracts::mesh::SiteAccess`), so a site behaves
//! the same behind the gateway as behind the gate on a person's own server.
//!
//! - **anyone**: open.
//! - **password**: `/_cx/login` asks for it; it is checked against its Argon2id hash (PHC form),
//!   then a cookie `cx_pass=<until_ms>.<hmac>` (HMAC-SHA256 with the gateway's secret over
//!   `pass|<site>|<until_ms>|<hash of the password hash>`, so a new password ends every cookie)
//!   lets the browser in for 30 days.
//! - **invited**: `/_cx/invite/<id>.<until_ms>.<hmac>`, the HMAC with the site's key over
//!   `invite|<id>|<until_ms>`; a valid link whose id is not taken back becomes the cookie
//!   `cx_inv=<the same token>`, checked the same way on every request, ending with the link.
//! - **mesh**: members pass with their key, which a browser does not have: refused here.

use crate::http::{Reply, Request};
use cc_protocol::contracts::mesh::SiteAccess;
use cc_protocol::contracts::now_ms;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

const PASS_COOKIE: &str = "cx_pass";
const INVITE_COOKIE: &str = "cx_inv";
const PASS_DAYS: u64 = 30;

fn sign(key: &[u8], message: &str) -> String {
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(key) else { return String::new() };
    mac.update(message.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

/// Constant-time comparison of two hex signatures.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn pass_message(site: &str, until_ms: u64, password_hash: &str) -> String {
    format!("pass|{site}|{until_ms}|{}", hex::encode(Sha256::digest(password_hash.as_bytes())))
}

/// An invitation token that holds: `<id>.<until_ms>.<signature>`.
fn invite_ok(access: &SiteAccess, token: &str) -> Option<u64> {
    let key = hex::decode(access.key.as_deref()?).ok()?;
    let mut parts = token.splitn(3, '.');
    let (id, until, signature) = (parts.next()?, parts.next()?, parts.next()?);
    let until_ms: u64 = until.parse().ok()?;
    if until_ms <= now_ms() || access.revoked.iter().any(|revoked| revoked == id) {
        return None;
    }
    same(&sign(&key, &format!("invite|{id}|{until_ms}")), signature).then_some(until_ms)
}

const LOGIN_PAGE: &str = "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>Password</title><style>body{font:16px system-ui,sans-serif;display:grid;place-items:center;min-height:90vh;margin:0 16px}form{display:grid;gap:12px;max-width:320px;width:100%}input,button{font:inherit;padding:10px 12px;border-radius:8px;border:1px solid #888}button{cursor:pointer}</style></head><body><form method=\"post\" action=\"/_cx/login\"><label for=\"p\">This site asks for a password.</label><input id=\"p\" name=\"password\" type=\"password\" autocomplete=\"current-password\" autofocus required><button type=\"submit\">Open</button>__WRONG__</form></body></html>";

/// What the gate does with a request: let it through, or answer it.
pub async fn check(secret: &[u8], site: &str, access: &SiteAccess, request: &Request, body: &[u8]) -> Option<Reply> {
    match access.mode.as_str() {
        "" | "anyone" => None,
        "mesh" => Some(Reply::text(403, "This site is shared with its owner's own computers only.")),
        "password" => {
            let Some(password_hash) = access.password_hash.as_deref() else { return Some(Reply::text(403, "This site has no password set yet.")) };
            if request.path() == "/_cx/login" {
                if request.method == "POST" {
                    let given = form_value(body, "password").unwrap_or_default();
                    // Argon2 is slow on purpose: off the async workers, so one login never holds
                    // up other visitors.
                    let stored = password_hash.to_owned();
                    let fits = tokio::task::spawn_blocking(move || {
                        argon2::PasswordHash::new(&stored).is_ok_and(|parsed| {
                            use argon2::PasswordVerifier;
                            argon2::Argon2::default().verify_password(given.as_bytes(), &parsed).is_ok()
                        })
                    })
                    .await
                    .unwrap_or(false);
                    if !fits {
                        return Some(Reply::html(200, LOGIN_PAGE.replace("__WRONG__", "<p>That is not the password.</p>")));
                    }
                    let until_ms = now_ms() + PASS_DAYS * 86_400_000;
                    let cookie = format!("{PASS_COOKIE}={until_ms}.{}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age={}", sign(secret, &pass_message(site, until_ms, password_hash)), PASS_DAYS * 86_400);
                    return Some(Reply::redirect("/").with_header("Set-Cookie", cookie));
                }
                return Some(Reply::html(200, LOGIN_PAGE.replace("__WRONG__", "")));
            }
            let held = request.cookie(PASS_COOKIE).and_then(|value| value.split_once('.').map(|(until, signature)| (until.to_owned(), signature.to_owned())));
            let fits = held.is_some_and(|(until, signature)| until.parse::<u64>().is_ok_and(|until_ms| until_ms > now_ms() && same(&sign(secret, &pass_message(site, until_ms, password_hash)), &signature)));
            if fits { None } else { Some(Reply::redirect("/_cx/login")) }
        }
        "invited" => {
            if let Some(token) = request.path().strip_prefix("/_cx/invite/") {
                return Some(match invite_ok(access, token) {
                    Some(until_ms) => {
                        let seconds = until_ms.saturating_sub(now_ms()) / 1000;
                        Reply::redirect("/").with_header("Set-Cookie", format!("{INVITE_COOKIE}={token}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age={seconds}"))
                    }
                    None => Reply::text(403, "This invitation does not work any more. Ask for a new one."),
                });
            }
            let fits = request.cookie(INVITE_COOKIE).is_some_and(|token| invite_ok(access, token).is_some());
            if fits { None } else { Some(Reply::text(403, "This site is open to invited people. Open the link you were sent.")) }
        }
        _ => Some(Reply::text(403, "This site is not open.")),
    }
}

/// One field of a URL-encoded form.
fn form_value(body: &[u8], name: &str) -> Option<String> {
    let text = std::str::from_utf8(body).ok()?;
    text.split('&').filter_map(|pair| pair.split_once('=')).find(|(key, _)| *key == name).map(|(_, value)| crate::http::percent_decode(&value.replace('+', " ")))
}
