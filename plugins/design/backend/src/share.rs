//! What this plugin shares (`cc_protocol::contracts::service`), as two services:
//!
//! - `design.mockups`, for any app and its model (`Audience::Models`): a project's mockups, their
//!   screens, comments, the check of a built page and exports. Each shared method is the
//!   service's name for a contract method (`design.mockups.screen.read` is `design.screen.read`).
//! - `design.boards`, for apps' own code (`Audience::Apps`: the design plugin of another computer,
//!   and a guest's browser through the share gateway), never a model tool: what another board needs
//!   to show a mockup (the mockup with its notes, a screen, a file of its assets, the whole page for
//!   a guest), to pin a comment of its own to a part, and to hand comments on a running app shared
//!   with the mesh to this computer. It was `Peers` before 2026-11-30; a guest reaches only a
//!   service that is not kept for peers, and only its `read` and `send` methods of its link's board.
//!
//! The verb says what a method may do: the mesh lets `read` and `send` through from any member
//! and `edit` and `run` only from apps on this computer; a board or an app the person shared
//! explicitly is reached within the share's role (`mesh.share.set`). A member on another computer
//! therefore comments with `design.boards.comment.send` and `design.boards.live.comment.send`.

use cc_protocol::contracts::design::{BOARDS_SERVICE, SERVICE, boards, shared};
use cc_protocol::contracts::service::{Audience, Share, ShareList, SharedMethod};
use serde_json::{Value, json};

/// `{mockup_id, path}` -> `PageFile`: the board's page and its files for a guest's browser
/// (`contracts::service::PAGE_READ`).
pub const PAGE_READ: &str = boards::PAGE_READ;
/// `{preview_id, comments}` -> `{sent}`: comments on a running app of this computer, made on
/// another computer's view of it; they are kept here and sent to this computer's conversation.
pub const LIVE_COMMENT_SEND: &str = boards::LIVE_COMMENT_SEND;

fn method(name: &str, description: &str, params: Value) -> SharedMethod {
    SharedMethod { method: name.into(), description: description.into(), params }
}

fn text(description: &str) -> Value {
    json!({ "type": "string", "description": description })
}

