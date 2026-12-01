//! What to run for a project, in order:
//!
//! 1. What the project declares: `.claude/launch.json` read as written (each configuration:
//!    `name`, `runtimeExecutable`, `runtimeArgs`, `port`, `cwd`, `env`, `url`, `autoPort`), else
//!    a `Procfile`'s `web` line.
//! 2. Nothing declared: the first `Server` of the active language plugins that applies to the
//!    project (`lang::servers::first`, the same choice every consumer makes).
//! 3. What the person said once (`PreviewCommand` records): a command of the same name as one
//!    above replaces its command; a new name is one more service, after the others.
//!
//! 4. A folder of the project that serves itself and that nothing above runs: a folder directly
//!    under the root for which a language plugin's server runs the folder's own package script
//!    (a project with several interfaces whose launch configuration names only some of them).
//!    One more service each, named after the folder, after the others.
//!
//! `devcontainer.json`'s `forwardPorts` are only a hint: the port a service without one of its own
//! is given first when it is free.

use crate::service::Core;
use crate::store::CommandRecord;
use cc_protocol::contracts::lang::{CONTRACT as LANG, Description, servers};
use cc_protocol::contracts::preview::sources;
use cc_protocol::{RpcError, parse_params};
use serde_json::{Map, Value, json};
use std::path::Path;

/// How a service is run.
#[derive(Debug, Clone, PartialEq)]
pub enum Program {
    /// Words, each one argument (a launch configuration, a language plugin's server).
    Words(Vec<String>),
    /// A shell line (a `Procfile`, what the person said).
    Line(String),
}

impl Program {
    /// As a person reads it.
    pub fn display(&self) -> String {
        match self {
            Program::Words(words) => words.iter().map(|word| crate::secrets::shell_word(word)).collect::<Vec<_>>().join(" "),
            Program::Line(line) => line.trim().to_owned(),
        }
    }
}

/// One service to run.
#[derive(Debug, Clone, PartialEq)]
pub struct Spec {
    pub name: String,
    /// `project`, `lang` or `person`.
    pub source: String,
    pub program: Program,
    /// Where it answers as configured (`http://localhost:5173/`).
    pub url: Option<String>,
    /// The port it is configured with.
    pub port: Option<u16>,
    /// False: keep `port` as it is (a launch configuration's `autoPort: false`).
    pub auto_port: bool,
    /// The folder it runs in, relative to the project's root.
    pub cwd: Option<String>,
    /// Environment the configuration sets.
    pub env: Vec<(String, String)>,
    /// Text in its output that says it is up (a language plugin's `ready`).
    pub ready: Option<String>,
}

/// `text` without `//` and `/* */` comments and without commas before `}` or `]` (JSON with
/// comments, as editors write `launch.json`). Strings are kept as they are.
pub fn strip_jsonc(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if c == b'"' {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i] != b'"' {
                if bytes[i] == b'\\' {
                    i += 1;
                }
                i += 1;
            }
            i = (i + 1).min(bytes.len());
            out.push_str(&text[start..i]);
            continue;
        }
        if c == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if c == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        if c == b',' {
            let next = bytes[i + 1..].iter().position(|b| !b.is_ascii_whitespace()).map(|at| bytes[i + 1 + at]);
            if matches!(next, Some(b'}') | Some(b']')) {
                i += 1;
                continue;
            }
        }
        // Keep multi-byte characters whole: copy up to the next ASCII byte.
        let end = (i + 1..bytes.len()).find(|&j| text.is_char_boundary(j)).unwrap_or(bytes.len());
        out.push_str(&text[i..end]);
        i = end;
    }
    out
}

fn text_field(object: &Map<String, Value>, name: &str) -> Option<String> {
    object.get(name).and_then(Value::as_str).map(str::trim).filter(|value| !value.is_empty()).map(str::to_owned)
}

fn port_field(object: &Map<String, Value>, name: &str) -> Option<u16> {
    match object.get(name)? {
        Value::Number(number) => number.as_u64().and_then(|port| u16::try_from(port).ok()),
        Value::String(text) => text.trim().parse::<u16>().ok(),
        _ => None,
    }
    .filter(|port| *port > 0)
}

