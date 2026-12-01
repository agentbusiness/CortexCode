//! A container image sent to a member (`mesh.image.push`, `docs/BUILDER-PLAN.md` 8.3): publish
//! builds here and runs the image on a server node, with no registry and no SSH.
//!
//! 1. Here: `docker image inspect` gives the image's id and its layers (their diff ids).
//! 2. The member says what it has (`mesh.image.have`): the image itself (then nothing travels),
//!    or which of the layers its own images hold.
//! 3. `docker save` here is read entry by entry and streamed (`mesh.image.load`): each entry is a
//!    JSON header line and its bytes; a layer blob the member holds (`blobs/sha256/<diff id>`, the
//!    OCI layout `docker save` writes since Docker 25) goes as its header only.
//! 4. There, the entries are written into one archive under `<home>/mesh/images/`; each layer that
//!    did not travel is copied in from a `docker save` of one of the member's own images that
//!    holds it; `docker load` takes the archive, and it is removed.
//!
//! No frame envelope carries the bytes (its limit is 64 MiB); QUIC's flow control paces them.

use crate::service::Mesh;
use cc_protocol::codec::{read_message, write_message};
use cc_protocol::contracts::mesh::ImagePushResult;
use cc_protocol::{Message, RpcError, codes};
use iroh::endpoint::{RecvStream, SendStream};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tokio_util::sync::CancellationToken;

const CHUNK: usize = 256 * 1024;

/// One entry of the archive on the wire.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Piece {
    #[serde(default)]
    path: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    mode: u32,
    /// `file` | `dir` | `link`.
    #[serde(default)]
    kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    link: String,
    /// A layer the member holds: no bytes follow.
    #[serde(default)]
    skip: bool,
    /// The last header: nothing follows.
    #[serde(default)]
    end: bool,
}

fn docker(args: &[&str]) -> Result<String, String> {
    let output = Command::new("docker").args(args).output().map_err(|_| "Docker is not installed on this computer".to_owned())?;
    if !output.status.success() {
        let why = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if why.is_empty() { format!("docker {} failed", args.first().unwrap_or(&"")) } else { why });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// An image's id and its layers' diff ids.
fn inspect(image: &str) -> Result<(String, Vec<String>), String> {
    let text = docker(&["image", "inspect", "--format", "{{.Id}} {{json .RootFS.Layers}}", image])?;
    let (id, layers) = text.trim().split_once(' ').ok_or("Docker described the image in a way this app cannot read")?;
    let layers: Vec<String> = serde_json::from_str(layers).unwrap_or_default();
    Ok((id.to_owned(), layers))
}

/// Every layer the local images hold: diff id -> an image that holds it.
fn local_layers() -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Ok(ids) = docker(&["image", "ls", "-q", "--no-trunc"]) else { return out };
    let mut seen = HashSet::new();
    for id in ids.lines().map(str::trim).filter(|id| !id.is_empty()) {
        if !seen.insert(id.to_owned()) {
            continue;
        }
        if let Ok((_, layers)) = inspect(id) {
            for layer in layers {
                out.entry(layer).or_insert_with(|| id.to_owned());
            }
        }
    }
    out
}

/// The diff id a `docker save` entry is the blob of, when it is one.
fn blob_digest(path: &str) -> Option<String> {
    path.strip_prefix("blobs/sha256/").filter(|hex| hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit())).map(|hex| format!("sha256:{hex}"))
}

/// The member's side of step 2.
pub async fn have(params: &Value) -> Value {
    let id = params.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
    let wanted: Vec<String> = serde_json::from_value(params.get("layers").cloned().unwrap_or(Value::Null)).unwrap_or_default();
    let answer = tokio::task::spawn_blocking(move || {
        let present = !id.is_empty() && inspect(&id).is_ok_and(|(found, _)| found == id);
        if present {
            return json!({ "present": true, "have": [] });
        }
        let local = local_layers();
        let have: Vec<&String> = wanted.iter().filter(|layer| local.contains_key(*layer)).collect();
        json!({ "present": false, "have": have })
    })
    .await;
    answer.unwrap_or_else(|_| json!({ "present": false, "have": [] }))
}

