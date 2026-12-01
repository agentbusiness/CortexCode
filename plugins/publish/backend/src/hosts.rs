//! The places a project can go live, as data (`data/hosts/hosts.toml`): label, one line, what app
//! each takes, which starters it fits, what it asks for, which access modes it enforces, its
//! command-line tool and that tool's pinned version. Read fresh on every use, so the live folder's
//! edits apply at once.

use cc_protocol::PluginEnv;
use serde::Deserialize;

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Host {
    pub kind: String,
    pub label: String,
    #[serde(default)]
    pub line: String,
    #[serde(default)]
    pub takes: Vec<String>,
    #[serde(default)]
    pub fits: Vec<String>,
    #[serde(default)]
    pub needs: String,
    #[serde(default)]
    pub access: Vec<String>,
    #[serde(default)]
    pub rollback: bool,
    #[serde(default)]
    pub domain: bool,
    #[serde(default)]
    pub token_page: String,
    #[serde(default)]
    pub token_hint: String,
    /// An npm package run with npx.
    #[serde(default)]
    pub cli: String,
    /// A program found on the PATH.
    #[serde(default)]
    pub program: String,
    #[serde(default)]
    pub version: String,
    /// The quick link's flag that lets only invited people through (cloudflared's
    /// `--allowed-mail`, not confirmed): empty while unconfirmed, and a quick link is then for
    /// anyone with the address.
    #[serde(default)]
    pub invite_flag: String,
    #[serde(default)]
    pub verified: String,
}

impl Host {
    /// The npx line of its tool: `npx --yes <package>@<version>` (the newest when no version).
    pub fn npx(&self) -> String {
        let version = if self.version.trim().is_empty() { "latest" } else { self.version.trim() };
        format!("npx --yes {}@{version}", self.cli)
    }
}

#[derive(Debug, Default, Deserialize)]
struct File {
    #[serde(default)]
    host: Vec<Host>,
}

/// Every host, in the file's order. A missing or broken file is an empty list (the probe says so).
pub fn load(env: &PluginEnv) -> Result<Vec<Host>, String> {
    let dir = crate::skills::data_dir(env, "hosts").ok_or_else(|| "data/hosts is missing".to_owned())?;
    let path = dir.join("hosts.toml");
    let text = std::fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let file: File = toml::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(file.host)
}

pub fn find(env: &PluginEnv, kind: &str) -> Option<Host> {
    load(env).ok()?.into_iter().find(|host| host.kind == kind)
}
