//! Comments pinned to parts of a screen, and sending the open ones to the session as one message.
//!
//! The message is written for a small model: one numbered line per comment with the screen, the
//! part's id and the comment, the part's markup under it (shortened by structure, text never cut),
//! a picture of the part when the browser can take one, and the step to take as the last sentence.

use crate::browser;
use crate::service::{Core, new_id};
use crate::html::{Document, outline};
use crate::store;
use cc_protocol::contracts::design::{
    CommentCreateParams, CommentEditParams, CommentListParams, CommentListResult, CommentParams, CommentResult, CommentSendParams, CommentSendResult, DesignComment,
    change_kinds, comment_states,
};
use cc_protocol::contracts::frame::flows;
use cc_protocol::contracts::own::flows as own_flows;
use cc_protocol::contracts::now_ms;
use cc_protocol::RpcError;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;

/// Levels of child elements a part's markup shows in a message, and child elements per level.
const OUTLINE_DEPTH: usize = 2;
const OUTLINE_CHILDREN: usize = 8;

/// One comment as it goes into the message.
struct Sent {
    comment: DesignComment,
    screen_name: String,
    /// The part's markup; None when the part is no longer in the screen.
    markup: Option<String>,
    /// The attachment that shows the part.
    picture: Option<Value>,
}

impl Core {
    pub async fn comment_create(&self, p: CommentCreateParams) -> Result<CommentResult, RpcError> {
        let text = p.text.trim();
        if text.is_empty() {
            return Err(RpcError::invalid_params("`text` is empty. Write the comment."));
        }
        let (record, _, _, html, _) = self.stored_screen(&p.mockup_id, &p.screen_id, None).await?;
        let screens = self.store.screens(&p.mockup_id, false).await?;
        Self::find_screen(&screens, &p.mockup_id, &p.screen_id)?;
        if Document::parse(&html).element(&p.part).is_none() {
            return Err(RpcError::invalid_params(format!("screen `{}` has no part `{}`. Read the screen for its part ids.", p.screen_id, p.part)));
        }
        let comment = DesignComment {
            id: new_id("c"),
            mockup_id: p.mockup_id,
            screen_id: p.screen_id,
            part: p.part,
            selector: p.selector,
            part_box: p.part_box,
            text: text.to_owned(),
            state: comment_states::OPEN.to_owned(),
            version: record.mockup.version,
            created_ms: now_ms(),
        };
        self.store.put_comments(std::slice::from_ref(&comment)).await?;
        self.changed(&comment.mockup_id, Some(&comment.screen_id), None, change_kinds::COMMENT);
        Ok(CommentResult { comment })
    }

    pub async fn comment_list(&self, p: CommentListParams) -> Result<CommentListResult, RpcError> {
        if let Some(state) = p.state.as_deref()
            && !comment_states::ALL.contains(&state)
        {
            return Err(RpcError::invalid_params(format!("`state` is `{state}`; it is one of {}.", comment_states::ALL.join(", "))));
        }
        self.store.mockup(&p.mockup_id).await?;
        let comments = self.store.comments(&p.mockup_id).await?.into_iter().filter(|comment| p.state.as_deref().is_none_or(|state| comment.state == state)).collect();
        Ok(CommentListResult { comments })
    }

    pub async fn comment_edit(&self, p: CommentEditParams) -> Result<CommentResult, RpcError> {
        let mut comment = self.store.comment(&p.comment_id).await?;
        if let Some(text) = p.text.as_deref().map(str::trim) {
            if text.is_empty() {
                return Err(RpcError::invalid_params("`text` is empty. Write the comment, or delete it with `design.comment.delete`."));
            }
            comment.text = text.to_owned();
        }
        if let Some(state) = p.state {
            if !comment_states::ALL.contains(&state.as_str()) {
                return Err(RpcError::invalid_params(format!("`state` is `{state}`; it is one of {}.", comment_states::ALL.join(", "))));
            }
            comment.state = state;
        }
        self.store.put_comments(std::slice::from_ref(&comment)).await?;
        self.changed(&comment.mockup_id, Some(&comment.screen_id), None, change_kinds::COMMENT);
        Ok(CommentResult { comment })
    }

    pub async fn comment_delete(&self, p: CommentParams) -> Result<Value, RpcError> {
        let comment = self.store.comment(&p.comment_id).await?;
        self.store.retire(vec![crate::graph::gref(store::COMMENT, &comment.id)], "deleted").await?;
        self.changed(&comment.mockup_id, Some(&comment.screen_id), None, change_kinds::COMMENT);
        Ok(json!({}))
    }

