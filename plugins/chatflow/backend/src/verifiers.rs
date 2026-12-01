//! The build, check and test commands a project's own contract (its `AGENTS.md`, else `CLAUDE.md`)
//! writes, shown with the work's language guide: the host runs no build or test of its own (owner,
//! 2026-12-01: the harness tests nothing unless the request asks), so when a request asks for one,
//! the model runs it the project's way (seen: a plain `cargo test` of a whole workspace, killed for
//! memory, in a project whose contract named `cargo test -p <crate> --no-default-features
//! --features ...`). A lookup in the file, no model call: a command is a piece of code the contract
//! writes (an inline span or a line of a fenced block) that starts with a program one of the active
//! language plugins' verifiers runs (`cargo`, `go`, `npm`, ...).

use crate::agent_loop::RunEnv;
use cc_protocol::contracts::lang::{CONTRACT, Description};
use serde_json::{Value, json};
use std::path::Path;

/// The contract's file name and the commands it writes, in the order written, each once; none when
/// the project has no contract or it writes none.
pub async fn project_commands(env: &RunEnv) -> (String, Vec<String>) {
    let Some((file, text)) = crate::context::contract_file(Path::new(&env.scope.root)) else { return (String::new(), Vec::new()) };
    let programs: Vec<String> = descriptions(env).await.iter().flat_map(|description| &description.verifiers).filter_map(|verifier| verifier.command.first().cloned()).collect();
    (file, written_commands(&text, &programs))
}

/// The commands as the guide note's closing lines; empty when there are none.
pub fn commands_text(data: &crate::data::Dataset, file: &str, commands: &[String]) -> String {
    if commands.is_empty() {
        return String::new();
    }
    let list = commands.iter().map(|command| data.text("project_command_line", &[("command", command)])).collect::<Vec<_>>().join("\n");
    data.text("project_commands", &[("file", file), ("list", &list)])
}

/// What the active language plugins say about themselves (`lang@1` describe).
async fn descriptions(env: &RunEnv) -> Vec<Description> {
    let Ok(listed) = env.host.get::<Value>("frame.plugins.list", json!({})).await else { return Vec::new() };
    let mut descriptions: Vec<Description> = Vec::new();
    for entry in listed.get("plugins").and_then(Value::as_array).cloned().unwrap_or_default() {
        let field = |name: &str| entry.get(name).and_then(Value::as_str).unwrap_or("").to_owned();
        if field("contract") != CONTRACT || field("state") != "active" {
            continue;
        }
        if let Ok(description) = env.host.get::<Description>(&format!("{}.describe", field("category")), json!({})).await {
            descriptions.push(description);
        }
    }
    descriptions
}

/// The pieces of code `text` writes that start with one of `programs`. A piece with a placeholder
/// (`<name>`) is a pattern, not a command.
fn written_commands(text: &str, programs: &[String]) -> Vec<String> {
    let mut written: Vec<String> = Vec::new();
    let mut fenced = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            let command = trimmed.strip_prefix("$ ").unwrap_or(trimmed);
            written.push(command.split(" #").next().unwrap_or(command).trim().to_owned());
            continue;
        }
        let mut spans = line.split('`');
        spans.next();
        while let Some(span) = spans.next() {
            written.push(span.trim().to_owned());
            spans.next();
        }
    }
    let mut out: Vec<String> = Vec::new();
    for command in written {
        let program = command.split_whitespace().next().unwrap_or("");
        if programs.iter().any(|known| known == program) && !command.contains('<') && !out.contains(&command) {
            out.push(command);
        }
    }
    out
}
