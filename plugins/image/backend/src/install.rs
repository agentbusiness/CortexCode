//! Getting a model's files onto disk in the models folder every Cortex app shares
//! (`~/.cortex-models`, `cortex_shared_models`, docs/SHARED-MODELS.md), on first use.
//!
//! With each revision folder's download lock held, a file already there at its pinned size
//! (another app may have just fetched it) is used when its SHA-256 matches; else it is downloaded
//! with resume to `<file>.part`, checked, and renamed into place. A check is recorded in the graph
//! (`(:ModelFile {key: path, bytes, modified_ns, digest})-[:ON]->(:Machine)`, the record the model
//! plugins keep), valid while the file's size and modification time are the same, so later checks
//! need no hashing. Progress is reported as it goes; a stop is honoured between chunks.

use crate::catalog::FileSpec;
use crate::store::Store;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

/// What the download reports: bytes done of all the files, and a note (waiting for another app).
pub type Report<'a> = &'a (dyn Fn(u64, u64, &str) + Send + Sync);

/// Whether the file is in place at its pinned size (not checked further: for the download size).
pub fn present(file: &FileSpec, models: &Path) -> bool {
    std::fs::metadata(file.path(models)).is_ok_and(|meta| meta.len() == file.bytes)
}

fn modified_ns(path: &Path) -> Option<u64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    modified.duration_since(std::time::UNIX_EPOCH).ok().map(|elapsed| elapsed.as_nanos() as u64)
}

/// Make every file present and checked; the path of each, in the order given.
pub async fn ensure(files: &[FileSpec], models: &Path, store: &Store, report: Report<'_>, cancel: &CancellationToken) -> Result<Vec<PathBuf>, String> {
    cortex_shared_models::ensure_root(models).map_err(|error| format!("cannot create {}: {error}", models.display()))?;
    let total: u64 = files.iter().map(|file| file.bytes).sum();
    let mut before = 0u64;
    let mut paths = Vec::new();
    for file in files {
        if cancel.is_cancelled() {
            return Err(STOPPED.to_owned());
        }
        let dir = file.dir(models);
        let target = file.path(models);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        }
        if recorded_ok(store, &target, file).await {
            before += file.bytes;
            paths.push(target);
            continue;
        }
        // Another app downloading the same revision holds its lock: wait for it, then look again.
        let failed = |error: std::io::Error| format!("cannot lock {}: {error}", dir.join(cortex_shared_models::LOCK).display());
        let _lock = match cortex_shared_models::try_lock(&dir).map_err(failed)? {
            Some(lock) => lock,
            None => {
                report(before, total, "waiting while another Cortex app downloads this model");
                let locked = dir.clone();
                tokio::task::spawn_blocking(move || cortex_shared_models::lock(&locked)).await.map_err(|error| error.to_string())?.map_err(failed)?
            }
        };
        if std::fs::metadata(&target).is_ok_and(|meta| meta.len() == file.bytes) {
            if hash(&target).await? == file.sha256 {
                record(store, &target, &file.sha256).await;
                before += file.bytes;
                paths.push(target);
                continue;
            }
            tracing::warn!(file = %target.display(), "a model file does not match its pinned digest; downloading it again");
            let _ = std::fs::remove_file(&target);
        }
        let leaf = target.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "model".to_owned());
        let part = target.with_file_name(format!("{leaf}.part"));
        download(file, &part, before, total, report, cancel).await?;
        let sha = hash(&part).await?;
        if sha != file.sha256 {
            let _ = std::fs::remove_file(&part);
            return Err(format!("{} arrived damaged (its digest does not match). Try again.", file.name));
        }
        std::fs::rename(&part, &target).map_err(|error| format!("cannot move {} into place: {error}", part.display()))?;
        record(store, &target, &sha).await;
        before += file.bytes;
        paths.push(target);
    }
    report(total, total, "");
    Ok(paths)
}

pub const STOPPED: &str = "stopped";

