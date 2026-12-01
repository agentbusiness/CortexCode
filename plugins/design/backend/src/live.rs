//! The running app (Live): comments pinned to its pages, and hand edits written back to its source.
//!
//! A live comment is the mockup comment's record (`DesignComment`) anchored to a page of a
//! preview (`(:Page {route})-[:OF]->(:Preview)`) instead of a screen: its source place (a stamp
//! `data-cx-src`, or what the framework said), its selector, the hash of its text, the route, the
//! device and a crop. The pane finds it again in the page after a reload by those three, in that
//! order. Sending writes the open ones as one message, numbered like their pins, each with the
//! element's source lines right before its words; the model takes one per step.
//!
//! A hand edit is one `lang@1` `rewrite` of the plugin that edits the element's file
//! (`Description::rewrites`), with the project's tokens: nothing is saved until the person keeps
//! it (`design.live.keep`, one `tools.save.many` step by the host). What the host does not write
//! (text from data, computed classes, styles in code, a move across components) goes to the model
//! as one small step (`design.live.handoff`).

use crate::service::{Core, new_id};
use crate::styles;
use cc_protocol::contracts::design::{
    AssetReadResult, CommentEditParams, CommentParams, CommentSendResult, LiveComment, LiveCommentCreateParams, LiveCommentListParams, LiveCommentListResult, LiveCommentResult,
    LiveCommentSendParams, LiveEditParams, LiveEditRecord, LiveEditResult, LiveHandoffParams, LiveHandoffResult, LiveKeepParams, LiveKeepResult, LivePlace, LiveRedoParams,
    LiveSource, LiveUndoParams, LiveUndoResult, PartBox, comment_states, topics,
};
use cc_protocol::contracts::lang::{CONTRACT as LANG, Description};
use cc_protocol::contracts::now_ms;
use cc_protocol::{RpcError, parse_params};
use serde_json::{Value, json};
use std::path::{Component, Path};
use std::sync::Arc;

/// Longest side of a crop, in CSS pixels; a larger element is taken smaller.
const CROP_SIDE: f64 = 1200.0;
/// Room kept around an element in its crop.
const CROP_PAD: f64 = 12.0;
/// An element longer than this many lines is shown by its opening tag and where it ends.
const ELEMENT_LINES: usize = 40;
/// Lines of a long element's opening tag shown at most.
const OPENING_LINES: usize = 12;

/// The live comment states a person sets (a lost pin is the pane's finding, never stored).
const LIVE_STATES: &[&str] = &[comment_states::OPEN, comment_states::SENT, comment_states::RESOLVED];

fn mode_of(mode: Option<&str>) -> Result<&str, RpcError> {
    match mode.map(str::trim).filter(|mode| !mode.is_empty()) {
        None => Ok("auto"),
        Some(mode @ ("ask" | "auto")) => Ok(mode),
        Some(other) => Err(RpcError::invalid_params(format!("`mode` is `{other}`; it is `ask` or `auto`."))),
    }
}

/// A file a page names, relative to `root`: a project-relative path as it is; an absolute one
/// inside the root without it; a dev server's path from its root (`/src/App.tsx`) when the file is
/// there. None for a file outside the project.
pub fn relative_file(root: &str, file: &str) -> Option<String> {
    let file = file.trim().trim_start_matches("file://");
    if file.is_empty() {
        return None;
    }
    let path = Path::new(file);
    let relative = if path.is_absolute() {
        match path.strip_prefix(root) {
            Ok(inside) => inside.to_string_lossy().into_owned(),
            Err(_) => {
                let served = file.trim_start_matches('/');
                if !Path::new(root).join(served).is_file() {
                    return None;
                }
                served.to_owned()
            }
        }
    } else {
        file.trim_start_matches("./").to_owned()
    };
    let relative = relative.replace('\\', "/");
    if relative.is_empty() || Path::new(&relative).components().any(|part| matches!(part, Component::ParentDir | Component::RootDir | Component::Prefix(_))) {
        return None;
    }
    Some(relative)
}