/// Read a JSON header line from the stream.
async fn read_line(recv: &mut RecvStream) -> Result<Piece, String> {
    let mut line = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    loop {
        recv.read_exact(&mut byte).await.map_err(|e| format!("the image stopped arriving: {e}"))?;
        if byte[0] == b'\n' {
            break;
        }
        line.push(byte[0]);
        if line.len() > 64 * 1024 {
            return Err("an archive entry's header is too long".to_owned());
        }
    }
    serde_json::from_slice(&line).map_err(|e| format!("an archive entry's header is not readable: {e}"))
}

/// What the archive writer is given, in order.
enum Part {
    Header(Piece),
    Data(Vec<u8>),
}

/// Bytes of one entry, read from the channel as they come.
struct Incoming<'a> {
    rx: &'a mut tokio::sync::mpsc::Receiver<Part>,
    current: Vec<u8>,
    at: usize,
    left: u64,
}

impl Read for Incoming<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.left == 0 {
            return Ok(0);
        }
        if self.at >= self.current.len() {
            match self.rx.blocking_recv() {
                Some(Part::Data(data)) => {
                    self.current = data;
                    self.at = 0;
                }
                _ => return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "the image stopped arriving")),
            }
        }
        let n = buffer.len().min(self.current.len() - self.at).min(usize::try_from(self.left).unwrap_or(usize::MAX));
        buffer[..n].copy_from_slice(&self.current[self.at..self.at + n]);
        self.at += n;
        self.left -= n as u64;
        Ok(n)
    }
}

fn header_for(piece: &Piece, size: u64) -> tar::Header {
    let mut header = tar::Header::new_gnu();
    header.set_size(size);
    header.set_mode(if piece.mode == 0 { 0o644 } else { piece.mode });
    header.set_entry_type(match piece.kind.as_str() {
        "dir" => tar::EntryType::Directory,
        "link" => tar::EntryType::Symlink,
        _ => tar::EntryType::Regular,
    });
    header
}

/// The archive written from the parts; the layers that did not travel are copied in at the end
/// from the member's own images. Answers how many were filled in.
fn write_archive(path: &Path, mut rx: tokio::sync::mpsc::Receiver<Part>) -> Result<u32, String> {
    let file = std::fs::File::create(path).map_err(|e| format!("cannot write the image here: {e}"))?;
    let mut builder = tar::Builder::new(file);
    let mut skipped: Vec<Piece> = Vec::new();
    while let Some(part) = rx.blocking_recv() {
        let Part::Header(piece) = part else { return Err("the image arrived out of order".to_owned()) };
        if piece.end {
            break;
        }
        if piece.skip {
            skipped.push(piece);
            continue;
        }
        let mut header = header_for(&piece, if piece.kind == "file" { piece.size } else { 0 });
        match piece.kind.as_str() {
            "link" => builder.append_link(&mut header, &piece.path, &piece.link).map_err(|e| e.to_string())?,
            "dir" => builder.append_data(&mut header, &piece.path, std::io::empty()).map_err(|e| e.to_string())?,
            _ => {
                let reader = Incoming { rx: &mut rx, current: Vec::new(), at: 0, left: piece.size };
                builder.append_data(&mut header, &piece.path, reader).map_err(|e| e.to_string())?;
            }
        }
    }
    // The layers that stayed home: from a `docker save` of an image of this computer that holds
    // each, one save per image.
    let filled = skipped.len() as u32;
    if !skipped.is_empty() {
        let local = local_layers();
        let mut by_image: HashMap<String, Vec<String>> = HashMap::new();
        for piece in &skipped {
            let digest = blob_digest(&piece.path).ok_or("a layer that did not travel is not a blob")?;
            let image = local.get(&digest).ok_or("a layer this computer said it had is gone; push again")?;
            by_image.entry(image.clone()).or_default().push(piece.path.clone());
        }
        for (image, paths) in by_image {
            let mut child = Command::new("docker").args(["save", &image]).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
            let stdout = child.stdout.take().ok_or("docker save gave no output")?;
            let mut archive = tar::Archive::new(stdout);
            let mut wanted: HashSet<String> = paths.into_iter().collect();
            for entry in archive.entries().map_err(|e| e.to_string())? {
                let mut entry = entry.map_err(|e| e.to_string())?;
                let path = entry.path().map_err(|e| e.to_string())?.to_string_lossy().into_owned();
                if wanted.remove(&path) {
                    let mut header = tar::Header::new_gnu();
                    header.set_size(entry.size());
                    header.set_mode(0o644);
                    header.set_entry_type(tar::EntryType::Regular);
                    builder.append_data(&mut header, &path, &mut entry).map_err(|e| e.to_string())?;
                }
                if wanted.is_empty() {
                    break;
                }
            }
            let _ = child.kill();
            let _ = child.wait();
            if !wanted.is_empty() {
                return Err("a layer this computer said it had could not be read back; push again".to_owned());
            }
        }
    }
    builder.finish().map_err(|e| e.to_string())?;
    Ok(filled)
}

