//! A running app shared with the mesh, and changes made to it from another computer
//! (`docs/BUILDER-PLAN.md` 10.1.4).
//!
//! - **Sharing** (`preview.share.set`, `preview.share.get`): the person's one switch, "Let my
//!   mesh see this app". It is a share of `preview:<preview id>` with every member, kept by the
//!   mesh (`mesh.share.set`, with the moment of consent): the mesh then forwards the app to
//!   members (`cortex/preview/1`) and takes their calls below. A dev server runs code for whoever
//!   reaches it, so seeing it is the same trust as changing it: the switch grants `edit` unless a
//!   narrower role is asked.
//! - **Pointing happens there, writing happens here** (service `preview.remote`, for apps):
//!   a hand edit picked on a member's view arrives as `preview.remote.rewrite.edit` with the
//!   project-relative source place and the file's hash from the moment of the pick; a file whose
//!   hash differs is refused (`conflict`, with its current text and hash in the error's data);
//!   otherwise this computer's own language plugin writes the change (`lang-*.rewrite`) and the
//!   tools plugin saves it as one undoable step (`tools.save`). Hot reload brings it back
//!   through the same forward. `preview.remote.save.edit` saves whole files the same way;
//!   `preview.remote.file.read` gives a file's text and hash.

use crate::service::Core;
use cc_protocol::contracts::lang::{Description, RewriteOp, RewriteParams, RewriteResult};
use cc_protocol::contracts::preview::{RemoteFile, RemoteFileParams, RemoteSaveParams, ShareSetParams, ShareState, methods};
use cc_protocol::contracts::service::{Audience, Share, ShareList, SharedMethod};
use cc_protocol::{RpcError, codes, parse_params, to_value};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf};

pub const SERVICE: &str = cc_protocol::contracts::preview::REMOTE_SERVICE;
pub const FILE_READ: &str = methods::REMOTE_FILE_READ;
pub const REWRITE_EDIT: &str = methods::REMOTE_REWRITE_EDIT;
pub const SAVE_EDIT: &str = methods::REMOTE_SAVE_EDIT;
pub const SHARE_SET: &str = methods::SHARE_SET;
pub const SHARE_GET: &str = methods::SHARE_GET;
/// `<category>.shares`.
pub const SHARES: &str = methods::SHARES;

fn text(description: &str) -> Value {
    json!({ "type": "string", "description": description })
}

fn method(name: &str, description: &str, params: Value) -> SharedMethod {
    SharedMethod { method: name.into(), description: description.into(), params }
}

/// What this plugin shares: the changes a member's window makes to an app shared with it. For
/// apps' own code (the Design view on the member), never a model tool.
pub fn shares() -> ShareList {
    let preview_id = || text("The shared app's id, from mesh.preview.list.");
    let path = || text("The file, relative to the project's root.");
    let hash = || text("SHA-256 of the file's bytes when the change was picked.");
    let remote = Share {
        service: SERVICE.into(),
        version: 1,
        title: "Changes to a shared app".into(),
        description: "Hand edits and saved files from another computer's view of an app shared with the mesh, written by this computer's own tools.".into(),
        methods: vec![
            method(FILE_READ, "A file of the shared app's project: its text and hash.", json!({ "type": "object", "properties": { "preview_id": preview_id(), "path": path() }, "required": ["preview_id", "path"] })),
            method(
                REWRITE_EDIT,
                "One hand edit at a source place, written by this computer's language plugin and saved as one undoable step. Refused with the current text when the file changed since the pick.",
                json!({
                    "type": "object",
                    "properties": {
                        "preview_id": preview_id(),
                        "path": path(),
                        "at": { "type": "object", "description": "Where the element starts (1-based).", "properties": { "line": { "type": "integer" }, "col": { "type": "integer" } } },
                        "op": { "type": "object", "description": "The operation, as lang@1's rewrite takes it ({op: set_text, text}, ...)." },
                        "tokens": { "type": "array", "items": { "type": "object" } },
                        "hash": hash()
                    },
                    "required": ["preview_id", "path", "op", "hash"]
                }),
            ),
            method(
                SAVE_EDIT,
                "Whole files saved as one undoable step. Refused with the current text when a file changed since it was read.",
                json!({
                    "type": "object",
                    "properties": {
                        "preview_id": preview_id(),
                        "files": { "type": "array", "items": { "type": "object", "properties": { "path": path(), "content": text("The new text."), "hash": hash() }, "required": ["path", "content"] } },
                        "author": { "type": "string", "enum": ["user", "model"] },
                        "hash": hash()
                    },
                    "required": ["preview_id", "files"]
                }),
            ),
        ],
        audience: Audience::Apps,
    };
    ShareList { shares: vec![remote] }
}

