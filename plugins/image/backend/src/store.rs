//! The picture records (`docs/GRAPH-MODEL.md`, "Pictures"), all in the memory plugin's graph:
//!
//! ```text
//! (:Picture {key, kind, prompt, model, seed, size, path, width, height, made_ms, kept, alt,
//!     saved, credentials, project_id, session_id})-[:ON]->(:Machine)
//!     -[:FROM]->(:Session)   -[:OF]->(:Project)
//! (:Picture)-[:EDIT_OF]->(:Picture)          a version made from the one it points at
//! (:Picture)-[:REFERENCE_FOR {active*}]->(:Project)
//!                                            a kept picture of the project; `active` (temporal)
//!                                            says whether it is one of the project's style
//!                                            references now (plan 9.7), as does `reference`
//! (:ModelFile {key: path, bytes, modified_ns, digest})-[:ON]->(:Machine)
//!                                            a model file checked against its pinned digest
//! stream `image.jobs`                        each finished job: kind, state, model, time, pictures
//! ```
//!
//! A picture's bytes are its file, `<home>/pictures/<key>.png` (`.svg` for a traced one); the
//! node names it. `saved` lists where it was written into its project. A picture that is gone is
//! retired, never deleted; a project's pictures are retired, and their files removed, when the
//! project is deleted. The graph contract retires nodes, not edges, so a reference that is
//! dropped keeps its edge with `active` false; readers go by the picture's `reference`.

use crate::graph::{self, Graph, edge, gref, node};
use cc_protocol::contracts::image::{JOBS_STREAM, Job, Picture};
use cc_protocol::{RpcError, to_value};
use serde_json::{Value, json};
use std::sync::Arc;

pub const PICTURE: &str = "Picture";
pub const MODEL_FILE: &str = "ModelFile";

pub struct Store {
    graph: Arc<Graph>,
}

fn picture_of(props: &serde_json::Map<String, Value>) -> Picture {
    Picture {
        key: graph::text(props, "key"),
        kind: graph::text(props, "kind"),
        prompt: graph::text(props, "prompt"),
        model: graph::text(props, "model"),
        seed: props.get("seed").and_then(Value::as_i64).unwrap_or(0),
        size: graph::text(props, "size"),
        path: graph::text(props, "path"),
        width: graph::number(props, "width") as u32,
        height: graph::number(props, "height") as u32,
        made_ms: graph::number(props, "made_ms"),
        kept: props.get("kept").and_then(Value::as_bool).unwrap_or(false),
        reference: props.get("reference").and_then(Value::as_bool).unwrap_or(false),
        alt: graph::opt_text(props, "alt"),
        saved: graph::texts(props, "saved"),
        edit_of: graph::opt_text(props, "edit_of"),
        project_id: graph::opt_text(props, "project_id"),
        session_id: graph::opt_text(props, "session_id"),
        credentials: props.get("credentials").and_then(Value::as_bool).unwrap_or(false),
    }
}

impl Store {
    pub fn new(graph: Arc<Graph>) -> Self {
        Self { graph }
    }

    /// Write a picture with its edges (a later write of the same key merges into it).
    pub async fn put(&self, picture: &Picture) -> Result<(), RpcError> {
        let this = gref(PICTURE, &picture.key);
        let props = json!({
            "key": picture.key,
            "kind": picture.kind,
            "prompt": picture.prompt,
            "model": picture.model,
            "seed": picture.seed,
            "size": picture.size,
            "path": picture.path,
            "width": picture.width,
            "height": picture.height,
            "made_ms": picture.made_ms,
            "kept": picture.kept,
            "reference": picture.reference,
            "alt": graph::or_null(&picture.alt),
            "saved": picture.saved,
            "edit_of": graph::or_null(&picture.edit_of),
            "project_id": graph::or_null(&picture.project_id),
            "session_id": graph::or_null(&picture.session_id),
            "credentials": picture.credentials,
        });
        let mut edges = vec![edge(this.clone(), "ON", self.graph.machine().await?)];
        if let Some(project) = picture.project_id.as_deref().filter(|id| !id.is_empty()) {
            edges.push(edge(this.clone(), "OF", gref("Project", project)));
            if picture.kept {
                let mut reference = edge(this.clone(), "REFERENCE_FOR", gref("Project", project));
                reference.temporal.insert("active".to_owned(), Value::Bool(picture.reference));
                edges.push(reference);
            }
        }
        if let Some(session) = picture.session_id.as_deref().filter(|id| !id.is_empty()) {
            edges.push(edge(this.clone(), "FROM", gref("Session", session)));
        }
        if let Some(of) = picture.edit_of.as_deref().filter(|key| !key.is_empty()) {
            edges.push(edge(this.clone(), "EDIT_OF", gref(PICTURE, of)));
        }
        self.graph.put(vec![node(PICTURE, &picture.key, props, json!({}))], edges).await
    }

    /// One picture by key (None when there is none, or it was retired).
    pub async fn get(&self, key: &str) -> Result<Option<Picture>, RpcError> {
        let rows = self.graph.query(&format!("MATCH (p:{PICTURE}) WHERE p.key = $key AND p.ended_ms IS NULL RETURN p"), json!({ "key": key })).await?;
        Ok(rows.first().map(|row| picture_of(&graph::props_of(row.first().unwrap_or(&Value::Null)))).filter(|picture| !picture.key.is_empty()))
    }