/// The member's side of steps 3 and 4.
pub async fn load(home: &Path, params: &Value, send: &mut SendStream, recv: &mut RecvStream) -> Result<(), String> {
    let id = params.get("id").and_then(Value::as_str).unwrap_or("image").trim_start_matches("sha256:").chars().filter(char::is_ascii_alphanumeric).take(64).collect::<String>();
    let dir = home.join("mesh").join("images");
    let _ = std::fs::create_dir_all(&dir);
    let archive: PathBuf = dir.join(format!("{id}.tar"));
    let (tx, rx) = tokio::sync::mpsc::channel::<Part>(16);
    let writing = {
        let archive = archive.clone();
        tokio::task::spawn_blocking(move || write_archive(&archive, rx))
    };
    let received = async {
        loop {
            let piece = read_line(recv).await?;
            let (end, skip, size, file) = (piece.end, piece.skip, piece.size, piece.kind == "file");
            tx.send(Part::Header(piece)).await.map_err(|_| "the image could not be written here".to_owned())?;
            if end {
                return Ok::<(), String>(());
            }
            if skip || !file {
                continue;
            }
            let mut left = size;
            while left > 0 {
                let mut chunk = vec![0u8; CHUNK.min(usize::try_from(left).unwrap_or(CHUNK))];
                recv.read_exact(&mut chunk).await.map_err(|e| format!("the image stopped arriving: {e}"))?;
                left -= chunk.len() as u64;
                tx.send(Part::Data(chunk)).await.map_err(|_| "the image could not be written here".to_owned())?;
            }
        }
    }
    .await;
    drop(tx);
    let written = writing.await.map_err(|e| e.to_string());
    let outcome: Result<Value, String> = match (received, written) {
        (Err(why), _) | (_, Err(why)) | (_, Ok(Err(why))) => Err(why),
        (Ok(()), Ok(Ok(filled))) => {
            let path = archive.clone();
            let loaded = tokio::task::spawn_blocking(move || docker(&["load", "-i", &path.to_string_lossy()])).await.map_err(|e| e.to_string()).and_then(|loaded| loaded);
            loaded.map(|text| json!({ "loaded": text.trim(), "kept_layers": filled }))
        }
    };
    let _ = std::fs::remove_file(&archive);
    let message = match outcome {
        Ok(result) => Message::Res { id: 1, ok: true, result: Some(result), error: None },
        Err(why) => Message::Res { id: 1, ok: false, result: None, error: Some(RpcError::new(codes::UNAVAILABLE, why)) },
    };
    write_message(send, &message).await.map_err(|e| e.to_string())
}

