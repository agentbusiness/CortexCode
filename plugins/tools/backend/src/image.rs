//! The tool a model makes and changes pictures with: `image` (its spec is
//! [`crate::schemas::image_spec`]). It runs through the image plugin (`image@1`), by method name:
//! `image.generate.run`, or `image.edit.run` when `edit` names a picture, both with `wait`, so the
//! call answers when the pictures are made. The result is one line and the next step, with the
//! pictures as attachments ([`ToolOutcome::attachments`]) so the model sees what it made, as with
//! `look`: one picture as it is, several as one sheet (left to right, then top to bottom).
//! `display.image` tells the chat flow to write the conversation's picture entry
//! (`chat.entry.image@1`).
//!
//! The tool is offered only while this computer makes pictures ([`available`]: the image plugin
//! answers `image.machine.get` with `can_make`), so a model never sees a tool that cannot work.
//! A call whose meaning is clear from its shape is carried out (a picture named by its key where a
//! path was asked, the change's words in `instruction`); a failure ends with its next step.

use crate::host::Host;
use crate::repair::json::{JsonProblem, parse_lenient};
use crate::util;
use cc_protocol::contracts::chatflow::{Attachment, attachment_kinds};
use cc_protocol::contracts::model::ToolCall;
use cc_protocol::contracts::tools::{ExecContext, ToolOutcome};
use cc_protocol::{RpcError, codes};
use serde_json::{Map, Value, json};
use std::path::Path;
use std::time::Instant;
use tokio_util::sync::CancellationToken;

pub const IMAGE: &str = "image";
/// The key of [`ToolOutcome::display`] the chat flow writes the picture entry from.
pub const DISPLAY_KEY: &str = "image";
/// The named sizes (`image@1`).
const SIZES: &[&str] = &["square", "wide", "tall", "banner", "icon"];
/// A picture larger than this is not hashed.
const PICTURE_BYTES: u64 = 20 * 1024 * 1024;

/// Whether this computer makes pictures now (the image plugin is running and can).
pub async fn available(host: &dyn Host) -> bool {
    match host.call("image.machine.get", json!({})).await {
        Ok(machine) => machine.get("can_make").and_then(Value::as_bool).unwrap_or(false),
        Err(_) => false,
    }
}

struct Done {
    ok: bool,
    output: String,
    display: Value,
    attachments: Vec<Value>,
    error_kind: Option<String>,
}

impl Done {
    fn fail(kind: &str, output: String) -> Done {
        Done { ok: false, output, display: Value::Null, attachments: Vec::new(), error_kind: Some(kind.to_owned()) }
    }
}

fn text(args: &Map<String, Value>, key: &str) -> Option<String> {
    args.get(key).and_then(Value::as_str).map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned)
}

fn first_text(args: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| text(args, key))
}

/// Run `call` when it is the `image` tool; None for any other tool.
pub async fn execute(host: &dyn Host, context: &ExecContext, call: &ToolCall, started: Instant, cancel: &CancellationToken) -> Option<ToolOutcome> {
    if call.name.trim().to_ascii_lowercase() != IMAGE {
        return None;
    }
    let mut args = match arguments(&call.arguments) {
        Ok(args) => args,
        Err(why) => {
            let output = format!("Tool call not executed: {why}.\n`image` takes: intent, prompt, size?, count?, edit?, region?.\nSend the complete call again.");
            return Some(outcome(Value::String(call.arguments.clone()), String::new(), started, Done::fail("call_bad_json", output)));
        }
    };
    let intent = first_text(&args, &["intent", "i"]).unwrap_or_default();
    let done = run(host, context, &mut args, cancel).await;
    Some(outcome(Value::Object(args), intent, started, done))
}

fn arguments(raw: &str) -> Result<Map<String, Value>, String> {
    if raw.trim().is_empty() {
        return Ok(Map::new());
    }
    match parse_lenient(raw) {
        Ok((Value::Object(map), _)) => Ok(map),
        Ok(_) => Err("the arguments must be one object".to_owned()),
        Err(JsonProblem::Truncated { detail, .. }) => Err(format!("the arguments were cut off ({detail})")),
        Err(JsonProblem::Invalid { detail, .. }) => Err(format!("the arguments are not readable ({detail})")),
        Err(JsonProblem::Multiple) => Err("the arguments hold more than one call".to_owned()),
    }
}

