//! What another computer's board and a guest's browser ask of this computer
//! (`docs/BUILDER-PLAN.md` 10.1-10.3; the shared service `design.boards`, `share.rs`), and how this
//! computer's board shows a member's.
//!
//! - **Boards shared with the mesh** (`design.boards.list` without a project): the mockups whose
//!   `board:<id>` the person shared (`mesh.share.set`, the Share menu's "Let my mesh see this")
//!   with the calling computer or with every member.
//! - **A comment from elsewhere** (`design.boards.comment.send`): the same comment record as one
//!   made here, its words led by who wrote it ("Ana: …", "Guest: …"; the caller the mesh stamped).
//! - **A guest's page** (`design.boards.page.read {mockup_id, path}`): the board's page, read
//!   only, for a browser that reaches this computer through the share gateway
//!   (`https://g-<token>.<domain>/<path>`): the page with the guest script (`board/guest.js`), the
//!   board's scripts a guest needs, each screen and its files. No editing tools, no `/call`: a
//!   guest's comment goes to the gateway's `/__cx/call` as `design.boards.comment.send`, which the
//!   mesh lets through only for the link's board and within its role.
//! - **Comments on a running app shared with the mesh** (`design.boards.live.comment.send
//!   {preview_id, comments}`): made on a member's view of an app of this computer; kept here as
//!   live comments of the app (with the crop the member took), then sent to this computer's newest
//!   conversation in the project as one message.
//! - **A member's board here**: the page server proxies a member's mockup through
//!   `mesh.service.call` (`member_call`), so this computer's own board page shows it, read only.
//!
//! Events: every `design.changed` is also published as [`BOARDS_CHANGED`] with `scope:
//! "board:<id>"`, the topic members follow (`mesh.follow {topics: ["design.boards."]}`).

use crate::live::{element_words, relative_file, source_lines};
use crate::service::{Core, new_id};
use cc_protocol::contracts::design::{CommentCreateParams, CommentResult, LiveComment, LiveSource, MockupListResult, PartBox, comment_states, topics};
use cc_protocol::contracts::now_ms;
use cc_protocol::contracts::service::PageFile;
use cc_protocol::{RpcError, codes, parse_params, to_value};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

/// `design.changed` again, with `scope: "board:<mockup id>"`, for members who follow the board.
pub const BOARDS_CHANGED: &str = topics::BOARDS_CHANGED;

/// The board files a guest's browser may load: the board, the comment mode, presence, the guest
/// script. The editing tools are not served to a guest.
const GUEST_FILES: &[&str] = &["board.css", "board.js", "comment.js", "presence.js", "guest.js"];

/// Who asked, as the mesh stamped it (`contracts::service::Caller`): `(node, name, from
/// elsewhere)`. A call made inside this app carries no caller.
fn caller_of(params: &Value) -> (String, String, bool) {
    let Some(caller) = params.get("caller") else { return (String::new(), String::new(), false) };
    let text = |name: &str| caller.get(name).and_then(Value::as_str).unwrap_or_default().trim().to_owned();
    let local = caller.get("local").and_then(Value::as_bool).unwrap_or(false);
    let name = text("name");
    let name = if name.is_empty() { "Someone on another computer".to_owned() } else { name };
    (text("node"), name, !local)
}

/// One comment on a running app as a member's window sends it.
#[derive(Deserialize)]
struct Received {
    #[serde(default)]
    route: String,
    #[serde(default)]
    device: Option<String>,
    #[serde(default)]
    landscape: bool,
    #[serde(default)]
    selector: String,
    #[serde(default)]
    text_hash: String,
    #[serde(default)]
    tag: String,
    #[serde(default)]
    source: Option<LiveSource>,
    #[serde(rename = "box", default)]
    part_box: PartBox,
    #[serde(default)]
    area: Option<PartBox>,
    text: String,
    #[serde(default)]
    steps: Vec<String>,
    /// A JPEG of the element, base64, taken on the member's view.
    #[serde(default)]
    crop: Option<String>,
}

#[derive(Deserialize)]
struct ReceiveParams {
    preview_id: String,
    comments: Vec<Received>,
}

#[derive(Deserialize)]
struct PageParams {
    mockup_id: String,
    #[serde(default)]
    path: String,
}

