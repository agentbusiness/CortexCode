//! Files sent to a member as a stream (`mesh.file.send`, served as `mesh.file.put`): what a lent
//! picture job needs on the lender (the picture to change, its mask). The stream starts with one
//! `Req {name, bytes, sha256}`; the file's bytes follow as they are, any size (a frame envelope's
//! 64 MiB limit does not apply), and one `Res {path, bytes}` answers once they are written and
//! checked. Files land in `<home>/mesh/inbox/` (bytes, not records) and are removed a day later.

use crate::service::Mesh;
use cc_protocol::codec::{read_message, write_message};
use cc_protocol::contracts::mesh::{FileSent, INBOX_DIR};
use cc_protocol::contracts::model::pictures;
use cc_protocol::{Message, RpcError, codes};
use iroh::endpoint::{RecvStream, SendStream};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// A file in the inbox is removed after this long.
const KEEP: Duration = Duration::from_secs(24 * 3600);

pub fn inbox(home: &Path) -> PathBuf {
    home.join(INBOX_DIR)
}

/// The name's extension, kept when it is plain (`png`, `jpg`).
fn extension(name: &str) -> String {
    Path::new(name).extension().map(|ext| ext.to_string_lossy().to_ascii_lowercase()).filter(|ext| ext.len() <= 8 && ext.chars().all(|c| c.is_ascii_alphanumeric())).unwrap_or_else(|| "bin".to_owned())
}

/// Whether every file a lent picture job names is a picture key or a file a member sent here.
pub fn lent_paths_ok(home: &Path, params: &Value) -> bool {
    let inbox = std::fs::canonicalize(inbox(home)).unwrap_or_else(|_| inbox(home));
    let fits = |given: &str| {
        let given = given.trim();
        if given.starts_with("pic-") || given.starts_with("picture:pic-") {
            return true;
        }
        std::fs::canonicalize(given).is_ok_and(|path| path.starts_with(&inbox))
    };
    let named = pictures::FILE_PARAMS.iter().filter_map(|param| params.get(*param).and_then(Value::as_str)).all(fits);
    let references = params.get("references").and_then(Value::as_array).is_none_or(|list| list.iter().filter_map(Value::as_str).all(fits));
    named && references
}

/// The serving side: the stream's bytes into the inbox, checked against the hash it named.
pub async fn receive(home: &Path, params: &Value, send: &mut SendStream, recv: &mut RecvStream) -> Result<(), String> {
    let answer = |outcome: Result<Value, RpcError>| match outcome {
        Ok(result) => Message::Res { id: 1, ok: true, result: Some(result), error: None },
        Err(error) => Message::Res { id: 1, ok: false, result: None, error: Some(error) },
    };
    let name = params.get("name").and_then(Value::as_str).unwrap_or("file");
    let bytes = params.get("bytes").and_then(Value::as_u64).unwrap_or(0);
    let expected = params.get("sha256").and_then(Value::as_str).unwrap_or_default().to_ascii_lowercase();
    if expected.len() != 64 || !expected.chars().all(|c| c.is_ascii_hexdigit()) {
        let _ = write_message(send, &answer(Err(RpcError::invalid_params("`sha256` is the file's hash, hex")))).await;
        return Ok(());
    }
    let dir = inbox(home);
    let _ = std::fs::create_dir_all(&dir);
    sweep(&dir);
    let path = dir.join(format!("{expected}.{}", extension(name)));
    let partial = dir.join(format!("{expected}.part"));
    let outcome = async {
        let mut file = tokio::fs::File::create(&partial).await.map_err(|e| format!("cannot write the file here: {e}"))?;
        let mut hasher = Sha256::new();
        let mut left = bytes;
        let mut chunk = vec![0u8; 256 * 1024];
        while left > 0 {
            let want = chunk.len().min(usize::try_from(left).unwrap_or(usize::MAX));
            let read = recv.read(&mut chunk[..want]).await.map_err(|e| format!("the file stopped arriving: {e}"))?;
            let Some(read) = read.filter(|read| *read > 0) else { return Err("the file stopped arriving before its end".to_owned()) };
            hasher.update(&chunk[..read]);
            file.write_all(&chunk[..read]).await.map_err(|e| format!("cannot write the file here: {e}"))?;
            left -= read as u64;
        }
        file.flush().await.map_err(|e| e.to_string())?;
        let got = hex::encode(hasher.finalize());
        if got != expected {
            return Err("the file arrived changed; send it again".to_owned());
        }
        tokio::fs::rename(&partial, &path).await.map_err(|e| e.to_string())?;
        Ok::<(), String>(())
    }
    .await;
    let message = match outcome {
        Ok(()) => answer(Ok(json!({ "path": path.to_string_lossy(), "bytes": bytes }))),
        Err(why) => {
            let _ = std::fs::remove_file(&partial);
            answer(Err(RpcError::new(codes::UNAVAILABLE, why).retryable()))
        }
    };
    write_message(send, &message).await.map_err(|e| e.to_string())
}

