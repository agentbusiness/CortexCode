//! How a project is served for a look, read from the language plugins' descriptions (`servers`):
//! the command that serves it and the address it answers on, so a check of the built page knows
//! what to start and where to open it. Shared by every consumer (the design plugin's
//! `design.serve.resolve`, the hosts that run a screen check), so they all pick the same server.
//!
//! A server applies when one of its marker files (`when`) exists at the project root (no markers:
//! it always applies) and every program it `requires` is found on the PATH its command runs with
//! ([`super::verifiers::search_dirs`]). A lookup only, no process is started.
//!
//! A command that runs a package script (`npm run dev`, `npm start`, `pnpm dev`, `yarn preview`)
//! applies only when the project's `package.json` has that script, and the script is read for the
//! port it names (`--port 4000`, `-p 4000`, `PORT=4000`): that port replaces the declared one.
//! Servers that run the project's own script come before the others, because a project that
//! declares how it is served is served that way (a page of a bundled app is not its `index.html`).

use super::verifiers::{found, search_dirs};
use super::{Description, Server};
use std::path::{Path, PathBuf};

/// A server that applies to a project, with its address as the project's own script sets it.
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    pub name: String,
    pub command: Vec<String>,
    pub url: String,
    pub ready: Option<String>,
}

/// Package managers whose `run <script>` (and bare `<script>`) runs a `package.json` script.
const MANAGERS: &[&str] = &["npm", "pnpm", "yarn", "bun"];
/// Words after a package manager that are its own commands, not scripts.
const OWN_COMMANDS: &[&str] = &[
    "add", "audit", "build", "ci", "create", "dedupe", "dlx", "exec", "i", "init", "install", "link", "outdated", "pack", "publish", "rebuild", "remove", "run", "test",
    "uninstall", "update", "upgrade", "x",
];

/// The `package.json` script a command runs: `npm run dev` -> `dev`, `npm start` -> `start`,
/// `pnpm dev` -> `dev`; None for any other command.
pub fn script_of(command: &[String]) -> Option<&str> {
    let manager = command.first()?.rsplit('/').next()?;
    if !MANAGERS.contains(&manager) {
        return None;
    }
    let word = command.get(1)?.as_str();
    if word == "run" || word == "run-script" {
        return command.get(2).map(String::as_str).filter(|script| !script.starts_with('-'));
    }
    if word == "start" {
        return Some("start");
    }
    // `pnpm dev`, `yarn dev`, `bun dev`: a bare word that is not the manager's own command.
    (manager != "npm" && !word.starts_with('-') && !OWN_COMMANDS.contains(&word)).then_some(word)
}

/// The text of a script of the project's `package.json`; None when the file or the script is
/// missing.
pub fn package_script(root: &Path, script: &str) -> Option<String> {
    let text = std::fs::read_to_string(root.join("package.json")).ok()?;
    let package: serde_json::Value = serde_json::from_str(&text).ok()?;
    package.get("scripts")?.get(script)?.as_str().map(str::to_owned)
}

/// The port a command line names: `--port 4000`, `--port=4000`, `-p 4000`, `PORT=4000`.
pub fn port_in(line: &str) -> Option<u16> {
    let words: Vec<&str> = line.split_whitespace().collect();
    for (at, word) in words.iter().enumerate() {
        let word = word.trim_matches(['"', '\'']);
        if let Some(value) = word.strip_prefix("--port=").or_else(|| word.strip_prefix("-p=")).or_else(|| word.strip_prefix("PORT="))
            && let Ok(port) = value.trim_matches(['"', '\'']).parse::<u16>()
        {
            return Some(port);
        }
        if (word == "--port" || word == "-p")
            && let Some(port) = words.get(at + 1).and_then(|next| next.trim_matches(['"', '\'']).parse::<u16>().ok())
        {
            return Some(port);
        }
    }
    None
}

/// `url` with its port replaced (`http://localhost:5173/app` and 4000 -> `http://localhost:4000/app`).
pub fn with_port(url: &str, port: u16) -> String {
    let Some((scheme, rest)) = url.split_once("://") else { return url.to_owned() };
    let (authority, path) = match rest.find('/') {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, "/"),
    };
    // A bracketed IPv6 host keeps its colons.
    let host = match authority.rfind(':') {
        Some(at) if !authority[at..].contains(']') => &authority[..at],
        _ => authority,
    };
    format!("{scheme}://{host}:{port}{path}")
}

fn resolve(root: &Path, server: &Server, dirs: &[PathBuf]) -> Option<(bool, Resolved)> {
    if server.command.is_empty() || server.url.is_empty() {
        return None;
    }
    if !(server.when.is_empty() || server.when.iter().any(|marker| root.join(marker).exists())) {
        return None;
    }
    if !server.requires.iter().all(|program| found(program, dirs)) {
        return None;
    }
    let mut url = server.url.clone();
    let scripted = match script_of(&server.command) {
        Some(script) => {
            let text = package_script(root, script)?;
            if let Some(port) = port_in(&text) {
                url = with_port(&url, port);
            }
            true
        }
        None => false,
    };
    // Arguments handed to the script on the command itself come last and win.
    if let Some(port) = port_in(&server.command.join(" ")) {
        url = with_port(&url, port);
    }
    Some((scripted, Resolved { name: server.name.clone(), command: server.command.clone(), url, ready: server.ready.clone() }))
}

/// The servers that apply to the project at `root`: those that run its own package scripts
/// first, each group in the order declared. `dirs` is where required programs are looked up
/// ([`search_dirs`]).
pub fn applicable(root: &Path, descriptions: &[Description], dirs: &[PathBuf]) -> Vec<Resolved> {
    let mut scripted = Vec::new();
    let mut plain = Vec::new();
    for server in descriptions.iter().flat_map(|description| description.servers.iter()) {
        if let Some((own_script, resolved)) = resolve(root, server, dirs) {
            let group = if own_script { &mut scripted } else { &mut plain };
            if !group.contains(&resolved) {
                group.push(resolved);
            }
        }
    }
    scripted.extend(plain);
    scripted
}

/// The server to use for the project at `root`: the first that applies. `path_var` is the process
/// PATH the command runs with.
pub fn first(root: &Path, descriptions: &[Description], path_var: Option<&std::ffi::OsStr>) -> Option<Resolved> {
    applicable(root, descriptions, &search_dirs(descriptions, path_var)).into_iter().next()
}