/// The byte offset of a 1-based line and column (columns in characters; 0 is read as 1).
fn offset_of(text: &str, line: u32, col: u32) -> Option<usize> {
    let mut start = 0usize;
    for _ in 1..line.max(1) {
        start += text[start..].find('\n')? + 1;
    }
    let end = text[start..].find('\n').map(|n| start + n).unwrap_or(text.len());
    let column = col.max(1) as usize - 1;
    match text[start..end].char_indices().nth(column) {
        Some((byte, _)) => Some(start + byte),
        None => Some(end),
    }
}

fn line_at(text: &str, byte: usize) -> usize {
    text.as_bytes()[..byte.min(text.len())].iter().filter(|b| **b == b'\n').count() + 1
}

/// The offset just after the `>` that ends the tag opened at `from` (quotes and `{...}` skipped).
fn tag_end(text: &str, from: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut at = from + 1;
    while at < bytes.len() {
        let byte = bytes[at];
        match quote {
            Some(open) if byte == open => quote = None,
            Some(_) => {}
            None => match byte {
                b'"' | b'\'' | b'`' => quote = Some(byte),
                b'{' => depth += 1,
                b'}' => depth = depth.saturating_sub(1),
                b'>' if depth == 0 => return Some(at + 1),
                _ => {}
            },
        }
        at += 1;
    }
    None
}

/// Whether the tag name `name` stands at `at` (after `<` or `</`): the next character ends it.
fn name_at(text: &str, at: usize, name: &str) -> bool {
    text[at..].starts_with(name) && text[at + name.len()..].chars().next().is_some_and(|next| next.is_whitespace() || next == '>' || next == '/')
}

