//! Pictures in the conversation: an `image` call's result carries `display.image` (the tools
//! plugin's picture tool); after the step's calls each one becomes an `image` entry, which the
//! image plugin draws (`chat.entry.image@1`) with its variants, Keep and versions. The model reads
//! what it made in the tool result itself; the entry is the person's view.

use crate::agent_loop::RunEnv;
use crate::journal::Journal;
use cc_protocol::RpcError;
use cc_protocol::contracts::chatflow::kinds as chatflow_kinds;
use cc_protocol::contracts::frame::kinds;
use cc_protocol::contracts::tools::display_keys;
use serde_json::Value;

fn str_field<'a>(data: &'a Value, field: &str) -> &'a str {
    data.get(field).and_then(Value::as_str).unwrap_or("")
}

/// After a step's calls: each `image` result at or after `since` gets its conversation entry, once.
pub async fn after_calls(env: &RunEnv, journal: &mut Journal, since: u64) -> Result<(), RpcError> {
    let entries = journal.entries_vec();
    let made: Vec<(String, Value)> = entries
        .iter()
        .filter(|entry| entry.seq >= since && entry.kind == kinds::TOOL_RESULT && str_field(&entry.data, "run_id") == env.run_id)
        .filter(|entry| entry.data.get("ok").and_then(Value::as_bool) == Some(true))
        .filter_map(|entry| {
            let display = entry.data.get("display")?.get(display_keys::IMAGE)?;
            display.is_object().then(|| (str_field(&entry.data, "call_id").to_owned(), display.clone()))
        })
        .collect();
    for (call_id, display) in made {
        let job_id = str_field(&display, "job_id");
        let known = entries.iter().any(|entry| {
            entry.kind == chatflow_kinds::IMAGE
                && ((!call_id.is_empty() && str_field(&entry.data, "call_id") == call_id) || (!job_id.is_empty() && str_field(&entry.data, "job_id") == job_id))
        });
        if known {
            continue;
        }
        let mut data = display.clone();
        if let Some(fields) = data.as_object_mut() {
            fields.insert("call_id".to_owned(), Value::String(call_id.clone()));
            fields.insert("run_id".to_owned(), Value::String(env.run_id.clone()));
        }
        journal.append(chatflow_kinds::IMAGE, data).await?;
    }
    Ok(())
}
