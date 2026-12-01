//! The running app's problems as evidence (`preview@1`): after each step's calls, the new events of
//! every ready preview of the session's project (build errors, the error screen, exceptions,
//! failed requests) go to the model as one host note, one sentence per event, whole, newest last.
//! The note keeps each preview's `next`, so the session's journal says where the next read starts;
//! before a run's first note only events since the run began count. Nothing happens when no
//! preview plugin serves the project.

use crate::agent_loop::RunEnv;
use crate::journal::Journal;
use cc_protocol::RpcError;
use cc_protocol::contracts::frame::kinds;
use serde_json::{Value, json};

/// The note's purpose: `{text, preview_ids, next: {<preview_id>: n}}`.
const PURPOSE: &str = "preview_events";

fn str_field<'a>(data: &'a Value, field: &str) -> &'a str {
    data.get(field).and_then(Value::as_str).unwrap_or("")
}

/// After a step's calls: the running app's new problems, said to the model.
pub async fn after_calls(env: &RunEnv, journal: &mut Journal) -> Result<(), RpcError> {
    let project_id = env.scope.project_id.trim();
    if project_id.is_empty() {
        return Ok(());
    }
    // No preview plugin (or no previews): nothing to say.
    let Ok(listed) = env.host.ctx().call("preview.list", json!({"project_id": project_id})).await else { return Ok(()) };
    let in_root = env.scope.workspace == env.scope.root;
    let ready: Vec<String> = listed
        .get("previews")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|preview| str_field(preview, "status") == "ready")
        .filter(|preview| match preview.get("workspace").and_then(Value::as_str).filter(|workspace| !workspace.is_empty()) {
            None => in_root,
            Some(workspace) => workspace == env.scope.workspace,
        })
        .map(|preview| str_field(preview, "preview_id").to_owned())
        .filter(|id| !id.is_empty())
        .collect();
    if ready.is_empty() {
        return Ok(());
    }
    let entries = journal.entries_vec();
    // Where each preview's last read ended: the newest note that names it.
    let stored = |preview_id: &str| -> Option<u64> {
        entries
            .iter()
            .rev()
            .filter(|entry| entry.kind == kinds::NOTE && str_field(&entry.data, "purpose") == PURPOSE)
            .find_map(|entry| entry.data.get("next")?.get(preview_id)?.as_u64())
    };
    let run_start = entries.iter().find(|entry| str_field(&entry.data, "run_id") == env.run_id).map_or(0, |entry| entry.ts_ms);
    let mut sentences: Vec<(u64, String)> = Vec::new();
    let mut next = serde_json::Map::new();
    for preview_id in &ready {
        let after = stored(preview_id);
        let mut params = json!({"preview_id": preview_id});
        if let Some(after) = after {
            params["after"] = json!(after);
        }
        let Ok(read) = env.host.ctx().call("preview.events.read", params).await else { continue };
        let events: Vec<&Value> = read
            .get("events")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|event| after.is_some() || event.get("at_ms").and_then(Value::as_u64).unwrap_or(0) >= run_start)
            .collect();
        if events.is_empty() {
            continue;
        }
        if let Some(n) = read.get("next").and_then(Value::as_u64) {
            next.insert(preview_id.clone(), json!(n));
        }
        for event in events {
            let source = str_field(event, "source").trim();
            let at = if source.is_empty() { String::new() } else { env.data.text("running_app_error_at", &[("source", source)]) };
            let text = env.data.text("running_app_error", &[("kind", str_field(event, "kind")), ("text", str_field(event, "text").trim_end()), ("at", &at)]);
            sentences.push((event.get("at_ms").and_then(Value::as_u64).unwrap_or(0), text));
        }
    }
    if sentences.is_empty() {
        return Ok(());
    }
    // Newest last, across the project's services.
    sentences.sort_by_key(|(at_ms, _)| *at_ms);
    let text = sentences.into_iter().map(|(_, sentence)| sentence).collect::<Vec<_>>().join("\n");
    let ids: Vec<&String> = next.keys().collect();
    let ids = json!(ids);
    journal
        .append(kinds::NOTE, json!({"text": text, "purpose": PURPOSE, "run_id": env.run_id, "host_message": true, "preview_ids": ids, "next": Value::Object(next)}))
        .await?;
    Ok(())
}