async fn recorded_ok(store: &Store, path: &Path, file: &FileSpec) -> bool {
    let Some(modified) = modified_ns(path) else { return false };
    if !std::fs::metadata(path).is_ok_and(|meta| meta.len() == file.bytes) {
        return false;
    }
    match store.model_file(&path.to_string_lossy()).await {
        Ok(Some((bytes, recorded_modified, digest))) => bytes == file.bytes && recorded_modified == modified && digest == file.sha256,
        _ => false,
    }
}

async fn record(store: &Store, path: &Path, sha256: &str) {
    let (Ok(meta), Some(modified)) = (std::fs::metadata(path), modified_ns(path)) else { return };
    if let Err(error) = store.put_model_file(&path.to_string_lossy(), meta.len(), modified, sha256).await {
        tracing::warn!("image: the check of {} could not be recorded: {}", path.display(), error.message);
    }
}

/// The SHA-256 of `path`, hashed on a blocking thread.
async fn hash(path: &Path) -> Result<String, String> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut input = std::fs::File::open(&path).map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; 8 << 20];
        loop {
            let read = input.read(&mut buffer).map_err(|error| format!("cannot read {}: {error}", path.display()))?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        Ok(hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect())
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Fetch `file` into `part`, resuming what an earlier attempt left there.
async fn download(file: &FileSpec, part: &Path, before: u64, total: u64, report: Report<'_>, cancel: &CancellationToken) -> Result<(), String> {
    use futures_util::StreamExt;
    let url = file.url();
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(120))
        .build()
        .map_err(|error| format!("http client: {error}"))?;
    let mut attempts = 0u32;
    loop {
        attempts += 1;
        let have = std::fs::metadata(part).map(|meta| meta.len()).unwrap_or(0);
        if have > file.bytes {
            let _ = std::fs::remove_file(part);
            continue;
        }
        if have == file.bytes {
            return Ok(());
        }
        let mut request = client.get(&url);
        if have > 0 {
            request = request.header(reqwest::header::RANGE, format!("bytes={have}-"));
        }
        let outcome: Result<(), String> = async {
            let response = request.send().await.map_err(|error| format!("the download did not start ({error})"))?;
            let status = response.status();
            if !status.is_success() {
                return Err(format!("the download of {} was refused (HTTP {status})", file.name));
            }
            let resumed = status == reqwest::StatusCode::PARTIAL_CONTENT;
            let mut out = std::fs::OpenOptions::new()
                .create(true)
                .append(resumed)
                .write(true)
                .truncate(!resumed)
                .open(part)
                .map_err(|error| format!("cannot write {}: {error}", part.display()))?;
            let mut written = if resumed { have } else { 0 };
            let mut stream = response.bytes_stream();
            let mut last = Instant::now();
            loop {
                let chunk = tokio::select! {
                    chunk = stream.next() => chunk,
                    _ = cancel.cancelled() => return Err(STOPPED.to_owned()),
                };
                let Some(chunk) = chunk else { break };
                let chunk = chunk.map_err(|error| format!("the download was interrupted ({error})"))?;
                if chunk.len() as u64 > file.bytes - written {
                    return Err("the server sent more than the pinned file size".to_owned());
                }
                out.write_all(&chunk).map_err(|error| format!("cannot write {}: {error}", part.display()))?;
                written += chunk.len() as u64;
                if last.elapsed() >= Duration::from_millis(500) {
                    report(before + written, total, "");
                    last = Instant::now();
                }
            }
            out.flush().map_err(|error| error.to_string())?;
            if written != file.bytes {
                return Err(format!("the download ended at {written} of {} bytes", file.bytes));
            }
            Ok(())
        }
        .await;
        match outcome {
            Ok(()) => return Ok(()),
            Err(error) if error == STOPPED => return Err(error),
            Err(error) if attempts < 20 => {
                report(before + have, total, &format!("retrying after: {error}"));
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(u64::from(attempts.min(10)) * 2)) => {}
                    _ = cancel.cancelled() => return Err(STOPPED.to_owned()),
                }
            }
            Err(error) => return Err(error),
        }
    }
}