    /// The picture whose file is `path`.
    pub async fn by_path(&self, path: &str) -> Result<Option<Picture>, RpcError> {
        let rows = self.graph.query(&format!("MATCH (p:{PICTURE}) WHERE p.path = $path AND p.ended_ms IS NULL RETURN p"), json!({ "path": path })).await?;
        Ok(rows.first().map(|row| picture_of(&graph::props_of(row.first().unwrap_or(&Value::Null)))).filter(|picture| !picture.key.is_empty()))
    }

    /// Pictures of a project and/or a session (both absent: this machine's), newest first.
    pub async fn list(&self, project_id: Option<&str>, session_id: Option<&str>) -> Result<Vec<Picture>, RpcError> {
        let mut conditions = vec!["p.ended_ms IS NULL".to_owned()];
        if project_id.is_some() {
            conditions.push("p.project_id = $project".to_owned());
        }
        if session_id.is_some() {
            conditions.push("p.session_id = $session".to_owned());
        }
        let cypher = format!("MATCH (p:{PICTURE}) WHERE {} RETURN p", conditions.join(" AND "));
        let rows = self.graph.query(&cypher, json!({ "project": project_id, "session": session_id })).await?;
        let mut pictures: Vec<Picture> = rows.iter().map(|row| picture_of(&graph::props_of(row.first().unwrap_or(&Value::Null)))).filter(|picture| !picture.key.is_empty()).collect();
        pictures.sort_by(|a, b| b.made_ms.cmp(&a.made_ms).then_with(|| a.key.cmp(&b.key)));
        Ok(pictures)
    }

    /// The project's style references, newest first.
    pub async fn references(&self, project_id: &str) -> Result<Vec<Picture>, RpcError> {
        Ok(self.list(Some(project_id), None).await?.into_iter().filter(|picture| picture.reference && picture.kept).collect())
    }

    /// Every version of the picture `key` belongs to, oldest first: back along `edit_of` to the
    /// first, then every picture made from one of them.
    pub async fn versions(&self, key: &str) -> Result<Vec<Picture>, RpcError> {
        let Some(start) = self.get(key).await? else { return Ok(Vec::new()) };
        // The same project's (or session's, or machine's) pictures hold every version.
        let pool = self.list(start.project_id.as_deref(), if start.project_id.is_none() { start.session_id.as_deref() } else { None }).await?;
        let find = |key: &str| pool.iter().find(|picture| picture.key == key).cloned();
        let mut root = start.clone();
        let mut seen = vec![root.key.clone()];
        while let Some(parent) = root.edit_of.clone().and_then(|key| find(&key)) {
            if seen.contains(&parent.key) {
                break;
            }
            seen.push(parent.key.clone());
            root = parent;
        }
        let mut versions = vec![root.clone()];
        let mut frontier = vec![root.key.clone()];
        while let Some(at) = frontier.pop() {
            for child in pool.iter().filter(|picture| picture.edit_of.as_deref() == Some(at.as_str())) {
                if !versions.iter().any(|known| known.key == child.key) {
                    versions.push(child.clone());
                    frontier.push(child.key.clone());
                }
            }
        }
        versions.sort_by(|a, b| a.made_ms.cmp(&b.made_ms).then_with(|| a.key.cmp(&b.key)));
        Ok(versions)
    }

    /// Retire the pictures of a deleted project; their files, for the caller to remove.
    pub async fn retire_project(&self, project_id: &str) -> Result<Vec<String>, RpcError> {
        let pictures = self.list(Some(project_id), None).await?;
        let refs = pictures.iter().map(|picture| gref(PICTURE, &picture.key)).collect();
        self.graph.retire(refs, "project deleted").await?;
        Ok(pictures.into_iter().map(|picture| picture.path).collect())
    }

    /// A model file's recorded check: (bytes, modified_ns, digest).
    pub async fn model_file(&self, path: &str) -> Result<Option<(u64, u64, String)>, RpcError> {
        let rows = self.graph.query(&format!("MATCH (f:{MODEL_FILE}) WHERE f.key = $key AND f.ended_ms IS NULL RETURN f"), json!({ "key": path })).await?;
        Ok(rows.first().map(|row| {
            let props = graph::props_of(row.first().unwrap_or(&Value::Null));
            (graph::number(&props, "bytes"), graph::number(&props, "modified_ns"), graph::text(&props, "digest"))
        }))
    }

    pub async fn put_model_file(&self, path: &str, bytes: u64, modified_ns: u64, digest: &str) -> Result<(), RpcError> {
        let this = gref(MODEL_FILE, path);
        let props = json!({ "bytes": bytes, "modified_ns": modified_ns, "digest": digest });
        self.graph.put(vec![node(MODEL_FILE, path, props, json!({}))], vec![edge(this, "ON", self.graph.machine().await?)]).await
    }

    /// A finished job, as history.
    pub async fn job_ended(&self, job: &Job) {
        let record = match to_value(job) {
            Ok(Value::Object(mut map)) => {
                // Only what the history needs: the pictures by key, not the previews.
                let pictures: Vec<Value> = job.items.iter().filter_map(|item| item.picture.clone()).map(Value::String).collect();
                map.remove("items");
                map.insert("pictures".to_owned(), Value::Array(pictures));
                Value::Object(map)
            }
            _ => return,
        };
        if let Err(error) = self.graph.append(JOBS_STREAM, vec![record]).await {
            tracing::warn!("image: job {} could not be added to the history: {}", job.job_id, error.message);
        }
    }
}