/// Files older than a day go.
fn sweep(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let old = entry.metadata().and_then(|meta| meta.modified()).ok().and_then(|modified| modified.elapsed().ok()).is_some_and(|age| age > KEEP);
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

impl Mesh {
    /// One file to a member's inbox, as a stream.
    pub async fn file_send(&self, node: &str, path: &str) -> Result<FileSent, RpcError> {
        let connection = self.connection(node).ok_or_else(|| RpcError::new(codes::UNAVAILABLE, "the member is not reachable now").retryable())?;
        let source = PathBuf::from(path);
        let meta = tokio::fs::metadata(&source).await.map_err(|_| RpcError::not_found(format!("{path} is not on this computer")))?;
        let hash = {
            let source = source.clone();
            tokio::task::spawn_blocking(move || -> Result<String, String> {
                use std::io::Read;
                let mut file = std::fs::File::open(&source).map_err(|e| e.to_string())?;
                let mut hasher = Sha256::new();
                let mut chunk = vec![0u8; 256 * 1024];
                loop {
                    let read = file.read(&mut chunk).map_err(|e| e.to_string())?;
                    if read == 0 {
                        break;
                    }
                    hasher.update(&chunk[..read]);
                }
                Ok(hex::encode(hasher.finalize()))
            })
            .await
            .map_err(|e| RpcError::internal(e.to_string()))?
            .map_err(RpcError::internal)?
        };
        let (mut send, mut recv) = connection.open_bi().await.map_err(|e| RpcError::new(codes::UNAVAILABLE, format!("cannot open a stream to the member: {e}")).retryable())?;
        let name = source.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let request = Message::Req { id: 1, method: "mesh.file.put".to_owned(), params: json!({ "name": name, "bytes": meta.len(), "sha256": hash }) };
        write_message(&mut send, &request).await.map_err(|e| RpcError::new(codes::UNAVAILABLE, e.to_string()).retryable())?;
        let mut file = tokio::fs::File::open(&source).await.map_err(|e| RpcError::internal(e.to_string()))?;
        let mut chunk = vec![0u8; 256 * 1024];
        loop {
            let read = file.read(&mut chunk).await.map_err(|e| RpcError::internal(e.to_string()))?;
            if read == 0 {
                break;
            }
            send.write_all(&chunk[..read]).await.map_err(|e| RpcError::new(codes::CONNECTION_CLOSED, format!("the member stopped taking the file: {e}")).retryable())?;
        }
        let _ = send.finish();
        match read_message(&mut recv).await {
            Ok(Some(Message::Res { ok: true, result, .. })) => serde_json::from_value(result.unwrap_or(Value::Null)).map_err(|e| RpcError::internal(e.to_string())),
            Ok(Some(Message::Res { error, .. })) => Err(error.unwrap_or_else(|| RpcError::internal("the member refused the file"))),
            _ => Err(RpcError::new(codes::CONNECTION_CLOSED, "the member closed the stream").retryable()),
        }
    }
}