/// [`cc_protocol::contracts::preview::RemoteRewriteParams`] read with `lang@1`'s own types.
#[derive(Deserialize)]
struct RewriteRemote {
    preview_id: String,
    path: String,
    #[serde(default)]
    at: Option<cc_protocol::contracts::lang::At>,
    op: RewriteOp,
    #[serde(default)]
    tokens: Vec<cc_protocol::contracts::lang::RewriteToken>,
    hash: String,
}

/// Who asked, as the mesh stamped it: a person's name for the step.
fn asked_by(params: &Value) -> String {
    params.get("caller").and_then(|caller| caller.get("name")).and_then(Value::as_str).filter(|name| !name.is_empty()).unwrap_or("another computer").to_owned()
}

/// A project-relative path that stays inside the root.
fn inside(root: &Path, relative: &str) -> Result<PathBuf, RpcError> {
    let relative = Path::new(relative.trim());
    let plain = !relative.as_os_str().is_empty() && relative.components().all(|part| matches!(part, Component::Normal(_)));
    if !plain {
        return Err(RpcError::invalid_params("`path` is relative to the project's root, without `..`"));
    }
    Ok(root.join(relative))
}

impl Core {
    /// The folder a preview runs in: its copy of the tree, else its project's root.
    async fn root_of(&self, preview_id: &str) -> Result<PathBuf, RpcError> {
        let record = self.record(preview_id).await?;
        match record.preview.workspace.clone() {
            Some(workspace) => Ok(PathBuf::from(workspace)),
            None => self.project_root(&record.preview.project_id).await,
        }
    }

    pub async fn serve_remote(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        match method {
            SHARE_SET => {
                let p: ShareSetParams = parse_params(params)?;
                self.record(&p.preview_id).await?;
                let scope = format!("preview:{}", p.preview_id);
                if p.mesh {
                    let role = p.role.unwrap_or_else(|| "edit".to_owned());
                    self.frame.call("mesh.share.set", json!({ "scope": scope, "role": role, "member": "" })).await?;
                } else {
                    match self.frame.call("mesh.share.revoke", json!({ "scope": scope, "member": "" })).await {
                        Ok(_) => {}
                        Err(error) if error.code == codes::NOT_FOUND => {}
                        Err(error) => return Err(error),
                    }
                }
                to_value(&self.share_state(&p.preview_id).await?)
            }
            SHARE_GET => {
                let p: cc_protocol::contracts::preview::PreviewParams = parse_params(params)?;
                to_value(&self.share_state(&p.preview_id).await?)
            }
            SHARES => to_value(&shares()),
            FILE_READ => {
                self.ensure_shared(&params).await?;
                let p: RemoteFileParams = parse_params(params)?;
                let root = self.root_of(&p.preview_id).await?;
                let (content, hash) = read_text(&inside(&root, &p.path)?).await?;
                to_value(&RemoteFile { path: p.path, content, hash })
            }
            REWRITE_EDIT => {
                self.ensure_shared(&params).await?;
                let by = asked_by(&params);
                let p: RewriteRemote = parse_params(params)?;
                let root = self.root_of(&p.preview_id).await?;
                let file = inside(&root, &p.path)?;
                let (current, hash) = read_text(&file).await?;
                if !hash.eq_ignore_ascii_case(p.hash.trim()) {
                    return Err(changed(&p.path, current, hash));
                }
                let op_name = p.op.name();
                let category = self.rewriter(&p.path, op_name).await?;
                let request = RewriteParams { root: root.to_string_lossy().into_owned(), path: p.path.clone(), at: p.at, op: p.op, tokens: p.tokens };
                let answer = self.frame.call(&format!("{category}.rewrite"), to_value(&request)?).await?;
                let result: RewriteResult = parse_params(answer)?;
                let Some(content) = result.content.clone().filter(|_| result.applied) else {
                    // Not written (a list's shared template waits for the person's yes, the text
                    // comes from code): the result says why, for the person on the other side.
                    return Ok(json!({ "rewrite": result }));
                };
                let saved = self
                    .frame
                    .call("tools.save", json!({ "workspace": root.to_string_lossy(), "path": result.path, "content": content, "author": "host", "detail": format!("{op_name} from {by}") }))
                    .await?;
                Ok(json!({ "rewrite": result, "saved": saved }))
            }
            SAVE_EDIT => {
                self.ensure_shared(&params).await?;
                let by = asked_by(&params);
                let p: RemoteSaveParams = parse_params(params)?;
                if p.files.is_empty() {
                    return Err(RpcError::invalid_params("`files` is empty: send the files to save"));
                }
                let root = self.root_of(&p.preview_id).await?;
                let single = p.files.len() == 1;
                let mut files = Vec::new();
                for file in &p.files {
                    let path = inside(&root, &file.path)?;
                    let expected = file.hash.clone().or_else(|| if single { p.hash.clone() } else { None });
                    if let Some(expected) = expected.filter(|hash| !hash.trim().is_empty()) {
                        let (current, hash) = read_text(&path).await?;
                        if !hash.eq_ignore_ascii_case(expected.trim()) {
                            return Err(changed(&file.path, current, hash));
                        }
                    }
                    files.push(json!({ "path": file.path, "content": file.content }));
                }
                let author = p.author.filter(|author| author == "model").unwrap_or_else(|| "user".to_owned());
                self.frame.call("tools.save.many", json!({ "workspace": root.to_string_lossy(), "files": files, "author": author, "detail": format!("saved from {by}") })).await
            }
            other => Err(RpcError::unknown_method(other)),
        }
    }

