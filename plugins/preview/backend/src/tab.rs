//! The preview's browser tab (`browser@1`, called by method name: the browser runs with the
//! CortexCode window and may be away): opened in the background once the preview is ready, owned by
//! `preview:<preview_id>`, brought back to its last route after a restart, and watched for what
//! goes wrong in the page.
//!
//! The browser keeps each tab's console and network history and answers it on request
//! (`browser.console`, `browser.network`); it pushes neither. So while the preview is ready the tab
//! is read every two seconds and only what is new is reported: console entries newer than the
//! last one seen, network entries past the last one seen (by their place in the history, the part
//! the bounded history dropped counted). The framework's error screen is read from the page
//! (`vite-error-overlay`, Next's `nextjs-portal`, webpack's overlay frame) with `browser.eval`.

use crate::frame::{Frame, absent};
use cc_protocol::contracts::browser::{ConsoleResult, NetworkResult};
use cc_protocol::contracts::now_ms;
use cc_protocol::contracts::preview::{PreviewEvent, event_kinds};
use cc_protocol::parse_params;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// Between two reads of the tab.
pub const POLL: Duration = Duration::from_secs(2);
/// After the browser was away, before it is asked again.
const AWAY_PAUSE: Duration = Duration::from_secs(10);

/// What the page shows, read in one evaluation: its route and the framework's error screen.
const PAGE_STATE: &str = r#"(() => {
  const text = (node) => (node && (node.innerText || node.textContent) || '').trim();
  let overlay = null;
  const vite = document.querySelector('vite-error-overlay');
  if (vite && vite.shadowRoot) {
    const root = vite.shadowRoot;
    const message = text(root.querySelector('.message-body')) || text(root.querySelector('.message'));
    const file = text(root.querySelector('.file'));
    const frame = text(root.querySelector('.frame'));
    overlay = { text: [message, frame].filter(Boolean).join('\n'), source: file || null };
  }
  const next = !overlay && document.querySelector('nextjs-portal');
  if (next && next.shadowRoot) {
    const root = next.shadowRoot;
    const dialog = root.querySelector('[data-nextjs-dialog]') || root.querySelector('[data-nextjs-dialog-content]');
    const toast = root.querySelector('[data-nextjs-toast]');
    const said = text(dialog) || (toast ? text(toast) + ' (the error screen is folded; open it to read the error)' : '');
    if (said) overlay = { text: said, source: null };
  }
  const webpack = !overlay && document.querySelector('#webpack-dev-server-client-overlay');
  if (webpack && webpack.contentDocument && webpack.contentDocument.body) {
    const said = text(webpack.contentDocument.body);
    if (said) overlay = { text: said, source: null };
  }
  return { route: location.pathname + location.search + location.hash, href: location.href, overlay };
})()"#;

/// The tab of one preview and what was read of it.
#[derive(Default)]
pub struct Tab {
    pub tab_id: Option<String>,
    /// The route it showed last (`/settings?tab=2`).
    pub route: Option<String>,
    console_since: u64,
    console_at_since: HashSet<String>,
    /// Network entries before this place were all final and reported.
    network_next: u64,
    /// Final entries past `network_next` already reported.
    network_done: HashSet<u64>,
    overlay: Option<String>,
    last_read: Option<Instant>,
    away_until: Option<Instant>,
}

fn text_of(value: &Value, name: &str) -> String {
    value.get(name).and_then(Value::as_str).unwrap_or_default().to_owned()
}

impl Tab {
    /// A tab kept from an earlier run of the plugin.
    pub fn kept(tab_id: Option<String>, route: Option<String>) -> Tab {
        Tab { tab_id, route, ..Tab::default() }
    }

    /// Whether the browser was away a moment ago (asked again after a pause).
    fn resting(&self) -> bool {
        self.away_until.is_some_and(|until| Instant::now() < until)
    }

    fn away(&mut self) {
        self.away_until = Some(Instant::now() + AWAY_PAUSE);
    }

    /// What is read of a new page starts over.
    fn fresh_page(&mut self) {
        self.console_since = now_ms();
        self.console_at_since.clear();
        self.network_next = 0;
        self.network_done.clear();
        self.overlay = None;
    }

    /// Show `url` in the tab: the tab kept goes to it (at its last route when `keep_route`), or a new
    /// background tab opens. False when the browser is away.
    pub async fn show(&mut self, frame: &Frame, preview_id: &str, url: &str, keep_route: bool) -> bool {
        if self.resting() {
            return false;
        }
        let target = match (&self.route, keep_route) {
            (Some(route), true) => crate::net::with_route(url, route),
            _ => url.to_owned(),
        };
        if let Some(tab_id) = self.tab_id.clone() {
            match frame.call("browser.navigate", json!({ "tab_id": tab_id, "url": target })).await {
                Ok(_) => {
                    self.fresh_page();
                    return true;
                }
                Err(error) if absent(&error) => {
                    self.away();
                    return false;
                }
                // The tab was closed: a new one.
                Err(_) => self.tab_id = None,
            }
        }
        let params = json!({ "url": target, "background": true, "owner": format!("preview:{preview_id}") });
        match frame.call("browser.open", params).await {
            Ok(tab) => {
                let tab_id = text_of(&tab, "tab_id");
                if tab_id.is_empty() {
                    self.away();
                    return false;
                }
                self.tab_id = Some(tab_id);
                self.fresh_page();
                true
            }
            Err(error) => {
                if !absent(&error) {
                    tracing::warn!("preview: the tab for {preview_id} did not open: {}", error.message);
                }
                self.away();
                false
            }
        }
    }

