//! The full pack: a release file named in the release catalog (entry `templates-full`, one file
//! under `any`), downloaded on first use, checked against the catalog's size and SHA-256 (like a
//! model file in the shared models folder: written as `.part`, checked, then renamed), and
//! unpacked into `<home>/templates/full/<version>/`. A file that does not match is never used.

use crate::library;
use cc_protocol::PluginEnv;
use cc_protocol::contracts::templates::FULL_PACK_ENTRY;
use cc_protocol::release::{self, ANY, Asset};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use tokio::io::AsyncWriteExt;

pub const FULL: &str = "full";

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(concat!("CortexCode-templates/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|error| format!("cannot start the HTTP client: {error}"))
}

/// The full pack's version and file as the catalog names them.
pub async fn offered() -> Result<Option<(String, Asset)>, String> {
    let client = client()?;
    let url = release::catalog_url(release::DEFAULT_REPO);
    let response = client.get(&url).send().await.map_err(|error| format!("cannot reach the release catalog ({error})"))?;
    if !response.status().is_success() {
        return Err(format!("the release catalog answered {}", response.status()));
    }
    let bytes = response.bytes().await.map_err(|error| format!("cannot read the release catalog ({error})"))?;
    let catalog = release::parse_catalog(&bytes)?;
    Ok(catalog.plugins.get(FULL_PACK_ENTRY).and_then(|entry| entry.file_for(ANY).map(|asset| (entry.version.clone(), asset.clone()))))
}

/// Whether this version of the full pack is installed.
pub fn installed(env: &PluginEnv, version: &str) -> bool {
    library::fetched_root(env).join(FULL).join(version).join("registry.json").is_file()
}

/// Download, check and unpack the full pack; `progress` gets each line to show.
pub async fn fetch(env: &PluginEnv, version: &str, asset: &Asset, mut progress: impl FnMut(String)) -> Result<PathBuf, String> {
    if asset.name.is_empty() || asset.name.contains('/') || asset.name.starts_with('.') {
        return Err(format!("the catalog names the file `{}`, which is not a plain file name", asset.name));
    }
    let root = library::fetched_root(env);
    let downloads = root.join(".downloads");
    tokio::fs::create_dir_all(&downloads).await.map_err(|error| format!("cannot create {}: {error}", downloads.display()))?;
    let partial = downloads.join(format!("{}.part", asset.name));
    let archive = downloads.join(&asset.name);
    let client = client()?;
    let mut response = client.get(&asset.url).send().await.map_err(|error| format!("cannot download the pack ({error})"))?;
    if !response.status().is_success() {
        return Err(format!("the pack's download answered {}", response.status()));
    }
    let mut file = tokio::fs::File::create(&partial).await.map_err(|error| format!("cannot write {}: {error}", partial.display()))?;
    let mut hasher = Sha256::new();
    let mut received: u64 = 0;
    let mut reported = 0;
    progress(format!("Downloading the full library ({} MB)", asset.size / 1_000_000));
    while let Some(chunk) = response.chunk().await.map_err(|error| format!("the download broke off ({error}); it starts again next time"))? {
        hasher.update(&chunk);
        file.write_all(&chunk).await.map_err(|error| format!("cannot write {}: {error}", partial.display()))?;
        received += chunk.len() as u64;
        let percent = if asset.size > 0 { (received * 100 / asset.size).min(100) } else { 0 };
        if percent >= reported + 10 {
            reported = percent;
            progress(format!("Downloaded {percent}%"));
        }
    }
    file.flush().await.map_err(|error| error.to_string())?;
    drop(file);
    let digest: String = hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    if received != asset.size || digest != asset.sha256.to_ascii_lowercase() {
        let _ = tokio::fs::remove_file(&partial).await;
        return Err("the downloaded pack does not match the catalog (size or checksum); it was not used".to_owned());
    }
    tokio::fs::rename(&partial, &archive).await.map_err(|error| format!("cannot keep {}: {error}", archive.display()))?;
    let target = root.join(FULL).join(version);
    let staging = root.join(FULL).join(format!(".{version}.unpacking"));
    let _ = tokio::fs::remove_dir_all(&staging).await;
    tokio::fs::create_dir_all(&staging).await.map_err(|error| format!("cannot create {}: {error}", staging.display()))?;
    untar(&archive, &staging).await?;
    if !staging.join("registry.json").is_file() {
        let _ = tokio::fs::remove_dir_all(&staging).await;
        return Err("the pack holds no registry.json; it was not used".to_owned());
    }
    let _ = tokio::fs::remove_dir_all(&target).await;
    tokio::fs::rename(&staging, &target).await.map_err(|error| format!("cannot install the pack: {error}"))?;
    let _ = tokio::fs::remove_file(&archive).await;
    progress("The full library is installed".to_owned());
    Ok(target)
}

async fn untar(archive: &Path, dir: &Path) -> Result<(), String> {
    let output = tokio::process::Command::new("tar")
        .arg("-xzf")
        .arg(archive)
        .arg("-C")
        .arg(dir)
        .output()
        .await
        .map_err(|error| format!("cannot run tar: {error}"))?;
    if !output.status.success() {
        return Err(format!("cannot unpack the pack: {}", String::from_utf8_lossy(&output.stderr).trim()));
    }
    Ok(())
}
