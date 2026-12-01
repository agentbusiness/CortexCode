//! The operator's configuration file (`gateway.example.toml` documents every key).

use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub domain: String,
    pub data_dir: PathBuf,
    #[serde(default = "default_https")]
    pub https: String,
    #[serde(default = "default_http")]
    pub http: String,
    #[serde(default)]
    pub relays: Vec<String>,
    #[serde(default)]
    pub allow: Vec<String>,
    #[serde(default = "default_sites")]
    pub max_sites_per_node: usize,
    #[serde(default = "default_bytes")]
    pub max_bytes_per_node: u64,
    /// Files a computer sent that no site of its uses yet (sent for a site not put yet).
    #[serde(default = "default_unreferenced_bytes")]
    pub max_unreferenced_bytes_per_node: u64,
    #[serde(default = "default_ip_rate")]
    pub ip_rate: f64,
    #[serde(default = "default_ip_burst")]
    pub ip_burst: f64,
    #[serde(default = "default_site_rate")]
    pub site_rate: f64,
    #[serde(default = "default_site_burst")]
    pub site_burst: f64,
    #[serde(default)]
    pub takedown_file: Option<PathBuf>,
    #[serde(default = "default_notice")]
    pub takedown_notice: String,
    #[serde(default)]
    pub acme: Option<Acme>,
    #[serde(default)]
    pub cert_file: Option<PathBuf>,
    #[serde(default)]
    pub key_file: Option<PathBuf>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Acme {
    #[serde(default = "default_lego")]
    pub lego: PathBuf,
    pub email: String,
    pub dns: String,
    #[serde(default)]
    pub accept_tos: bool,
    #[serde(default)]
    pub staging: bool,
}

fn default_https() -> String {
    "0.0.0.0:443".to_owned()
}
fn default_http() -> String {
    "0.0.0.0:80".to_owned()
}
fn default_sites() -> usize {
    20
}
fn default_bytes() -> u64 {
    2_000_000_000
}
fn default_unreferenced_bytes() -> u64 {
    500_000_000
}
fn default_ip_rate() -> f64 {
    20.0
}
fn default_ip_burst() -> f64 {
    200.0
}
fn default_site_rate() -> f64 {
    200.0
}
fn default_site_burst() -> f64 {
    2000.0
}
fn default_notice() -> String {
    "This site was taken down after a report.".to_owned()
}
fn default_lego() -> PathBuf {
    PathBuf::from("/usr/local/bin/lego")
}

impl Config {
    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let mut config: Config = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        // Hosts are compared in lowercase (a browser's `Host` is lowered before the match).
        config.domain = config.domain.trim().trim_end_matches('.').to_ascii_lowercase();
        if config.domain.is_empty() || config.domain.contains('/') {
            return Err("`domain` is the bare domain the gateway serves (example.net)".to_owned());
        }
        if config.acme.is_none() && (config.cert_file.is_none() || config.key_file.is_none()) {
            return Err("give [acme] (a certificate from Let's Encrypt), or cert_file and key_file".to_owned());
        }
        Ok(config)
    }

    pub fn blobs(&self) -> PathBuf {
        self.data_dir.join("blobs")
    }
}