    /// Close the tab; one already gone is fine.
    pub async fn close(&mut self, frame: &Frame) {
        if let Some(tab_id) = self.tab_id.take() {
            let _ = frame.call("browser.close", json!({ "tab_id": tab_id })).await;
        }
    }

    /// Whether a read is due.
    pub fn due(&self) -> bool {
        self.tab_id.is_some() && !self.resting() && self.last_read.is_none_or(|last| last.elapsed() >= POLL)
    }

    /// Read the tab: what went wrong since the last read. The route is kept.
    pub async fn read(&mut self, frame: &Frame) -> Vec<PreviewEvent> {
        self.last_read = Some(Instant::now());
        let Some(tab_id) = self.tab_id.clone() else { return Vec::new() };
        let mut events = Vec::new();

        match frame.call("browser.eval", json!({ "tab_id": tab_id, "expression": PAGE_STATE })).await {
            Ok(answer) => {
                let state = answer.get("value").cloned().unwrap_or(Value::Null);
                let href = text_of(&state, "href");
                let route = text_of(&state, "route");
                // A page of the server (not the browser's error page) gives the route to come back to.
                if href.starts_with("http") && !route.is_empty() {
                    self.route = Some(route);
                }
                match state.get("overlay").filter(|overlay| overlay.is_object()) {
                    Some(overlay) => {
                        let said = text_of(overlay, "text");
                        if !said.is_empty() && self.overlay.as_deref() != Some(said.as_str()) {
                            let source = Some(text_of(overlay, "source")).filter(|source| !source.is_empty());
                            events.push(PreviewEvent { seq: 0, at_ms: now_ms(), kind: event_kinds::OVERLAY.to_owned(), text: said.clone(), url: Some(href.clone()).filter(|href| !href.is_empty()), source });
                            self.overlay = Some(said);
                        }
                    }
                    None => self.overlay = None,
                }
            }
            Err(error) if absent(&error) => {
                self.away();
                return events;
            }
            Err(error) if error.code == cc_protocol::codes::NOT_FOUND => {
                // The person closed the tab: the next ready shows a new one.
                self.tab_id = None;
                return events;
            }
            Err(_) => {}
        }

        if let Ok(console) = frame.call("browser.console", json!({ "tab_id": tab_id, "since_ms": self.console_since })).await.and_then(parse_params::<ConsoleResult>) {
            let mut newest = self.console_since;
            let mut at_newest: HashSet<String> = HashSet::new();
            for message in console.messages {
                if message.ts_ms < self.console_since || (message.ts_ms == self.console_since && self.console_at_since.contains(&message.text)) {
                    continue;
                }
                if message.ts_ms > newest {
                    newest = message.ts_ms;
                    at_newest.clear();
                }
                if message.ts_ms == newest {
                    at_newest.insert(message.text.clone());
                }
                if message.level != "error" {
                    continue;
                }
                let kind = if message.source.as_deref() == Some("exception") { event_kinds::EXCEPTION } else { event_kinds::CONSOLE_ERROR };
                events.push(PreviewEvent { seq: 0, at_ms: message.ts_ms, kind: kind.to_owned(), text: message.text, url: None, source: None });
            }
            if newest > self.console_since {
                self.console_since = newest;
                self.console_at_since = at_newest;
            } else {
                self.console_at_since.extend(at_newest);
            }
        }

        if let Ok(network) = frame.call("browser.network", json!({ "tab_id": tab_id })).await.and_then(parse_params::<NetworkResult>) {
            let first = network.omitted;
            let total = first + network.entries.len() as u64;
            // The history started over (a new page): read it from its start.
            if total < self.network_next {
                self.network_next = first;
                self.network_done.clear();
            }
            let mut contiguous = true;
            for (offset, entry) in network.entries.iter().enumerate() {
                let place = first + offset as u64;
                if place < self.network_next || self.network_done.contains(&place) {
                    continue;
                }
                let finished = entry.status.is_some() || entry.failed.is_some();
                if !finished {
                    contiguous = false;
                    continue;
                }
                if contiguous {
                    self.network_next = place + 1;
                } else {
                    self.network_done.insert(place);
                }
                let noise = entry.url.ends_with("/favicon.ico") || entry.failed.as_deref().is_some_and(|reason| reason.contains("ERR_ABORTED"));
                if noise {
                    continue;
                }
                if let Some(reason) = entry.failed.as_deref().filter(|reason| !reason.is_empty()) {
                    events.push(PreviewEvent {
                        seq: 0,
                        at_ms: now_ms(),
                        kind: event_kinds::REQUEST_FAILED.to_owned(),
                        text: format!("{} {} got no answer: {reason}", entry.method, entry.url),
                        url: Some(entry.url.clone()),
                        source: None,
                    });
                } else if let Some(status) = entry.status.filter(|status| *status >= 400) {
                    events.push(PreviewEvent {
                        seq: 0,
                        at_ms: now_ms(),
                        kind: event_kinds::HTTP_ERROR.to_owned(),
                        text: format!("{} {} answered {status}", entry.method, entry.url),
                        url: Some(entry.url.clone()),
                        source: None,
                    });
                }
            }
            self.network_done.retain(|place| *place >= self.network_next);
        }
        events
    }
}