    /// The mockup's open comments as one chat message to the session: a steer when a run is going
    /// there, a turn in the session's mode (`mode`) otherwise. The comments become `sent` once
    /// the message is taken.
    pub async fn comment_send(self: &Arc<Self>, p: CommentSendParams) -> Result<CommentSendResult, RpcError> {
        let mode = match p.mode.as_deref().map(str::trim).filter(|mode| !mode.is_empty()) {
            None => "auto",
            Some(mode @ ("ask" | "auto")) => mode,
            Some(other) => return Err(RpcError::invalid_params(format!("`mode` is `{other}`; it is `ask` or `auto`."))),
        };
        let record = self.store.mockup(&p.mockup_id).await?;
        let open: Vec<DesignComment> = self.store.comments(&p.mockup_id).await?.into_iter().filter(|comment| comment.state == comment_states::OPEN).collect();
        if open.is_empty() {
            return Ok(CommentSendResult { sent: 0 });
        }
        let (flow, project_id) = self.session_flow(&p.session_id, &record.mockup.project_id).await?;

        // Each screen is read and parsed once.
        let screens = self.store.screens(&p.mockup_id, false).await?;
        let mut docs: HashMap<String, Document> = HashMap::new();
        let mut items = Vec::with_capacity(open.len());
        for comment in open {
            if !docs.contains_key(&comment.screen_id)
                && let Some((html, _)) = self.files.read_screen(&p.mockup_id, record.mockup.version, &comment.screen_id)?
            {
                docs.insert(comment.screen_id.clone(), Document::parse(&html));
            }
            let markup = docs.get(&comment.screen_id).and_then(|doc| doc.element(&comment.part)).map(|element| outline(element, OUTLINE_DEPTH, OUTLINE_CHILDREN));
            let screen_name = screens.iter().find(|screen| screen.screen.id == comment.screen_id).map(|screen| screen.screen.name.clone()).unwrap_or_else(|| comment.screen_id.clone());
            items.push(Sent { comment, screen_name, markup, picture: None });
        }

        self.take_pictures(&p, &flow, &project_id, &screens, &mut items).await;

        let mut text = format!("Comments on the mockup \"{}\" (mockup {}, version {}).\n", record.mockup.title, record.mockup.id, record.mockup.version);
        let mut pictures = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let number = index + 1;
            text.push_str(&format!("\n{number}. Screen \"{}\" ({}), part {}: {}\n", item.screen_name, item.comment.screen_id, item.comment.part, item.comment.text));
            match &item.markup {
                Some(markup) => text.push_str(&format!("```html\n{markup}\n```\n")),
                None => text.push_str("This part is no longer in the screen.\n"),
            }
            if let Some(picture) = &item.picture {
                pictures.push(picture.clone());
                text.push_str(&format!("Picture {} shows this part.\n", pictures.len()));
            }
        }
        text.push_str(&format!(
            "\nChange each screen with the mockup tool (mockup_id {}), one comment at a time, in this order. Start with comment 1.",
            record.mockup.id
        ));

        self.deliver(&flow, &p.session_id, mode, text, pictures).await?;