/// The configurations of `.claude/launch.json` at `root`, in order. A configuration without a
/// name or a command is left out.
pub fn launch_json(root: &Path) -> Vec<Spec> {
    let Ok(text) = std::fs::read_to_string(root.join(".claude").join("launch.json")) else { return Vec::new() };
    let Ok(parsed) = serde_json::from_str::<Value>(&strip_jsonc(&text)) else {
        tracing::warn!("preview: {}/.claude/launch.json is not JSON; it is left out", root.display());
        return Vec::new();
    };
    let mut specs = Vec::new();
    for config in parsed.get("configurations").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_object) {
        let Some(name) = text_field(config, "name") else { continue };
        let Some(executable) = text_field(config, "runtimeExecutable") else { continue };
        let mut words = vec![executable];
        words.extend(config.get("runtimeArgs").and_then(Value::as_array).into_iter().flatten().filter_map(|arg| match arg {
            Value::String(text) => Some(text.clone()),
            Value::Number(number) => Some(number.to_string()),
            _ => None,
        }));
        let env: Vec<(String, String)> = config
            .get("env")
            .and_then(Value::as_object)
            .map(|env| {
                env.iter()
                    .filter_map(|(key, value)| match value {
                        Value::String(text) => Some((key.clone(), text.clone())),
                        Value::Number(_) | Value::Bool(_) => Some((key.clone(), value.to_string())),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        specs.push(Spec {
            name,
            source: sources::PROJECT.to_owned(),
            program: Program::Words(words),
            url: text_field(config, "url"),
            port: port_field(config, "port"),
            auto_port: config.get("autoPort").and_then(Value::as_bool).unwrap_or(true),
            cwd: text_field(config, "cwd").filter(|cwd| cwd != "." && cwd != "./"),
            env,
            ready: None,
        });
    }
    specs
}

/// A `Procfile`'s `web` line at `root`.
pub fn procfile(root: &Path) -> Option<Spec> {
    let text = std::fs::read_to_string(root.join("Procfile")).ok()?;
    let line = text.lines().find_map(|line| line.trim().strip_prefix("web:").map(str::trim).filter(|command| !command.is_empty()))?;
    Some(Spec {
        name: "web".to_owned(),
        source: sources::PROJECT.to_owned(),
        program: Program::Line(line.to_owned()),
        url: None,
        port: None,
        auto_port: true,
        cwd: None,
        env: Vec::new(),
        ready: None,
    })
}

/// The first port `devcontainer.json` forwards (`.devcontainer/devcontainer.json` or
/// `.devcontainer.json`): a hint only.
pub fn forwarded_port(root: &Path) -> Option<u16> {
    for path in [root.join(".devcontainer").join("devcontainer.json"), root.join(".devcontainer.json")] {
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let Ok(parsed) = serde_json::from_str::<Value>(&strip_jsonc(&text)) else { continue };
        let first = parsed.get("forwardPorts").and_then(Value::as_array).into_iter().flatten().find_map(|port| match port {
            Value::Number(number) => number.as_u64().and_then(|port| u16::try_from(port).ok()),
            // "service:port" names a port of another container: not this app's.
            Value::String(text) => text.trim().parse::<u16>().ok(),
            _ => None,
        });
        if first.is_some() {
            return first;
        }
    }
    None
}

/// The active language plugins' descriptions (one that does not answer now declares nothing).
async fn descriptions(core: &Core) -> Vec<Description> {
    let Ok(listed) = core.frame.call("frame.plugins.list", json!({})).await else { return Vec::new() };
    let mut out = Vec::new();
    for entry in listed.get("plugins").and_then(Value::as_array).into_iter().flatten() {
        let field = |name: &str| entry.get(name).and_then(Value::as_str).unwrap_or("");
        if field("contract") != LANG || field("state") != "active" {
            continue;
        }
        if let Ok(description) = core.frame.call(&format!("{}.describe", field("category")), json!({})).await.and_then(parse_params::<Description>) {
            out.push(description);
        }
    }
    out
}

/// A language plugin's server as a service.
fn lang_spec(server: servers::Resolved, name: String, cwd: Option<String>) -> Spec {
    let port = url_port(&server.url);
    Spec {
        name,
        source: sources::LANG.to_owned(),
        program: Program::Words(server.command),
        url: Some(server.url),
        port,
        auto_port: true,
        cwd,
        env: Vec::new(),
        ready: server.ready,
    }
}

/// The language plugins' server for the project at `root`, when one applies.
fn lang_server(descriptions: &[Description], root: &Path) -> Option<Spec> {
    let server = servers::first(root, descriptions, std::env::var_os("PATH").as_deref())?;
    let name = server.name.clone();
    Some(lang_spec(server, name, None))
}

/// Whether `spec` runs in `folder` (a folder directly under the root): it is its `cwd`, or a word
/// of its command names it (`npm run dev --prefix client`, `--prefix=client`).
fn runs_in(spec: &Spec, folder: &str) -> bool {
    let names = |text: &str| text.trim_start_matches("./").trim_end_matches('/') == folder;
    let words: Vec<&str> = match &spec.program {
        Program::Words(words) => words.iter().map(String::as_str).collect(),
        Program::Line(line) => line.split_whitespace().collect(),
    };
    spec.cwd.as_deref().is_some_and(names) || words.iter().any(|word| names(word) || word.rsplit('=').next().is_some_and(names))
}

/// The folders directly under `root` that serve themselves and that none of `specs` runs: a
/// language plugin's server applies to the folder and runs the folder's own package script (a
/// folder that only holds a page is not an app of the project). By name; hidden folders and the
/// language plugins' build folders (`node_modules`, `target`) are not looked at.
fn folder_servers(descriptions: &[Description], root: &Path, specs: &[Spec]) -> Vec<Spec> {
    let mut folders: Vec<String> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.') && !descriptions.iter().any(|description| description.caches.contains(name)))
        .collect();
    folders.sort();
    let path = std::env::var_os("PATH");
    let mut found = Vec::new();
    for folder in folders {
        if specs.iter().any(|spec| spec.name == folder || runs_in(spec, &folder)) {
            continue;
        }
        let Some(server) = servers::first(&root.join(&folder), descriptions, path.as_deref()) else { continue };
        if servers::script_of(&server.command).is_none() {
            continue;
        }
        found.push(lang_spec(server, folder.clone(), Some(folder)));
    }
    found
}

/// The port an address names.
fn url_port(url: &str) -> Option<u16> {
    crate::net::parse(url).map(|address| address.port).filter(|port| *port > 0)
}

/// What the person's records make of `declared`: same name replaces, a new name comes after.
pub fn with_commands(mut declared: Vec<Spec>, commands: &[CommandRecord]) -> Vec<Spec> {
    for command in commands {
        let program = Program::Line(command.command.clone());
        match declared.iter_mut().find(|spec| spec.name == command.name) {
            Some(spec) => {
                spec.program = program;
                spec.source = sources::PERSON.to_owned();
                spec.cwd = None;
                spec.ready = None;
                if let Some(url) = &command.url {
                    spec.port = url_port(url);
                    spec.url = Some(url.clone());
                }
            }
            None => declared.push(Spec {
                name: command.name.clone(),
                source: sources::PERSON.to_owned(),
                program,
                url: command.url.clone(),
                port: command.url.as_deref().and_then(url_port),
                auto_port: true,
                cwd: None,
                env: Vec::new(),
                ready: None,
            }),
        }
    }
    declared
}

/// Every service to run for the project at `root` (the project's root, or a copy of its tree),
/// in order.
pub async fn resolve(core: &Core, project_id: &str, root: &Path) -> Result<Vec<Spec>, RpcError> {
    let mut declared = launch_json(root);
    if declared.is_empty()
        && let Some(web) = procfile(root)
    {
        declared.push(web);
    }
    let descriptions = descriptions(core).await;
    if declared.is_empty()
        && let Some(server) = lang_server(&descriptions, root)
    {
        declared.push(server);
    }
    let commands = core.store.commands(project_id).await?;
    let mut specs = with_commands(declared, &commands);
    let folders = folder_servers(&descriptions, root, &specs);
    specs.extend(folders);
    if let Some(hint) = forwarded_port(root) {
        for spec in specs.iter_mut().filter(|spec| spec.port.is_none()) {
            spec.port = Some(hint);
        }
    }
    Ok(specs)
}