    /// A call from another computer reaches only an app the person shared (the mesh has checked
    /// the caller's role on it); one from this machine reaches any.
    async fn ensure_shared(&self, params: &Value) -> Result<(), RpcError> {
        let caller = params.get("caller");
        let remote = caller.is_some_and(|caller| caller.get("local").and_then(Value::as_bool) != Some(true));
        if !remote {
            return Ok(());
        }
        let preview_id = params.get("preview_id").and_then(Value::as_str).unwrap_or_default();
        let listed = self.frame.call("mesh.share.list", json!({ "scope": format!("preview:{preview_id}") })).await?;
        let shared = listed.get("shares").and_then(Value::as_array).is_some_and(|shares| !shares.is_empty());
        if shared { Ok(()) } else { Err(RpcError::new(codes::CONTRACT_VIOLATION, "that app is not shared with your computer; ask the person there to share it with the mesh")) }
    }

    /// Whether the app is shared with the mesh now, and in which role.
    async fn share_state(&self, preview_id: &str) -> Result<ShareState, RpcError> {
        let scope = format!("preview:{preview_id}");
        let unshared = ShareState { preview_id: preview_id.to_owned(), mesh: false, ..ShareState::default() };
        let listed = match self.frame.call("mesh.share.list", json!({ "scope": scope })).await {
            Ok(listed) => listed,
            // No mesh plugin: nothing is shared.
            Err(error) if crate::frame::absent(&error) => return Ok(unshared),
            Err(error) => return Err(error),
        };
        let everyone = listed.get("shares").and_then(Value::as_array).and_then(|shares| shares.iter().find(|share| share.get("member").and_then(Value::as_str).unwrap_or_default().is_empty())).cloned();
        Ok(match everyone {
            Some(share) => ShareState {
                preview_id: preview_id.to_owned(),
                mesh: true,
                role: share.get("role").and_then(Value::as_str).map(str::to_owned),
                granted_ms: share.get("granted_ms").and_then(Value::as_u64),
            },
            None => unshared,
        })
    }

    /// The language plugin that writes this operation in this file.
    async fn rewriter(&self, path: &str, op: &str) -> Result<String, RpcError> {
        let listed = self.frame.call("frame.plugins.list", json!({})).await?;
        let categories: Vec<String> = listed
            .get("plugins")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|plugin| plugin.get("contract").and_then(Value::as_str) == Some(cc_protocol::contracts::lang::CONTRACT) && plugin.get("state").and_then(Value::as_str) == Some("active"))
            .filter_map(|plugin| plugin.get("category").and_then(Value::as_str).map(str::to_owned))
            .collect();
        for category in categories {
            let Ok(answer) = self.frame.call(&format!("{category}.describe"), json!({})).await else { continue };
            let Ok(description) = serde_json::from_value::<Description>(answer) else { continue };
            if description.rewrites(path, op) {
                return Ok(category);
            }
        }
        Err(RpcError::new(codes::UNAVAILABLE, format!("no language plugin on this computer writes `{op}` in {path}; ask the person here to make the change")))
    }
}

/// A file's text and SHA-256.
async fn read_text(path: &Path) -> Result<(String, String), RpcError> {
    let bytes = tokio::fs::read(path).await.map_err(|_| RpcError::not_found(format!("{} is not in the project", path.display())))?;
    let hash = cc_protocol::sha256::hex(&bytes);
    let text = String::from_utf8(bytes).map_err(|_| RpcError::invalid_params(format!("{} is not text", path.display())))?;
    Ok((text, hash))
}

/// The file changed since the pick: its current text and hash, to pick again.
fn changed(path: &str, content: String, hash: String) -> RpcError {
    let data = serde_json::to_value(RemoteFile { path: path.to_owned(), content, hash }).unwrap_or(Value::Null);
    RpcError::new(codes::CONFLICT, format!("{path} changed since the change was picked; pick again on the page as it is now")).with_data(data)
}