impl Mesh {
    /// Steps 1 to 3 here; the member does step 4.
    pub async fn image_push(&self, node: &str, image: &str) -> Result<ImagePushResult, RpcError> {
        let fail = |why: String| RpcError::new(codes::UNAVAILABLE, why);
        let wanted = image.to_owned();
        let (id, layers) = tokio::task::spawn_blocking(move || inspect(&wanted)).await.map_err(|e| RpcError::internal(e.to_string()))?.map_err(fail)?;
        let answer = self.call_member(node, "mesh.image.have", json!({ "id": id, "layers": layers }), None, CancellationToken::new()).await?;
        if answer.get("present").and_then(Value::as_bool) == Some(true) {
            return Ok(ImagePushResult { present: true, sent_layers: 0, kept_layers: layers.len() as u32, sent_bytes: 0 });
        }
        let have: HashSet<String> = serde_json::from_value(answer.get("have").cloned().unwrap_or(Value::Null)).unwrap_or_default();
        let connection = self.connection(node).ok_or_else(|| RpcError::new(codes::UNAVAILABLE, "the member is not reachable now").retryable())?;
        let (mut send, mut recv) = connection.open_bi().await.map_err(|e| RpcError::new(codes::UNAVAILABLE, format!("cannot open a stream to the member: {e}")).retryable())?;
        write_message(&mut send, &Message::Req { id: 1, method: "mesh.image.load".to_owned(), params: json!({ "id": id }) }).await.map_err(|e| RpcError::new(codes::UNAVAILABLE, e.to_string()))?;
        // `docker save` read on a blocking thread, its entries handed over as wire bytes.
        let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<u8>>(16);
        let reading = {
            let image = image.to_owned();
            tokio::task::spawn_blocking(move || -> Result<(u32, u32), String> {
                let mut child = Command::new("docker").args(["save", &image]).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|_| "Docker is not installed on this computer".to_owned())?;
                let stdout = child.stdout.take().ok_or("docker save gave no output")?;
                let mut archive = tar::Archive::new(stdout);
                let (mut sent, mut kept) = (0u32, 0u32);
                for entry in archive.entries().map_err(|e| e.to_string())? {
                    let mut entry = entry.map_err(|e| e.to_string())?;
                    let path = entry.path().map_err(|e| e.to_string())?.to_string_lossy().into_owned();
                    let kind = match entry.header().entry_type() {
                        tar::EntryType::Directory => "dir",
                        tar::EntryType::Symlink => "link",
                        tar::EntryType::Regular | tar::EntryType::Continuous => "file",
                        _ => continue,
                    };
                    let skip = kind == "file" && blob_digest(&path).is_some_and(|digest| have.contains(&digest));
                    let link = entry.link_name().ok().flatten().map(|link| link.to_string_lossy().into_owned()).unwrap_or_default();
                    let piece = Piece { path, size: entry.size(), mode: entry.header().mode().unwrap_or(0o644), kind: kind.to_owned(), link, skip, end: false };
                    if blob_digest(&piece.path).is_some() {
                        if skip { kept += 1 } else { sent += 1 }
                    }
                    let mut line = serde_json::to_vec(&piece).map_err(|e| e.to_string())?;
                    line.push(b'\n');
                    tx.blocking_send(line).map_err(|_| "the member stopped taking the image".to_owned())?;
                    if skip || kind != "file" {
                        continue;
                    }
                    let mut chunk = vec![0u8; CHUNK];
                    loop {
                        let read = entry.read(&mut chunk).map_err(|e| e.to_string())?;
                        if read == 0 {
                            break;
                        }
                        tx.blocking_send(chunk[..read].to_vec()).map_err(|_| "the member stopped taking the image".to_owned())?;
                    }
                }
                let _ = child.wait();
                let mut end = serde_json::to_vec(&Piece { end: true, ..Piece::default() }).map_err(|e| e.to_string())?;
                end.push(b'\n');
                tx.blocking_send(end).map_err(|_| "the member stopped taking the image".to_owned())?;
                Ok((sent, kept))
            })
        };
        let mut sent_bytes = 0u64;
        while let Some(bytes) = rx.recv().await {
            sent_bytes += bytes.len() as u64;
            send.write_all(&bytes).await.map_err(|e| RpcError::new(codes::CONNECTION_CLOSED, format!("the member stopped taking the image: {e}")).retryable())?;
        }
        let (sent_layers, kept_layers) = reading.await.map_err(|e| RpcError::internal(e.to_string()))?.map_err(fail)?;
        let _ = send.finish();
        match read_message(&mut recv).await {
            Ok(Some(Message::Res { ok: true, .. })) => Ok(ImagePushResult { present: false, sent_layers, kept_layers, sent_bytes }),
            Ok(Some(Message::Res { error, .. })) => Err(error.unwrap_or_else(|| RpcError::internal("the member did not load the image"))),
            _ => Err(RpcError::new(codes::CONNECTION_CLOSED, "the member closed the stream").retryable()),
        }
    }
}