pub fn shares() -> ShareList {
    let mockup_id = || text("The mockup's id, from the list.");
    let screen_id = || text("The screen's id (s1, s2, ...), from the mockup.");
    let mockups = Share {
        service: SERVICE.into(),
        version: 1,
        title: "Design mockups".into(),
        description: "A project's mockups: screens as HTML and CSS whose parts carry stable ids, with comments, versions and a check of a built page against a screen.".into(),
        methods: vec![
            method(shared::LIST, "List a project's mockups, newest first.", json!({ "type": "object", "properties": { "project_id": text("The project's id.") }, "required": ["project_id"] })),
            method(
                shared::GET,
                "One mockup with its screens, versions and comments.",
                json!({ "type": "object", "properties": { "mockup_id": mockup_id() }, "required": ["mockup_id"] }),
            ),
            method(
                shared::SCREEN_READ,
                "A screen's HTML and CSS. Every element carries its part id as data-cx.",
                json!({ "type": "object", "properties": { "mockup_id": mockup_id(), "screen_id": screen_id(), "version": { "type": "integer", "description": "A version's number; the current one when absent." } }, "required": ["mockup_id", "screen_id"] }),
            ),
            method(
                shared::COMMENT_LIST,
                "A mockup's comments, oldest first.",
                json!({ "type": "object", "properties": { "mockup_id": mockup_id(), "state": { "type": "string", "enum": ["open", "sent", "resolved", "orphaned"], "description": "Only comments in this state." } }, "required": ["mockup_id"] }),
            ),
            method(
                shared::CREATE,
                "Start a new, empty mockup in a project.",
                json!({ "type": "object", "properties": { "project_id": text("The project's id."), "title": text("A short title.") }, "required": ["project_id", "title"] }),
            ),
            method(
                shared::SCREEN_CREATE,
                "Write a whole screen of a mockup: a new one, or with screen_id the one to replace.",
                json!({
                    "type": "object",
                    "properties": {
                        "mockup_id": mockup_id(),
                        "screen_id": text("The screen to replace; leave out for a new screen."),
                        "name": text("The screen's name."),
                        "html": text("The screen's markup: a whole document or the body's content."),
                        "css": text("The screen's stylesheet."),
                        "by": { "type": "string", "enum": ["model", "user"], "description": "Who writes it." }
                    },
                    "required": ["mockup_id", "name", "html"]
                }),
            ),
            method(
                shared::COMMENT_CREATE,
                "Pin a comment to one part of a screen.",
                json!({
                    "type": "object",
                    "properties": { "mockup_id": mockup_id(), "screen_id": screen_id(), "part": text("The part's id (its data-cx)."), "text": text("The comment.") },
                    "required": ["mockup_id", "screen_id", "part", "text"]
                }),
            ),
            method(
                shared::SCREEN_EDIT,
                "Change parts of a screen with operations: move, set_style, set_text, set_attr, insert, remove, duplicate, set_var. All apply or none.",
                json!({
                    "type": "object",
                    "properties": {
                        "mockup_id": mockup_id(),
                        "screen_id": screen_id(),
                        "ops": { "type": "array", "items": { "type": "object" }, "description": "Operations, in order, for example {\"op\": \"set_text\", \"part\": \"p4\", \"text\": \"Save\"}." },
                        "by": { "type": "string", "enum": ["model", "user"], "description": "Who edits it." }
                    },
                    "required": ["mockup_id", "screen_id", "ops"]
                }),
            ),
            method(
                shared::COMMENT_EDIT,
                "Change a comment's text, or mark it resolved.",
                json!({
                    "type": "object",
                    "properties": { "comment_id": text("The comment's id."), "text": text("The new text."), "state": { "type": "string", "enum": ["open", "resolved"], "description": "The new state." } },
                    "required": ["comment_id"]
                }),
            ),
            method(
                shared::COMPARE_RUN,
                "Check a built page against a screen, part by part. Answers the differences as plain sentences, the most visible first.",
                json!({
                    "type": "object",
                    "properties": { "mockup_id": mockup_id(), "screen_id": screen_id(), "url": text("The built page's http address."), "version": { "type": "integer", "description": "The version to hold it to; the approved one when absent." } },
                    "required": ["mockup_id", "screen_id", "url"]
                }),
            ),
            method(
                shared::EXPORT_RUN,
                "Write a mockup, or one screen, as files. Answers their paths.",
                json!({
                    "type": "object",
                    "properties": {
                        "mockup_id": mockup_id(),
                        "screen_id": text("One screen; every screen when left out."),
                        "format": { "type": "string", "enum": ["html", "png", "jpeg", "webp", "pdf", "svg", "tokens", "design-md", "project"], "description": "html: pages; project: copy into the repository; png, jpeg, webp, pdf, svg: pictures; tokens, design-md: the project's tokens." },
                        "into": text("The folder to write into.")
                    },
                    "required": ["mockup_id", "format"]
                }),
            ),
        ],
        audience: Audience::Models,
    };
    let peers = Share {
        service: BOARDS_SERVICE.into(),
        version: 1,
        title: "Design boards".into(),
        description: "A mockup as another computer's design board or a guest's browser shows it: its screens, notes, comments and files, a comment of the caller's own, and comments on a running app shared with the mesh.".into(),
        methods: vec![
            method(
                boards::LIST,
                "List mockups, newest first: a project's, or without project_id the boards shared with your computer.",
                json!({ "type": "object", "properties": { "project_id": text("The project's id; leave out for the boards shared with you.") } }),
            ),
            method(
                boards::GET,
                "One mockup with its screens, versions, comments and notes.",
                json!({ "type": "object", "properties": { "mockup_id": mockup_id() }, "required": ["mockup_id"] }),
            ),
            method(
                boards::SCREEN_READ,
                "A screen's HTML and CSS. Every element carries its part id as data-cx.",
                json!({ "type": "object", "properties": { "mockup_id": mockup_id(), "screen_id": screen_id(), "version": { "type": "integer", "description": "A version's number; the current one when absent." } }, "required": ["mockup_id", "screen_id"] }),
            ),
            method(
                boards::ASSET_READ,
                "One file of a version's assets (a picture, a font) as base64.",
                json!({
                    "type": "object",
                    "properties": { "mockup_id": mockup_id(), "version": { "type": "integer", "description": "A version's number; the current one when absent." }, "name": text("The file's name in the assets folder.") },
                    "required": ["mockup_id", "name"]
                }),
            ),
            method(
                boards::COMMENT_LIST,
                "A mockup's comments, oldest first.",
                json!({ "type": "object", "properties": { "mockup_id": mockup_id(), "state": { "type": "string", "enum": ["open", "sent", "resolved", "orphaned"], "description": "Only comments in this state." } }, "required": ["mockup_id"] }),
            ),
            method(
                boards::COMMENT_SEND,
                "Pin a comment of your own to one part of a screen.",
                json!({
                    "type": "object",
                    "properties": { "mockup_id": mockup_id(), "screen_id": screen_id(), "part": text("The part's id (its data-cx)."), "text": text("The comment.") },
                    "required": ["mockup_id", "screen_id", "part", "text"]
                }),
            ),
            method(
                PAGE_READ,
                "One file of the board's read-only page for a guest's browser: the page, its scripts, a screen, an asset.",
                json!({ "type": "object", "properties": { "mockup_id": mockup_id(), "path": text("The file's path under the page, as the browser asks for it (empty: the page).") }, "required": ["mockup_id"] }),
            ),
            method(
                LIVE_COMMENT_SEND,
                "Comments on a running app shared with the mesh, made on your view of it: kept here and sent to this computer's conversation.",
                json!({
                    "type": "object",
                    "properties": {
                        "preview_id": text("The shared app's id, from mesh.preview.list."),
                        "comments": {
                            "type": "array",
                            "description": "Each comment: route, device, landscape, selector, text_hash, tag, source {file (project-relative), line, col, tier}, box, area, text, steps, crop (a JPEG as base64).",
                            "items": { "type": "object" }
                        }
                    },
                    "required": ["preview_id", "comments"]
                }),
            ),
        ],
        audience: Audience::Apps,
    };
    ShareList { shares: vec![mockups, peers] }
}