fn outcome(args: Value, intent: String, started: Instant, done: Done) -> ToolOutcome {
    ToolOutcome {
        ok: done.ok,
        output: done.output,
        display: done.display,
        tool: IMAGE.to_owned(),
        args,
        intent,
        changed_files: Vec::new(),
        artifact: None,
        needs_approval: false,
        duration_ms: started.elapsed().as_millis() as u64,
        error_kind: done.error_kind,
        attachments: done.attachments,
    }
}

/// `region` as `{x, y, w, h}` fractions; an array `[x, y, w, h]` is read the same.
fn region(args: &Map<String, Value>) -> Option<Value> {
    let raw = args.get("region")?;
    let numbers: Vec<f64> = match raw {
        Value::Object(map) => ["x", "y", "w", "h"].iter().map(|key| map.get(*key).and_then(Value::as_f64)).collect::<Option<Vec<f64>>>()?,
        Value::Array(list) => list.iter().map(Value::as_f64).collect::<Option<Vec<f64>>>()?,
        _ => return None,
    };
    if numbers.len() != 4 {
        return None;
    }
    // Percentages are read as fractions.
    let scale = if numbers.iter().any(|value| *value > 1.0) { 100.0 } else { 1.0 };
    let [x, y, w, h] = [numbers[0] / scale, numbers[1] / scale, numbers[2] / scale, numbers[3] / scale];
    (w > 0.0 && h > 0.0).then(|| json!({"x": x, "y": y, "w": w, "h": h}))
}

/// `picture:pic-…` or `pic-…` as the key the image plugin takes; a path stays a path.
fn picture_ref(raw: &str) -> String {
    let raw = raw.trim().trim_matches(['`', '"', '\'']);
    raw.strip_prefix("picture:").unwrap_or(raw).trim().to_owned()
}

fn failure(error: &RpcError) -> Done {
    if error.code == codes::UNKNOWN_METHOD || error.code == codes::UNAVAILABLE {
        let reason = error.message.trim().trim_end_matches('.');
        let output = if reason.starts_with("No picture") || reason.starts_with("No change") { format!("{reason}.") } else { "No picture: pictures are not available here. Describe the picture in words instead.".to_owned() };
        return Done::fail("unavailable", output);
    }
    match error.code.as_str() {
        codes::CANCELLED => Done::fail("cancelled", "No picture: the call was stopped. Make it again when the work goes on.".to_owned()),
        codes::NOT_FOUND => Done::fail("not_found", format!("No picture: {}. Copy the picture's key (picture:pic-…) from the result that made it.", error.message.trim().trim_end_matches('.'))),
        codes::INVALID_PARAMS => Done::fail("bad_argument", format!("No picture: {}", error.message.trim())),
        _ => Done::fail("image_error", format!("No picture: {}. Try again; if it fails the same way, describe the picture in words.", error.message.trim().trim_end_matches('.'))),
    }
}