/// The lines an element written at `line:col` stands on (its opening `<` to its closing tag), as
/// 1-based first and last lines; the opening tag's lines when its end is not found.
fn element_span(text: &str, line: u32, col: u32) -> Option<(usize, usize)> {
    let start = offset_of(text, line, col)?;
    let first = line_at(text, start);
    if !text[start..].starts_with('<') {
        return Some((first, first));
    }
    let name: String = text[start + 1..].chars().take_while(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_' | '.' | ':')).collect();
    let open_end = tag_end(text, start)?;
    if text[..open_end].ends_with("/>") {
        return Some((first, line_at(text, open_end - 1)));
    }
    let mut depth = 1usize;
    let mut at = open_end;
    while let Some(found) = text[at..].find('<') {
        let here = at + found;
        if text[here + 1..].starts_with('/') {
            if name_at(text, here + 2, &name) {
                depth -= 1;
                if depth == 0 {
                    let close = text[here..].find('>').map(|n| here + n).unwrap_or(here);
                    return Some((first, line_at(text, close)));
                }
            }
        } else if name_at(text, here + 1, &name)
            && let Some(end) = tag_end(text, here)
            && !text[..end].ends_with("/>")
        {
            depth += 1;
        }
        at = here + 1;
    }
    Some((first, line_at(text, open_end - 1)))
}

/// The element's own lines, numbered, under a line saying where they are. A long element is shown
/// by its opening tag and where it ends. None when the file cannot be read or the place is not in it.
pub fn source_lines(root: &str, source: &LiveSource) -> Option<String> {
    if source.line == 0 {
        return None;
    }
    let file = relative_file(root, &source.file)?;
    let path = Path::new(root).join(&file);
    if std::fs::metadata(&path).map(|meta| meta.len() > 4 << 20).unwrap_or(true) {
        return None;
    }
    let text = std::fs::read_to_string(&path).ok()?;
    let (first, last) = element_span(&text, source.line, source.col)?;
    let lines: Vec<&str> = text.lines().collect();
    let numbered = |from: usize, to: usize| lines.iter().enumerate().skip(from - 1).take(to + 1 - from).map(|(index, line)| format!("{:>5}  {line}", index + 1)).collect::<Vec<_>>().join("\n");
    let fence = Path::new(&file).extension().and_then(|ext| ext.to_str()).unwrap_or("");
    if last + 1 - first <= ELEMENT_LINES {
        return Some(format!("{file}, lines {first} to {last}:\n```{fence}\n{}\n```", numbered(first, last)));
    }
    // The opening tag alone: the element holds much more, which the model reads when it needs to.
    let start = offset_of(&text, source.line, source.col)?;
    let open_last = tag_end(&text, start).map(|end| line_at(&text, end - 1)).unwrap_or(first).min(first + OPENING_LINES);
    Some(format!("{file}, line {first} (the element runs to line {last}):\n```{fence}\n{}\n```", numbered(first, open_last)))
}

/// FNV-1a (32 bits) of text with white space collapsed, as 8 hex digits: the pane's own.
fn text_hash_valid(hash: &str) -> bool {
    hash.is_empty() || (hash.len() == 8 && hash.chars().all(|ch| ch.is_ascii_hexdigit()))
}

/// The element as a person names it: its words and its tag.
pub(crate) fn element_words(tag: &str, text: &str) -> String {
    let words: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match (tag.is_empty(), words.is_empty()) {
        (true, true) => "an element".to_owned(),
        (false, true) => format!("a <{tag}>"),
        (true, false) => format!("\"{words}\""),
        (false, false) => format!("the <{tag}> \"{words}\""),
    }
}

impl Core {
    /// The folder a preview runs in: an agent's copy of the tree, else the project's root.
    pub async fn live_root(&self, project_id: &str, preview_id: Option<&str>) -> Result<String, RpcError> {
        if let Some(preview_id) = preview_id.filter(|id| !id.is_empty())
            && let Ok(answer) = self.frame.call("preview.get", json!({ "preview_id": preview_id })).await
            && let Some(workspace) = answer.get("preview").and_then(|preview| preview.get("workspace")).and_then(Value::as_str).filter(|path| !path.is_empty())
        {
            return Ok(workspace.to_owned());
        }
        styles::project_root(self, project_id).await
    }

    fn live_changed(&self, project_id: &str, preview_id: &str) {
        self.frame.publish(topics::LIVE_CHANGED, json!({ "project_id": project_id, "preview_id": preview_id }));
    }

    /// A crop of an element of the page in `tab_id` (its box in page CSS pixels), as a file named
    /// after `name`. None when the browser cannot take one.
    async fn crop(&self, tab_id: &str, project_id: &str, name: &str, element: PartBox) -> Option<String> {
        if !(element.w > 0.0 && element.h > 0.0) {
            return None;
        }
        let x = (element.x - CROP_PAD).max(0.0);
        let y = (element.y - CROP_PAD).max(0.0);
        let width = element.w + CROP_PAD * 2.0;
        let height = element.h + CROP_PAD * 2.0;
        let scale = (CROP_SIDE / width.max(height)).min(1.0);
        let params = json!({
            "format": "jpeg", "quality": 80, "fromSurface": true, "captureBeyondViewport": false,
            "clip": { "x": x, "y": y, "width": width, "height": height, "scale": scale },
        });
        let shot = match self.frame.call("browser.cdp", json!({ "tab_id": tab_id, "method": "Page.captureScreenshot", "params": params })).await {
            Ok(shot) => shot,
            Err(error) => {
                tracing::info!("design: no crop of the element ({})", error.message);
                return None;
            }
        };
        let bytes = crate::browser::base64_decode(shot.get("data").and_then(Value::as_str)?)?;
        match self.files.write_crop(project_id, name, &bytes) {
            Ok(path) => Some(path),
            Err(error) => {
                tracing::info!("design: the crop was not written ({})", error.message);
                None
            }
        }
    }

    // ---- comments ----

    pub async fn live_comment_create(&self, p: LiveCommentCreateParams) -> Result<LiveCommentResult, RpcError> {
        let text = p.text.trim();
        if text.is_empty() {
            return Err(RpcError::invalid_params("`text` is empty. Write the comment."));
        }
        if p.project_id.trim().is_empty() || p.preview_id.trim().is_empty() {
            return Err(RpcError::invalid_params("`project_id` and `preview_id` name the running app the comment is on."));
        }
        if !text_hash_valid(&p.text_hash) {
            return Err(RpcError::invalid_params("`text_hash` is 8 hex digits (FNV-1a of the element's text)."));
        }
        let route = if p.route.trim().is_empty() { "/".to_owned() } else { p.route.trim().to_owned() };
        let id = new_id("c");
        let crop_path = match p.tab_id.as_deref().filter(|tab| !tab.is_empty()) {
            Some(tab_id) => self.crop(tab_id, &p.project_id, &id, p.area.unwrap_or(p.part_box)).await,
            None => None,
        };
        let comment = LiveComment {
            id,
            project_id: p.project_id,
            preview_id: p.preview_id,
            route,
            device: p.device.filter(|device| !device.is_empty()),
            landscape: p.landscape,
            selector: p.selector,
            text_hash: p.text_hash,
            tag: p.tag,
            source: p.source.filter(|source| !source.file.is_empty()),
            part_box: p.part_box,
            area: p.area,
            text: text.to_owned(),
            state: comment_states::OPEN.to_owned(),
            crop_path,
            steps: p.steps.into_iter().map(|step| step.trim().to_owned()).filter(|step| !step.is_empty()).collect(),
            created_ms: now_ms(),
        };
        self.store.put_live_comments(std::slice::from_ref(&comment)).await?;
        self.live_changed(&comment.project_id, &comment.preview_id);
        Ok(LiveCommentResult { comment })
    }

    pub async fn live_comment_list(&self, p: LiveCommentListParams) -> Result<LiveCommentListResult, RpcError> {
        if let Some(state) = p.state.as_deref()
            && !LIVE_STATES.contains(&state)
        {
            return Err(RpcError::invalid_params(format!("`state` is `{state}`; it is one of {}.", LIVE_STATES.join(", "))));
        }
        let comments = self
            .store
            .live_comments(&p.project_id)
            .await?
            .into_iter()
            .filter(|comment| p.preview_id.as_deref().is_none_or(|preview| comment.preview_id == preview))
            .filter(|comment| p.route.as_deref().is_none_or(|route| comment.route == route))
            .filter(|comment| p.state.as_deref().is_none_or(|state| comment.state == state))
            .collect();
        Ok(LiveCommentListResult { comments })
    }

    pub async fn live_comment_edit(&self, p: CommentEditParams) -> Result<LiveCommentResult, RpcError> {
        let mut comment = self.store.live_comment(&p.comment_id).await?;
        if let Some(text) = p.text.as_deref().map(str::trim) {
            if text.is_empty() {
                return Err(RpcError::invalid_params("`text` is empty. Write the comment, or delete it with `design.live.comment.delete`."));
            }
            comment.text = text.to_owned();
        }
        if let Some(state) = p.state {
            if !LIVE_STATES.contains(&state.as_str()) {
                return Err(RpcError::invalid_params(format!("`state` is `{state}`; it is one of {}.", LIVE_STATES.join(", "))));
            }
            comment.state = state;
        }
        self.store.put_live_comments(std::slice::from_ref(&comment)).await?;
        self.live_changed(&comment.project_id, &comment.preview_id);
        Ok(LiveCommentResult { comment })
    }

    pub async fn live_comment_delete(&self, p: CommentParams) -> Result<Value, RpcError> {
        let comment = self.store.live_comment(&p.comment_id).await?;
        self.store.retire_live_comments(std::slice::from_ref(&comment), "deleted").await?;
        // Its picture goes with it (bytes are not kept for a record that is gone).
        if let Some(path) = comment.crop_path.as_deref().filter(|path| !path.is_empty()) {
            let _ = std::fs::remove_file(path);
        }
        self.live_changed(&comment.project_id, &comment.preview_id);
        Ok(json!({}))
    }

    /// The open live comments as one message: numbered like their pins (every comment of the
    /// preview that is not resolved, oldest first), each with where it is, its words, the
    /// element's source lines and its crop; the last sentence is the first step.
    pub async fn live_comment_send(self: &Arc<Self>, p: LiveCommentSendParams) -> Result<CommentSendResult, RpcError> {
        let mode = mode_of(p.mode.as_deref())?;
        let all: Vec<LiveComment> = self
            .store
            .live_comments(&p.project_id)
            .await?
            .into_iter()
            .filter(|comment| p.preview_id.as_deref().is_none_or(|preview| comment.preview_id == preview))
            .filter(|comment| comment.state != comment_states::RESOLVED)
            .collect();
        let open: Vec<(usize, &LiveComment)> = all.iter().enumerate().filter(|(_, comment)| comment.state == comment_states::OPEN).map(|(index, comment)| (index + 1, comment)).collect();
        let Some((first, _)) = open.first().copied() else {
            return Ok(CommentSendResult { sent: 0 });
        };
        let (flow, project_id) = self.session_flow(&p.session_id, &p.project_id).await?;
        let root = self.live_root(&p.project_id, p.preview_id.as_deref()).await.ok();

        let mut text = format!("Comments on the running app ({} of them).\n", open.len());
        let mut pictures = Vec::new();
        for (number, comment) in &open {
            let device = comment.device.as_deref().map(|device| format!(" on {device}{}", if comment.landscape { " on its side" } else { "" })).unwrap_or_default();
            let what = if comment.area.is_some() { "an area around".to_owned() } else { String::new() };
            let place = comment.source.as_ref().filter(|source| source.line > 0).map(|source| format!(" at {}:{}:{}", source.file, source.line, source.col)).unwrap_or_default();
            text.push_str(&format!("\n{number}. Page {}{device}, {what}{}{place}:\n", comment.route, element_words(&comment.tag, "")));
            match (root.as_deref(), comment.source.as_ref()) {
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
                pictures.push(self.attachment(&flow, &p.session_id, &project_id, path, &format!("live-comment-{number}.jpg"), None).await);
                text.push_str(&format!("Picture {} shows it.\n", pictures.len()));
            }
            text.push_str(&format!("Comment: {}\n", comment.text));
        }
        text.push_str(&format!("\nChange the app one comment at a time, in this order. Start with comment {first}."));
        self.deliver(&flow, &p.session_id, mode, text, pictures).await?;

        let sent: Vec<LiveComment> = open
            .iter()
            .map(|(_, comment)| {
                let mut comment = (*comment).clone();
                comment.state = comment_states::SENT.to_owned();
                comment
            })
            .collect();
        self.store.put_live_comments(&sent).await?;
        for preview in sent.iter().map(|comment| comment.preview_id.as_str()).collect::<std::collections::BTreeSet<_>>() {
            self.live_changed(&p.project_id, preview);
        }
        Ok(CommentSendResult { sent: sent.len() as u32 })
    }

    // ---- hand edits ----

    /// The language plugin that writes `op` in `file` (`lang@1` describe's `rewrite`).
    async fn rewriter(&self, file: &str, op: &str) -> Result<Option<String>, RpcError> {
        let listed = self.frame.call("frame.plugins.list", json!({})).await?;
        for entry in listed.get("plugins").and_then(Value::as_array).into_iter().flatten() {
            let field = |name: &str| entry.get(name).and_then(Value::as_str).unwrap_or("");
            if field("contract") != LANG || field("state") != "active" {
                continue;
            }
            let category = field("category").to_owned();
            if let Ok(description) = self.frame.call(&format!("{category}.describe"), json!({})).await.and_then(parse_params::<Description>)
                && description.rewrites(file, op)
            {
                return Ok(Some(category));
            }
        }
        Ok(None)
    }

    pub async fn live_edit(&self, p: LiveEditParams) -> Result<LiveEditResult, RpcError> {
        let op = p.op.get("op").and_then(Value::as_str).filter(|op| !op.is_empty()).map(str::to_owned).ok_or_else(|| RpcError::invalid_params("`op` names its operation (`{op: \"set_style\", prop, value}`)."))?;
        let root = self.live_root(&p.project_id, p.preview_id.as_deref()).await?;
        let Some(file) = relative_file(&root, &p.source.file) else {
            return Ok(LiveEditResult {
                applied: false,
                path: p.source.file.clone(),
                reason: Some("not_found".to_owned()),
                note: Some(format!("{} is not a file of the project.", p.source.file)),
                ..LiveEditResult::default()
            });
        };
        let Some(category) = self.rewriter(&file, &op).await? else {
            return Ok(LiveEditResult {
                applied: false,
                path: file.clone(),
                reason: Some("no_writer".to_owned()),
                note: Some(format!("No language plugin writes this change in {file}.")),
                ..LiveEditResult::default()
            });
        };
        let mut params = json!({ "root": root, "path": file, "op": p.op });
        if p.source.line > 0 {
            params["at"] = json!({ "line": p.source.line, "col": p.source.col.max(1) });
        }
        // Token-first: a value that is a token's is written as a use of the token.
        let tokens: Vec<Value> = styles::tokens(self, &p.project_id).await.unwrap_or_default().into_iter().map(|token| json!({ "name": token.name, "value": token.value })).collect();
        if !tokens.is_empty() {
            params["tokens"] = Value::Array(tokens);
        }
        let answer = self.frame.call(&format!("{category}.rewrite"), params).await?;
        let text = |name: &str| answer.get(name).and_then(Value::as_str).filter(|value| !value.is_empty()).map(str::to_owned);
        let path = text("path").unwrap_or_else(|| file.clone());
        let places = answer
            .get("places")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|place| Some(LivePlace { path: place.get("path")?.as_str()?.to_owned(), line: place.get("line").and_then(Value::as_u64).unwrap_or(0) as u32 }))
            .collect();
        let before_sha256 = match relative_file(&root, &path) {
            Some(relative) => std::fs::read(Path::new(&root).join(relative)).map(|bytes| cc_protocol::sha256::hex(&bytes)).unwrap_or_default(),
            None => String::new(),
        };
        Ok(LiveEditResult {
            applied: answer.get("applied").and_then(Value::as_bool).unwrap_or(false),
            path,
            content: answer.get("content").and_then(Value::as_str).map(str::to_owned),
            before_sha256,
            reach: text("reach"),
            places,
            reason: text("reason"),
            note: text("note"),
        })
    }

    /// Save a kept hand edit as one step by the host; a file that changed since the edit was made
    /// is refused.
    pub async fn live_keep(&self, p: LiveKeepParams) -> Result<LiveKeepResult, RpcError> {
        if p.files.is_empty() {
            return Err(RpcError::invalid_params("`files` is empty: nothing to keep."));
        }
        let root = self.live_root(&p.project_id, p.preview_id.as_deref()).await?;
        let mut files = Vec::with_capacity(p.files.len());
        let mut paths = Vec::with_capacity(p.files.len());
        for file in &p.files {
            let relative = relative_file(&root, &file.path).ok_or_else(|| RpcError::invalid_params(format!("`{}` is not a file of the project.", file.path)))?;
            let now = std::fs::read(Path::new(&root).join(&relative)).map(|bytes| cc_protocol::sha256::hex(&bytes)).unwrap_or_default();
            if now != file.before_sha256 {
                return Err(RpcError::invalid_params(format!("{relative} changed after this edit was made, so it was not saved. Make the edit again.")));
            }
            files.push(json!({ "path": relative, "content": file.content }));
            paths.push(relative);
        }
        let detail = if p.detail.trim().is_empty() { "hand edit".to_owned() } else { p.detail.trim().to_owned() };
        let saved = self.frame.call("tools.save.many", json!({ "workspace": root, "files": files, "author": "host", "detail": detail })).await?;
        let step = saved.get("step").and_then(Value::as_u64);
        let record = LiveEditRecord {
            project_id: p.project_id,
            preview_id: p.preview_id,
            route: p.route,
            paths: paths.clone(),
            op: p.op,
            reach: p.reach,
            detail,
            step,
            kind: "kept".to_owned(),
            ts_ms: now_ms(),
        };
        if let Err(error) = self.store.append_live_edit(&record).await {
            tracing::warn!("design: the hand edit is saved, its history record is not: {}", error.message);
        }
        Ok(LiveKeepResult { step, paths })
    }

    fn undo_result(answer: &Value) -> LiveUndoResult {
        let list = |name: &str| answer.get(name).and_then(Value::as_array).into_iter().flatten();
        LiveUndoResult {
            restored: list("restored").filter_map(Value::as_str).map(str::to_owned).collect(),
            blocked_by: list("blocked_by").filter_map(Value::as_u64).collect(),
        }
    }

    pub async fn live_undo(&self, p: LiveUndoParams) -> Result<LiveUndoResult, RpcError> {
        let root = self.live_root(&p.project_id, p.preview_id.as_deref()).await?;
        let answer = self.frame.call("tools.undo", json!({ "workspace": root, "seqs": [p.step], "actor": "host" })).await?;
        let result = Self::undo_result(&answer);
        let record = LiveEditRecord {
            project_id: p.project_id,
            preview_id: p.preview_id,
            paths: result.restored.clone(),
            step: Some(p.step),
            kind: "undone".to_owned(),
            ts_ms: now_ms(),
            ..LiveEditRecord::default()
        };
        if let Err(error) = self.store.append_live_edit(&record).await {
            tracing::warn!("design: the undo is done, its history record is not stored: {}", error.message);
        }
        Ok(result)
    }

    pub async fn live_redo(&self, p: LiveRedoParams) -> Result<LiveUndoResult, RpcError> {
        let root = self.live_root(&p.project_id, p.preview_id.as_deref()).await?;
        let answer = self.frame.call("tools.redo", json!({ "workspace": root, "actor": "host" })).await?;
        let result = Self::undo_result(&answer);
        let record = LiveEditRecord { project_id: p.project_id, preview_id: p.preview_id, paths: result.restored.clone(), kind: "redone".to_owned(), ts_ms: now_ms(), ..LiveEditRecord::default() };
        if let Err(error) = self.store.append_live_edit(&record).await {
            tracing::warn!("design: the redo is done, its history record is not stored: {}", error.message);
        }
        Ok(result)
    }

    /// One element and the change the person wants, as one small step for the model: where it is,
    /// its source lines right before the change, the change in words and in values, why the host
    /// did not write it, a crop; the last sentence is the step.
    pub async fn live_handoff(self: &Arc<Self>, p: LiveHandoffParams) -> Result<LiveHandoffResult, RpcError> {
        let mode = mode_of(p.mode.as_deref())?;
        let intent = p.intent.trim();
        if intent.is_empty() {
            return Err(RpcError::invalid_params("`intent` is empty. Say what should change."));
        }
        let (flow, project_id) = self.session_flow(&p.session_id, &p.project_id).await?;
        let root = self.live_root(&p.project_id, p.preview_id.as_deref()).await.ok();
        let device = p.device.as_deref().filter(|device| !device.is_empty()).map(|device| format!(" on {device}")).unwrap_or_default();
        let route = if p.route.is_empty() { String::new() } else { format!(" at {}", p.route) };
        let mut text = format!("One change to the running app{route}{device}: {}.\n", element_words(&p.tag, &p.text));
        match (root.as_deref(), p.source.as_ref()) {
            (Some(root), Some(source)) if source.line > 0 => match source_lines(root, source) {
                Some(lines) => text.push_str(&format!("{lines}\n")),
                None => text.push_str(&format!("It is written at {}:{}:{} (selector: {}).\n", source.file, source.line, source.col, p.selector)),
            },
            (_, Some(source)) => text.push_str(&format!("It is drawn from {} (selector: {}).\n", source.file, p.selector)),
            _ => text.push_str(&format!("selector: {}\n", p.selector)),
        }
        if !p.values.is_empty() {
            let wanted: Vec<String> = p.values.iter().map(|(prop, value)| format!("{prop}: {value}")).collect();
            text.push_str(&format!("Wanted: {}.\n", wanted.join("; ")));
        }
        if !p.computed.is_empty() {
            let now: Vec<String> = p.computed.iter().map(|(prop, value)| format!("{prop}: {value}")).collect();
            text.push_str(&format!("Now: {}.\n", now.join("; ")));
        }
        if let Some(note) = p.note.as_deref().filter(|note| !note.is_empty()) {
            text.push_str(&format!("{note}\n"));
        }
        let mut pictures = Vec::new();
        if let Some(tab_id) = p.tab_id.as_deref().filter(|tab| !tab.is_empty())
            && let Some(path) = self.crop(tab_id, &p.project_id, &new_id("handoff"), p.part_box).await
        {
            pictures.push(self.attachment(&flow, &p.session_id, &project_id, &path, "element.jpg", None).await);
            text.push_str("The picture shows the element.\n");
        }
        text.push_str(&format!("The person asked: {intent}\nMake this change in the source."));
        self.deliver(&flow, &p.session_id, mode, text, pictures).await?;
        let record = LiveEditRecord {
            project_id: p.project_id,
            preview_id: p.preview_id,
            route: (!p.route.is_empty()).then_some(p.route),
            paths: p.source.map(|source| vec![source.file]).unwrap_or_default(),
            op: p.reason,
            detail: intent.to_owned(),
            kind: "handed".to_owned(),
            ts_ms: now_ms(),
            ..LiveEditRecord::default()
        };
        if let Err(error) = self.store.append_live_edit(&record).await {
            tracing::warn!("design: the step went to the model, its history record is not stored: {}", error.message);
        }
        Ok(LiveHandoffResult { sent: true })
    }

    pub async fn live_crop_read(&self, p: CommentParams) -> Result<AssetReadResult, RpcError> {
        let comment = self.store.live_comment(&p.comment_id).await?;
        let path = comment.crop_path.filter(|path| !path.is_empty()).ok_or_else(|| RpcError::not_found(format!("comment `{}` has no picture.", p.comment_id)))?;
        let bytes = std::fs::read(&path).map_err(|_| RpcError::not_found(format!("the picture of comment `{}` is gone.", p.comment_id)))?;
        Ok(AssetReadResult { name: format!("{}.jpg", comment.id), mime: "image/jpeg".to_owned(), data: crate::browser::base64_encode(&bytes) })
    }

    /// A deleted project's live comments and the pages they were on are retired, and their
    /// crops removed.
    pub async fn live_project_deleted(&self, project_id: &str) {
        match self.store.live_comments(project_id).await {
            Ok(comments) => {
                if let Err(error) = self.store.retire_live_comments(&comments, "its project was deleted").await {
                    tracing::warn!("design: the live comments of the deleted project {project_id} could not be retired: {}", error.message);
                }
            }
            Err(error) => tracing::warn!("design: the live comments of the deleted project {project_id} could not be read: {}", error.message),
        }
        if let Err(error) = self.store.retire_pages(project_id, "its project was deleted").await {
            tracing::warn!("design: the pages of the deleted project {project_id} could not be retired: {}", error.message);
        }
        if let Err(error) = self.files.remove_live(project_id) {
            tracing::warn!("design: the crops of the deleted project {project_id} could not be removed: {}", error.message);
        }
    }
}