fn page_file(status: u16, content_type: &str, bytes: &[u8]) -> PageFile {
    PageFile { status, content_type: content_type.to_owned(), data: crate::browser::base64_encode(bytes) }
}

fn not_found() -> PageFile {
    page_file(404, "text/plain; charset=utf-8", b"Not on this board.")
}

impl Core {
    /// A call of the shared service of a member, through the mesh (`mesh.service.call`).
    pub async fn member_call(&self, node: &str, method: &str, params: Value) -> Result<Value, RpcError> {
        self.frame.call("mesh.service.call", json!({ "node": node, "method": method, "params": params })).await
    }

    /// `design.boards.list`: a project's mockups, or without one the boards shared with the caller.
    pub async fn boards_list(&self, params: Value) -> Result<Value, RpcError> {
        let project_id = params.get("project_id").and_then(Value::as_str).map(str::trim).unwrap_or_default().to_owned();
        if !project_id.is_empty() {
            return to_value(&MockupListResult { mockups: self.store.mockups(&project_id).await? });
        }
        let (node, _, remote) = caller_of(&params);
        let listed = match self.frame.call("mesh.share.list", json!({})).await {
            Ok(listed) => listed,
            // No mesh plugin: nothing is shared.
            Err(error) if matches!(error.code.as_str(), codes::UNKNOWN_METHOD | codes::UNAVAILABLE) => return to_value(&MockupListResult::default()),
            Err(error) => return Err(error),
        };
        let mut ids: Vec<String> = Vec::new();
        for share in listed.get("shares").and_then(Value::as_array).into_iter().flatten() {
            let scope = share.get("scope").and_then(Value::as_str).unwrap_or_default();
            let member = share.get("member").and_then(Value::as_str).unwrap_or_default();
            let Some(id) = scope.strip_prefix("board:") else { continue };
            // A share to one member is that member's; one to every member is everyone's.
            if remote && !member.is_empty() && member != node {
                continue;
            }
            if !ids.iter().any(|known| known == id) {
                ids.push(id.to_owned());
            }
        }
        let mut mockups = Vec::new();
        for id in ids {
            if let Ok(record) = self.store.mockup(&id).await {
                mockups.push(record.mockup);
            }
        }
        mockups.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms));
        to_value(&MockupListResult { mockups })
    }

    /// `design.boards.comment.send`: a comment of the caller's own; its words say who wrote it.
    pub async fn comment_from(&self, params: Value) -> Result<CommentResult, RpcError> {
        let (_, name, remote) = caller_of(&params);
        let mut p: CommentCreateParams = parse_params(params)?;
        if remote && !p.text.trim().is_empty() {
            p.text = format!("{name}: {}", p.text.trim());
        }
        self.comment_create(p).await
    }

    /// `design.boards.page.read`: one file of the board's read-only page for a guest.
    pub async fn page_read(&self, params: Value) -> Result<PageFile, RpcError> {
        let p: PageParams = parse_params(params)?;
        let record = match self.store.mockup(&p.mockup_id).await {
            Ok(record) => record,
            Err(error) if error.code == codes::NOT_FOUND => return Ok(page_file(404, "text/plain; charset=utf-8", b"This board is gone.")),
            Err(error) => return Err(error),
        };
        let path = p.path.trim().trim_start_matches('/');
        let path = path.split(['?', '#']).next().unwrap_or("");
        let segments: Vec<&str> = path.split('/').filter(|segment| !segment.is_empty()).collect();
        match segments.as_slice() {
            [] | ["index.html"] => {
                let page = crate::server::board_file("index.html").unwrap_or("");
                // The board in guest mode: it names its mockup, and its calls go to the gateway.
                let guest = format!(
                    "<script>window.__CX_GUEST__ = {{ mockup_id: {} }};</script>\n<script src=\"assets/guest.js\"></script>\n",
                    serde_json::to_string(&record.mockup.id).unwrap_or_else(|_| "\"\"".to_owned())
                );
                let page = match page.find("<script type=\"module\"") {
                    Some(at) => format!("{}{guest}{}", &page[..at], &page[at..]),
                    None => format!("{page}{guest}"),
                };
                let page = page.replace("<title>Design board</title>", &format!("<title>{} · Design</title>", crate::html::escape_text(&record.mockup.title)));
                Ok(page_file(200, "text/html; charset=utf-8", page.as_bytes()))
            }
            ["assets", file] if GUEST_FILES.contains(file) => match crate::server::board_file(file) {
                Some(content) => Ok(page_file(200, crate::files::mime_of(file), content.as_bytes())),
                None => Ok(not_found()),
            },
            ["screen", version, "assets", file] if crate::files::valid_file_name(file) => {
                let n = if *version == "latest" { Some(record.mockup.version) } else { version.parse::<u32>().ok() };
                let Some(n) = n.filter(|n| *n > 0 && *n <= record.mockup.version) else { return Ok(not_found()) };
                match self.files.asset(&record.mockup.id, n, file).and_then(|path| std::fs::read(path).ok()) {
                    Some(bytes) => Ok(page_file(200, crate::files::mime_of(file), &bytes)),
                    None => Ok(not_found()),
                }
            }
            ["screen", version, screen_id] if crate::files::valid_id(screen_id) => {
                let n = if *version == "latest" { None } else { version.parse::<u32>().ok() };
                if *version != "latest" && n.is_none() {
                    return Ok(not_found());
                }
                match self.screen_page(&record.mockup.id, screen_id, n).await {
                    Ok(page) => Ok(page_file(200, "text/html; charset=utf-8", page.as_bytes())),
                    Err(error) if error.code == codes::NOT_FOUND => Ok(not_found()),
                    Err(error) => Err(error),
                }
            }
            _ => Ok(not_found()),
        }
    }

    /// `design.boards.live.comment.send`: comments a member made on its view of an app of this
    /// computer, kept here and sent to this computer's conversation in the project.
    pub async fn live_comment_receive(self: &Arc<Self>, params: Value) -> Result<Value, RpcError> {
        let (_, name, remote) = caller_of(&params);
        let p: ReceiveParams = parse_params(params)?;
        let preview_id = p.preview_id.trim().to_owned();
        if preview_id.is_empty() || p.comments.is_empty() {
            return Err(RpcError::invalid_params("Name the app (`preview_id`) and send at least one comment."));
        }
        let preview = self.frame.call("preview.get", json!({ "preview_id": preview_id })).await?;
        let project_id = preview.get("preview").and_then(|preview| preview.get("project_id")).and_then(Value::as_str).unwrap_or_default().to_owned();
        if project_id.is_empty() {
            return Err(RpcError::not_found("That app is not running on this computer any more."));
        }
        let root = self.live_root(&project_id, Some(preview_id.as_str())).await.ok();
        let mut made = Vec::with_capacity(p.comments.len());
        for received in p.comments {
            let text = received.text.trim();
            if text.is_empty() {
                continue;
            }
            let id = new_id("c");
            let crop_path = received
                .crop
                .as_deref()
                .and_then(crate::browser::base64_decode)
                .filter(|bytes| !bytes.is_empty() && bytes.len() <= 8 << 20)
                .and_then(|bytes| self.files.write_crop(&project_id, &id, &bytes).ok());
            // A place the page named on the member is relative to the project; one outside it is dropped.
            let source = received.source.filter(|source| !source.file.is_empty()).map(|mut source| {
                if let Some(root) = root.as_deref()
                    && let Some(relative) = relative_file(root, &source.file)
                {
                    source.file = relative;
                }
                source
            });
            let route = if received.route.trim().is_empty() { "/".to_owned() } else { received.route.trim().to_owned() };
            made.push(LiveComment {
                id,
                project_id: project_id.clone(),
                preview_id: preview_id.clone(),
                route,
                device: received.device.filter(|device| !device.is_empty()),
                landscape: received.landscape,
                selector: received.selector,
                text_hash: received.text_hash,
                tag: received.tag,
                source,
                part_box: received.part_box,
                area: received.area,
                text: if remote { format!("{name}: {text}") } else { text.to_owned() },
                state: comment_states::OPEN.to_owned(),
                crop_path,
                steps: received.steps.into_iter().map(|step| step.trim().to_owned()).filter(|step| !step.is_empty()).collect(),
                created_ms: now_ms(),
            });
        }
        if made.is_empty() {
            return Err(RpcError::invalid_params("Every comment was empty; write what should change."));
        }
        self.store.put_live_comments(&made).await?;
        self.frame.publish(topics::LIVE_CHANGED, json!({ "project_id": project_id, "preview_id": preview_id }));
        // Kept here even when no conversation takes them now: they wait in the rail as not sent.
        match self.send_received(&project_id, &made, &name, root.as_deref()).await {
            Ok(()) => {
                let sent: Vec<LiveComment> = made
                    .into_iter()
                    .map(|mut comment| {
                        comment.state = comment_states::SENT.to_owned();
                        comment
                    })
                    .collect();
                self.store.put_live_comments(&sent).await?;
                self.frame.publish(topics::LIVE_CHANGED, json!({ "project_id": project_id, "preview_id": preview_id }));
                Ok(json!({ "sent": sent.len(), "kept": 0 }))
            }
            Err(error) => {
                tracing::info!("design: comments from {name} are kept, not sent ({})", error.message);
                Ok(json!({ "sent": 0, "kept": made.len() }))
            }
        }
    }

    /// The newest conversation of the project here, or a new one.
    async fn owner_session(&self, project_id: &str, from: &str) -> Result<String, RpcError> {
        let listed = self.frame.call("frame.session.list", json!({ "project_id": project_id })).await?;
        let newest = listed
            .get("sessions")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|session| session.get("kind").and_then(Value::as_str) == Some("chat") && session.get("project_id").and_then(Value::as_str) == Some(project_id))
            .max_by_key(|session| session.get("updated_ms").and_then(Value::as_u64).unwrap_or(0))
            .and_then(|session| session.get("id").and_then(Value::as_str))
            .map(str::to_owned);
        if let Some(id) = newest {
            return Ok(id);
        }
        let created = self.frame.call("frame.session.create", json!({ "project_id": project_id, "kind": "chat", "title": format!("Comments from {from}"), "flow": "coding" })).await?;
        created.get("id").and_then(Value::as_str).map(str::to_owned).ok_or_else(|| RpcError::internal("the new conversation has no id"))
    }

    /// The comments as one message to this computer's conversation, in `ask` mode: they come from
    /// another person, so this computer's person says what is done with them. The last sentence
    /// is the first step.
    async fn send_received(self: &Arc<Self>, project_id: &str, comments: &[LiveComment], from: &str, root: Option<&str>) -> Result<(), RpcError> {
        let session_id = self.owner_session(project_id, from).await?;
        let (flow, session_project) = self.session_flow(&session_id, project_id).await?;
        let mut text = format!("Comments from {from} on the running app ({} of them).\n", comments.len());
        let mut pictures = Vec::new();
        for (index, comment) in comments.iter().enumerate() {
            let number = index + 1;
            let device = comment.device.as_deref().map(|device| format!(" on {device}{}", if comment.landscape { " on its side" } else { "" })).unwrap_or_default();
            let what = if comment.area.is_some() { "an area around " } else { "" };
            let place = comment.source.as_ref().filter(|source| source.line > 0).map(|source| format!(" at {}:{}:{}", source.file, source.line, source.col)).unwrap_or_default();
            text.push_str(&format!("\n{number}. Page {}{device}, {what}{}{place}:\n", comment.route, element_words(&comment.tag, "")));
            match (root, comment.source.as_ref()) {
                (Some(root), Some(source)) if source.line > 0 => match source_lines(root, source) {
                    Some(lines) => text.push_str(&format!("{lines}\n")),
                    None => text.push_str(&format!("selector: {}\n", comment.selector)),
                },
                (_, Some(source)) => text.push_str(&format!("file: {}\nselector: {}\n", source.file, comment.selector)),
                _ => text.push_str(&format!("selector: {}\n", comment.selector)),
            }
            if !comment.steps.is_empty() {
                text.push_str(&format!("To see it: {}.\n", comment.steps.join(", then ")));
            }
            if let Some(path) = comment.crop_path.as_deref().filter(|path| Path::new(path).is_file()) {
                pictures.push(self.attachment(&flow, &session_id, &session_project, path, &format!("live-comment-{number}.jpg"), None).await);
                text.push_str(&format!("Picture {} shows it.\n", pictures.len()));
            }
            text.push_str(&format!("Comment: {}\n", comment.text));
        }
        text.push_str("\nChange the app one comment at a time, in this order. Start with comment 1.");
        self.deliver(&flow, &session_id, "ask", text, pictures).await
    }
}
