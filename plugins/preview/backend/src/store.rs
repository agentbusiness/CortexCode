//! The preview records (`docs/GRAPH-MODEL.md`, "Preview"), all in the memory plugin's graph:
//!
//! ```text
//! (:Preview {key: preview id, project_id, name, command, url, port, status*, pid, source,
//!     stamped, tab_id, note, job_id, workspace, route, position, updated_ms})-[:OF]->(:Project)
//! (:PreviewCommand {key: project_id:name, project_id, name, command, url, set_ms})
//!     -[:OF]->(:Project)
//! (:ProjectSecret {key: project_id/name, project_id, name, set_ms})-[:OF]->(:Project)
//! stream `preview.events`   {preview_id, project_id, at_ms, kind, text, url, source}
//! ```
//!
//! - `Preview`: one service of a project. `command` is the line as a person reads it (no secret
//!   values); `pid` the process that held its port when it was last ready (a later start frees the
//!   port only from that process); `job_id` the tools plugin's job that runs it; `route` the path
//!   its tab showed last, so a restart brings the tab back there; `position` its place in the
//!   declared order; `workspace` set only for a copy of the tree (an agent's).
//! - `PreviewCommand`: what the person said once ("run it with ..."), by service name.
//! - `ProjectSecret`: a secret's name only. Its value is in the Keychain (macOS) or the Secret
//!   Service (Linux), service `CortexCode project secrets`, account `<project_id>/<name>`; never
//!   in the graph or a file.
//!
//! A thing that is gone is retired, never deleted; reads skip retired nodes.

use crate::graph::{self, Graph, edge, gref, node};
use cc_protocol::contracts::now_ms;
use cc_protocol::contracts::preview::{EVENTS_STREAM, Preview, PreviewEvent, status};
use cc_protocol::RpcError;
use serde_json::{Map, Value, json};
use std::sync::Arc;

pub const PREVIEW: &str = "Preview";
pub const COMMAND: &str = "PreviewCommand";
pub const SECRET: &str = "ProjectSecret";

/// How long the events of a preview are kept.
const EVENTS_RETENTION_DAYS: u32 = 30;

/// A preview with what only the plugin needs.
#[derive(Debug, Clone, Default)]
pub struct PreviewRecord {
    pub preview: Preview,
    /// The process that held the port when the preview was last ready.
    pub pid: Option<u32>,
    /// The path, query and fragment its tab showed last (`/settings?tab=2`).
    pub route: Option<String>,
    /// Its place in the declared order.
    pub position: u32,
}

/// What the person said once about how a service runs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CommandRecord {
    pub name: String,
    pub command: String,
    pub url: Option<String>,
    pub set_ms: u64,
}

pub fn command_key(project_id: &str, name: &str) -> String {
    format!("{project_id}:{name}")
}

pub fn secret_key(project_id: &str, name: &str) -> String {
    format!("{project_id}/{name}")
}

fn preview_of(props: &Map<String, Value>) -> PreviewRecord {
    PreviewRecord {
        preview: Preview {
            preview_id: graph::text(props, "key"),
            project_id: graph::text(props, "project_id"),
            name: graph::text(props, "name"),
            url: graph::text(props, "url"),
            status: graph::opt_text(props, "status").unwrap_or_else(|| status::STOPPED.to_owned()),
            tab_id: graph::opt_text(props, "tab_id"),
            note: graph::opt_text(props, "note"),
            source: graph::text(props, "source"),
            command: graph::text(props, "command"),
            port: graph::opt_number(props, "port").and_then(|port| u16::try_from(port).ok()).filter(|port| *port > 0),
            stamped: graph::flag(props, "stamped"),
            job_id: graph::opt_text(props, "job_id"),
            workspace: graph::opt_text(props, "workspace"),
            updated_ms: graph::number(props, "updated_ms"),
        },
        pid: graph::opt_number(props, "pid").and_then(|pid| u32::try_from(pid).ok()).filter(|pid| *pid > 0),
        route: graph::opt_text(props, "route"),
        position: graph::number(props, "position") as u32,
    }
}

pub struct Store {
    graph: Arc<Graph>,
}

impl Store {
    pub fn new(graph: Arc<Graph>) -> Self {
        Self { graph }
    }

