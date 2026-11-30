//! The built-in browser, called by method name through the frame (`browser@1`): background tabs at
//! a screen's size, for pictures of parts, measuring and capture. The browser runs with the
//! CortexCode window; when it is not there every call here fails as `unavailable` and the caller
//! goes on without pictures or says so.

use crate::frame::Frame;
use cc_protocol::{RpcError, codes};
use serde_json::{Value, json};
use std::time::Duration;

/// How long a page may take to finish loading, in steps of 100 ms.
const READY_STEPS: u32 = 100;

fn text(value: &Value, name: &str) -> String {
    value.get(name).and_then(Value::as_str).unwrap_or_default().to_owned()
}

/// Open `url` in a background tab of the session at `width` x `height` CSS pixels
/// (`browser.open {background: true, width, height}`: the page's first layout is already at that
/// size) and wait until the page has loaded. Answers the tab's id; close it with [`close`].
pub async fn open(frame: &Frame, url: &str, session_id: Option<&str>, width: u32, height: u32) -> Result<String, RpcError> {
    let mut params = json!({ "url": url, "background": true, "width": width.max(1), "height": height.max(1) });
    if let Some(session) = session_id.filter(|session| !session.is_empty()) {
        params["session_id"] = json!(session);
    }
    let tab = frame.call("browser.open", params).await.map_err(|error| {
        if crate::frame::absent(&error) {
            RpcError::new(codes::UNAVAILABLE, format!("the built-in browser is not running ({}). Open the CortexCode window and try again.", error.message))
        } else {
            error
        }
    })?;
    let tab_id = text(&tab, "tab_id");
    if tab_id.is_empty() {
        return Err(RpcError::internal("browser.open gave no tab id"));
    }
    if let Some(load_error) = tab.get("load_error").and_then(Value::as_str).filter(|reason| !reason.is_empty()) {
        close(frame, &tab_id).await;
        return Err(RpcError::new(codes::UNAVAILABLE, format!("the page {url} did not load: {load_error}. Check that it is being served, then try again.")));
    }
    for _ in 0..READY_STEPS {
        match frame.call("browser.eval", json!({ "tab_id": tab_id, "expression": "document.readyState === 'complete' && (!document.fonts || document.fonts.status === 'loaded')" })).await {
            Ok(answer) if answer.get("value").and_then(Value::as_bool) == Some(true) => break,
            Ok(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            Err(error) => {
                close(frame, &tab_id).await;
                return Err(error);
            }
        }
    }
    Ok(tab_id)
}

/// Close a tab; a tab that is already gone is fine.
pub async fn close(frame: &Frame, tab_id: &str) {
    let _ = frame.call("browser.close", json!({ "tab_id": tab_id })).await;
}

/// A PNG of the tab's page, written by the browser; its path.
pub async fn screenshot(frame: &Frame, tab_id: &str) -> Result<String, RpcError> {
    let shot = frame.call("browser.screenshot", json!({ "tab_id": tab_id })).await?;
    let path = text(&shot, "path");
    if path.is_empty() { Err(RpcError::internal("browser.screenshot gave no path")) } else { Ok(path) }
}

/// A picture of one part of the page in the tab (`browser.view` on `[data-cx="<part>"]`): the
/// file's path and its size in pixels. The tab was opened for `session_id`; the view is asked for
/// in that session's name, as the browser requires.
pub async fn view_part(frame: &Frame, tab_id: &str, session_id: &str, part: &str) -> Result<(String, u32, u32), RpcError> {
    let selector = format!("[data-cx=\"{part}\"]");
    let scroll = format!("(() => {{ const el = document.querySelector('[data-cx=\"{part}\"]'); if (el) el.scrollIntoView({{ block: 'center', inline: 'center' }}); return !!el; }})()");
    let found = frame.call("browser.eval", json!({ "tab_id": tab_id, "expression": scroll })).await?;
    if found.get("value").and_then(Value::as_bool) != Some(true) {
        return Err(RpcError::not_found(format!("the page has no part `{part}`")));
    }
    let view = frame.call("browser.view", json!({ "tab_id": tab_id, "target": selector, "_command_session": session_id })).await?;
    let path = text(&view, "path");
    if path.is_empty() {
        return Err(RpcError::internal("browser.view gave no path"));
    }
    let side = |name: &str| view.get(name).and_then(Value::as_u64).unwrap_or(0) as u32;
    Ok((path, side("width"), side("height")))
}

/// Standard base64 text as bytes (what the browser's debugging interface returns for pictures and
/// PDFs); None when it is not base64.
pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let mut buffer = 0u32;
    let mut bits = 0u8;
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\n' | b'\r' | b' ' => continue,
            _ => return None,
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// Bytes as standard base64 text.
pub fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let group = (u32::from(chunk[0]) << 16) | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8) | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(ALPHABET[(group >> 18) as usize & 63] as char);
        out.push(ALPHABET[(group >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { ALPHABET[(group >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { ALPHABET[group as usize & 63] as char } else { '=' });
    }
    out
}