async fn run(host: &dyn Host, context: &ExecContext, args: &mut Map<String, Value>, cancel: &CancellationToken) -> Done {
    let edit = first_text(args, &["edit", "path", "picture"]).map(|raw| picture_ref(&raw));
    // The change's words under the name the plugin uses for them.
    if text(args, "prompt").is_none()
        && let Some(words) = first_text(args, &["instruction", "change", "description"])
    {
        args.insert("prompt".to_owned(), json!(words));
    }
    let Some(prompt) = text(args, "prompt") else {
        let what = if edit.is_some() { "what should change" } else { "what the picture shows" };
        return Done::fail("bad_argument", format!("No picture: `prompt` is missing. Send the call again with {what} in `prompt`."));
    };
    let project = Some(context.project_id.clone()).filter(|id| !id.is_empty());
    let session = Some(context.session_id.clone()).filter(|id| !id.is_empty());
    let (method, params, size, count) = match &edit {
        Some(path) => {
            args.insert("edit".to_owned(), json!(path));
            let mut params = json!({"path": path, "instruction": prompt, "project_id": project, "session_id": session, "wait": true});
            if let Some(region) = region(args) {
                params["region"] = region.clone();
                args.insert("region".to_owned(), region);
            }
            ("image.edit.run", params, String::new(), 1)
        }
        None => {
            let size = text(args, "size").map(|size| size.to_ascii_lowercase()).filter(|size| SIZES.contains(&size.as_str())).unwrap_or_else(|| "square".to_owned());
            let count = args.get("count").and_then(Value::as_u64).unwrap_or(1).clamp(1, 4);
            args.insert("size".to_owned(), json!(size));
            args.insert("count".to_owned(), json!(count));
            let params = json!({"prompt": prompt, "size": size, "count": count, "project_id": project, "session_id": session, "wait": true});
            ("image.generate.run", params, size, count)
        }
    };
    let job = tokio::select! {
        answer = host.call(method, params) => answer,
        _ = cancel.cancelled() => Err(RpcError::cancelled()),
    };
    let job = match job {
        Ok(job) => job,
        Err(error) => return failure(&error),
    };
    let state = job.get("state").and_then(Value::as_str).unwrap_or_default();
    let job_id = job.get("job_id").and_then(Value::as_str).unwrap_or_default().to_owned();
    let pictures: Vec<Value> = job
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|item| item.get("done").and_then(Value::as_bool) == Some(true))
        .filter_map(|item| {
            let key = item.get("picture").and_then(Value::as_str)?;
            let path = item.get("path").and_then(Value::as_str)?;
            Some(json!({"key": key, "path": path, "width": item.get("width").cloned().unwrap_or(Value::Null), "height": item.get("height").cloned().unwrap_or(Value::Null)}))
        })
        .collect();
    if pictures.is_empty() {
        let why = job.get("error").and_then(Value::as_str).map(|why| why.trim().trim_end_matches('.').to_owned());
        return match (state, why) {
            ("stopped", _) => Done::fail("cancelled", "No picture: it was stopped. Make it again when the work goes on.".to_owned()),
            (_, Some(why)) => Done::fail("image_error", format!("No picture: {why}.")),
            _ => Done::fail("image_error", "No picture: the picture model made none. Try again with a shorter prompt.".to_owned()),
        };
    }
    let names: Vec<String> = pictures.iter().filter_map(|picture| picture.get("key").and_then(Value::as_str)).map(|key| format!("picture:{key}")).collect();
    let sheet = job.get("sheet_path").and_then(Value::as_str).filter(|path| !path.is_empty() && pictures.len() > 1);
    let shown: Vec<&str> = match sheet {
        Some(sheet) => vec![sheet],
        None => pictures.iter().filter_map(|picture| picture.get("path").and_then(Value::as_str)).collect(),
    };
    let attachments: Vec<Value> = shown.iter().filter_map(|path| attachment(path)).filter_map(|attachment| serde_json::to_value(attachment).ok()).collect();
    let output = match &edit {
        Some(from) => format!(
            "Changed picture:{from} into {} (shown with this result). Next: look at it; to change it again call image with edit={}, or tell the person it is ready.",
            names[0], names[0]
        ),
        None if names.len() == 1 => format!(
            "Made {} ({size}, shown with this result). Next: look at it; to change a part call image with edit={} and a region, or tell the person it is ready.",
            names[0], names[0]
        ),
        None => format!(
            "Made {} pictures ({size}), shown together left to right, then top to bottom: {}. Next: say in one line which fits the request best; the person keeps one.",
            names.len(),
            names.join(", ")
        ),
    };
    let mut display = json!({});
    display[DISPLAY_KEY] = json!({
        "job_id": job_id,
        "kind": if edit.is_some() { "edit" } else { "generate" },
        "prompt": prompt,
        "size": size,
        "count": count,
        "project_id": context.project_id,
        "edit_of": edit,
        "pictures": pictures,
    });
    Done { ok: true, output, display, attachments, error_kind: None }
}

/// A picture file of the image plugin as the attachment the chat flow journals.
fn attachment(path: &str) -> Option<Attachment> {
    let file = Path::new(path);
    let metadata = std::fs::metadata(file).ok().filter(|metadata| metadata.is_file() && metadata.len() > 0)?;
    let sha256 = if metadata.len() <= PICTURE_BYTES { std::fs::read(file).ok().map(|bytes| util::content_hash(&bytes)) } else { None };
    Some(Attachment {
        kind: attachment_kinds::IMAGE.to_owned(),
        path: path.to_owned(),
        name: file.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "picture.png".to_owned()),
        mime: "image/png".to_owned(),
        bytes: metadata.len(),
        sha256,
        stored: false,
        ..Attachment::default()
    })
}