    /// The previews of a project (of its root and of every copy), in declared order.
    pub async fn previews(&self, project_id: &str) -> Result<Vec<PreviewRecord>, RpcError> {
        let rows = self
            .graph
            .query(&format!("MATCH (p:{PREVIEW}) WHERE p.project_id = $project AND p.ended_ms IS NULL RETURN p, p.status"), json!({ "project": project_id }))
            .await?;
        let mut records: Vec<PreviewRecord> = rows.iter().map(|row| preview_of(&graph::row_props(row, &["status"]))).filter(|record| !record.preview.preview_id.is_empty()).collect();
        records.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.preview.preview_id.cmp(&b.preview.preview_id)));
        Ok(records)
    }

    /// One preview that is not retired.
    pub async fn preview(&self, preview_id: &str) -> Result<Option<PreviewRecord>, RpcError> {
        let rows = self.graph.query(&format!("MATCH (p:{PREVIEW}) WHERE p.key = $key AND p.ended_ms IS NULL RETURN p, p.status"), json!({ "key": preview_id })).await?;
        Ok(rows.first().map(|row| preview_of(&graph::row_props(row, &["status"]))))
    }

    /// Every preview that was starting or ready when this plugin last ran: the ones whose job may
    /// still run.
    pub async fn running(&self) -> Result<Vec<PreviewRecord>, RpcError> {
        // `status` is temporal: read beside the node and compared here.
        let rows = self.graph.query(&format!("MATCH (p:{PREVIEW}) WHERE p.ended_ms IS NULL RETURN p, p.status"), json!({})).await?;
        Ok(rows
            .iter()
            .map(|row| preview_of(&graph::row_props(row, &["status"])))
            .filter(|record| !record.preview.preview_id.is_empty() && matches!(record.preview.status.as_str(), status::STARTING | status::READY))
            .collect())
    }

    pub async fn put_preview(&self, record: &PreviewRecord) -> Result<(), RpcError> {
        let preview = &record.preview;
        let this = gref(PREVIEW, &preview.preview_id);
        let props = json!({
            "project_id": preview.project_id,
            "name": preview.name,
            "command": preview.command,
            "url": preview.url,
            "port": graph::or_null(&preview.port),
            "pid": graph::or_null(&record.pid),
            "source": preview.source,
            "stamped": preview.stamped,
            "tab_id": graph::or_null(&preview.tab_id),
            "note": graph::or_null(&preview.note),
            "job_id": graph::or_null(&preview.job_id),
            "workspace": graph::or_null(&preview.workspace),
            "route": graph::or_null(&record.route),
            "position": record.position,
            "updated_ms": preview.updated_ms,
        });
        let edges = vec![edge(this, "OF", gref("Project", &preview.project_id))];
        self.graph.put(vec![node(PREVIEW, &preview.preview_id, props, json!({ "status": preview.status }))], edges).await
    }

    /// Retire previews (a project deleted, a copy of the tree checked and stopped).
    pub async fn retire_previews(&self, preview_ids: &[String], reason: &str) -> Result<(), RpcError> {
        self.graph.retire(preview_ids.iter().map(|id| gref(PREVIEW, id)).collect(), reason).await
    }

    /// What the person said about how the project's services run.
    pub async fn commands(&self, project_id: &str) -> Result<Vec<CommandRecord>, RpcError> {
        let rows = self.graph.query(&format!("MATCH (c:{COMMAND}) WHERE c.project_id = $project AND c.ended_ms IS NULL RETURN c"), json!({ "project": project_id })).await?;
        let mut records: Vec<CommandRecord> = rows
            .iter()
            .map(|row| graph::props_of(row.first().unwrap_or(&Value::Null)))
            .map(|props| CommandRecord { name: graph::text(&props, "name"), command: graph::text(&props, "command"), url: graph::opt_text(&props, "url"), set_ms: graph::number(&props, "set_ms") })
            // A command, or only the address of an app the person runs.
            .filter(|record| !record.name.is_empty() && (!record.command.is_empty() || record.url.is_some()))
            .collect();
        records.sort_by(|a, b| a.set_ms.cmp(&b.set_ms).then_with(|| a.name.cmp(&b.name)));
        Ok(records)
    }

    pub async fn put_command(&self, project_id: &str, record: &CommandRecord) -> Result<(), RpcError> {
        let key = command_key(project_id, &record.name);
        let props = json!({
            "project_id": project_id,
            "name": record.name,
            "command": record.command,
            "url": graph::or_null(&record.url),
            "set_ms": record.set_ms,
        });
        self.graph.put(vec![node(COMMAND, &key, props, json!({}))], vec![edge(gref(COMMAND, &key), "OF", gref("Project", project_id))]).await
    }

    /// The names of a project's secrets, sorted.
    pub async fn secrets(&self, project_id: &str) -> Result<Vec<String>, RpcError> {
        let rows = self.graph.query(&format!("MATCH (s:{SECRET}) WHERE s.project_id = $project AND s.ended_ms IS NULL RETURN s"), json!({ "project": project_id })).await?;
        let mut names: Vec<String> = rows.iter().map(|row| graph::text(&graph::props_of(row.first().unwrap_or(&Value::Null)), "name")).filter(|name| !name.is_empty()).collect();
        names.sort();
        names.dedup();
        Ok(names)
    }

    pub async fn put_secret(&self, project_id: &str, name: &str) -> Result<(), RpcError> {
        let key = secret_key(project_id, name);
        let props = json!({ "project_id": project_id, "name": name, "set_ms": now_ms() });
        self.graph.put(vec![node(SECRET, &key, props, json!({}))], vec![edge(gref(SECRET, &key), "OF", gref("Project", project_id))]).await
    }

    pub async fn retire_secret(&self, project_id: &str, name: &str) -> Result<(), RpcError> {
        self.graph.retire(vec![gref(SECRET, &secret_key(project_id, name))], "removed").await
    }

    /// Retire everything of a deleted project: its previews, commands and secret names.
    pub async fn retire_project(&self, project_id: &str) -> Result<(), RpcError> {
        let mut refs = Vec::new();
        for label in [PREVIEW, COMMAND, SECRET] {
            let rows = self.graph.query(&format!("MATCH (n:{label}) WHERE n.project_id = $project AND n.ended_ms IS NULL RETURN n.key"), json!({ "project": project_id })).await?;
            refs.extend(rows.iter().filter_map(|row| row.first().and_then(Value::as_str)).map(|key| gref(label, key)));
        }
        self.graph.retire(refs, "project deleted").await
    }

    /// One event of a preview, appended to the stream `preview.events`.
    pub async fn append_event(&self, preview: &Preview, event: &PreviewEvent) -> Result<(), RpcError> {
        let record = json!({
            "preview_id": preview.preview_id,
            "project_id": preview.project_id,
            "at_ms": event.at_ms,
            "kind": event.kind,
            "text": event.text,
            "url": event.url,
            "source": event.source,
        });
        self.graph.append(EVENTS_STREAM, vec![record], EVENTS_RETENTION_DAYS).await
    }
}