        let sent: Vec<DesignComment> = items
            .into_iter()
            .map(|item| {
                let mut comment = item.comment;
                comment.state = comment_states::SENT.to_owned();
                comment
            })
            .collect();
        self.store.put_comments(&sent).await?;
        self.changed(&p.mockup_id, None, None, change_kinds::COMMENT);
        Ok(CommentSendResult { sent: sent.len() as u32 })
    }

    /// A picture of each commented part, as a chat attachment: the screen is opened in a
    /// background tab of the session and the part is captured. Without the browser, or when a
    /// part cannot be captured, the comment goes without a picture.
    async fn take_pictures(self: &Arc<Self>, p: &CommentSendParams, flow: &str, project_id: &str, screens: &[store::ScreenRecord], items: &mut [Sent]) {
        let base_url = match self.base_url().await {
            Ok(base_url) => base_url,
            Err(error) => {
                tracing::info!("design: comments go without pictures (the page server did not start: {})", error.message);
                return;
            }
        };
        let mut tabs: HashMap<String, String> = HashMap::new();
        for (index, item) in items.iter_mut().enumerate() {
            if item.markup.is_none() {
                continue;
            }
            let screen_id = item.comment.screen_id.clone();
            if !tabs.contains_key(&screen_id) {
                let (width, height) = screens.iter().find(|screen| screen.screen.id == screen_id).map(|screen| (screen.screen.width, screen.screen.height)).unwrap_or((1280, 800));
                let url = format!("{base_url}/screen/{}/latest/{screen_id}", p.mockup_id);
                match browser::open(&self.frame, &url, Some(&p.session_id), width, height).await {
                    Ok(tab_id) => {
                        tabs.insert(screen_id.clone(), tab_id);
                    }
                    Err(error) => {
                        tracing::info!("design: comments go without pictures ({})", error.message);
                        break;
                    }
                }
            }
            let Some(tab_id) = tabs.get(&screen_id) else { continue };
            let (path, width, height) = match browser::view_part(&self.frame, tab_id, &p.session_id, &item.comment.part).await {
                Ok(view) => view,
                Err(error) => {
                    tracing::info!("design: no picture of part {} ({})", item.comment.part, error.message);
                    continue;
                }
            };
            let name = format!("comment-{}-{}.jpg", index + 1, item.comment.part);
            item.picture = Some(self.attachment(flow, &p.session_id, project_id, &path, &name, Some((width, height))).await);
        }
        for tab_id in tabs.values() {
            browser::close(&self.frame, tab_id).await;
        }
    }

    /// The chat flow a session runs in, and the project it belongs to (`fallback` when it says none).
    pub(crate) async fn session_flow(&self, session_id: &str, fallback: &str) -> Result<(String, String), RpcError> {
        let session = self.frame.call("frame.session.get", json!({ "id": session_id })).await?;
        let flow = own_flows::flow_or_default(session.get("flow").and_then(Value::as_str).unwrap_or_default()).to_owned();
        let project_id = session.get("project_id").and_then(Value::as_str).filter(|project| !project.is_empty()).unwrap_or(fallback).to_owned();
        Ok((flow, project_id))
    }

    /// One message to a session as the person's: a steer when a run is going there (it keeps that
    /// turn's mode), else a turn in `mode` (the mode the session's composer is in).
    pub(crate) async fn deliver(&self, flow: &str, session_id: &str, mode: &str, text: String, pictures: Vec<Value>) -> Result<(), RpcError> {
        let state = self.frame.call(&flows::method(flow, "state"), json!({ "session_id": session_id })).await;
        let running = state.as_ref().ok().and_then(|state| state.get("running")).and_then(Value::as_bool).unwrap_or(false);
        let mut message = json!({ "session_id": session_id, "text": text });
        if !pictures.is_empty() {
            message["attachments"] = Value::Array(pictures);
        }
        if running {
            message["kind"] = json!("steer");
            self.frame.call(&flows::method(flow, "steer"), message).await?;
        } else {
            message["mode"] = json!(mode);
            self.frame.call(&flows::method(flow, "turn"), message).await?;
        }
        Ok(())
    }

    /// A picture file as a chat attachment: the chat flow's own (stored by content, with its size
    /// and dimensions), else the file by its path.
    pub(crate) async fn attachment(&self, flow: &str, session_id: &str, project_id: &str, path: &str, name: &str, size: Option<(u32, u32)>) -> Value {
        let put = self
            .frame
            .call(&flows::method(flow, "attachment.put"), json!({ "path": path, "name": name, "mime": "image/jpeg", "session_id": session_id, "project_id": project_id }))
            .await;
        match put {
            Ok(stored) => {
                let mut attachment = json!({
                    "kind": stored.get("kind").and_then(Value::as_str).unwrap_or("image"),
                    "path": stored.get("path").and_then(Value::as_str).unwrap_or(path),
                    "name": stored.get("name").and_then(Value::as_str).unwrap_or(name),
                    "mime": stored.get("mime").and_then(Value::as_str).unwrap_or("image/jpeg"),
                    "bytes": stored.get("size").and_then(Value::as_u64).unwrap_or(0),
                    "stored": stored.get("stored").and_then(Value::as_bool).unwrap_or(false),
                });
                for key in ["sha256", "width", "height"] {
                    if let Some(value) = stored.get(key).filter(|value| !value.is_null()) {
                        attachment[key] = value.clone();
                    }
                }
                attachment
            }
            Err(error) => {
                tracing::info!("design: the picture {name} is attached by its path ({})", error.message);
                let bytes = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
                let mut attachment = json!({ "kind": "image", "path": path, "name": name, "mime": "image/jpeg", "bytes": bytes, "stored": false });
                if let Some((width, height)) = size {
                    attachment["width"] = json!(width);
                    attachment["height"] = json!(height);
                }
                attachment
            }
        }
    }
}
