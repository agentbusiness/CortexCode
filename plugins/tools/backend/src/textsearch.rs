//! Literal search over the current contents of Git-tracked workspace files.
use crate::{core::Core, hashedit::Shown, security, util};
use cc_protocol::hashline;
use std::fmt::Write as _;
use std::io::Read;
use std::path::{Component, Path};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

const MAX_MATCHES: usize = 24;
const MAX_FILE: u64 = 8 * 1024 * 1024;
const MAX_LINE: usize = 600;

pub async fn search(core: Arc<Core>, workspace: &Path, needle: &str, session: Option<String>) -> Result<String, String> {
    if needle.trim().is_empty() || needle.contains(['\n', '\r', '\0']) {
        return Err("Supply a single literal line after text://.".to_owned());
    }
    let git = core.steps.git().ok_or("Git is unavailable. Read the file or use graph://search/<words>.")?;
    let mut command = tokio::process::Command::new(git);
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    let list = command
        .current_dir(workspace)
        .args(["--no-optional-locks", "-c", "core.fsmonitor=false", "ls-files", "--cached", "--stage", "-z", "--", "."])
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|error| format!("Cannot list tracked files ({error}). Read a named file or use graph://search/<words>."))?;
    if !list.status.success() {
        return Err("Cannot list tracked files in this workspace. Read a named file or use graph://search/<words>.".to_owned());
    }
    let workspace = util::canonical_lenient(workspace);
    let needle = needle.to_owned();
    let cancel = CancellationToken::new();
    let _guard = cancel.clone().drop_guard();
    tokio::task::spawn_blocking(move || {
        let mut output = String::new();
        let mut matches = 0;
        let mut partial = false;
        let mut truncated = false;
        let mut bytes = Vec::new();
        let mut previous = "";
        for entry in list.stdout.split(|byte| *byte == 0).filter(|entry| !entry.is_empty()) {
            if cancel.is_cancelled() {
                break;
            }
            // ls-files --stage emits mode SP oid SP stage TAB path NUL. Only
            // regular files are searchable. Conflict stages share a working file.
            let Some(tab) = entry.iter().position(|byte| *byte == b'\t') else { continue };
            if !entry[..tab].starts_with(b"100") {
                continue;
            }
            let Ok(name) = std::str::from_utf8(&entry[tab + 1..]) else {
                partial = true;
                continue;
            };
            if name == previous || !Path::new(name).components().all(|c| matches!(c, Component::Normal(_))) {
                continue;
            }
            previous = name;
            let path = workspace.join(name);
            if core.sandbox.control_read_denied(&path) {
                continue;
            }
            let file = match util::open_source_file(&path) {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => {
                    partial = true;
                    continue;
                }
            };
            if !file.metadata().is_ok_and(|meta| meta.len() <= MAX_FILE) {
                partial = true;
                continue;
            }
            bytes.clear();
            if file.take(MAX_FILE + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 > MAX_FILE {
                partial = true;
                continue;
            }
            if bytes.iter().take(8192).any(|byte| *byte == 0) {
                continue;
            }
            let Ok(text) = std::str::from_utf8(&bytes) else { continue };
            if !text.contains(&needle) {
                continue;
            }
            let text = text.strip_prefix('\u{feff}').unwrap_or(text);
            // Mask the complete document so even a hit inside a multi-line private key stays private.
            let (masked, _) = security::mask_secrets(text);
            let mut anchors = Vec::new();
            let first = matches;
            for (index, (line, visible)) in text.lines().zip(masked.lines()).enumerate() {
                if !line.contains(&needle) {
                    continue;
                }
                if matches == MAX_MATCHES {
                    truncated = true;
                    break;
                }
                if matches == first {
                    let _ = writeln!(output, "{name}:");
                }
                let number = index + 1;
                // A long generated line is a locator only. Do not offer a partial line as edit text.
                if visible.len() > MAX_LINE {
                    let _ = writeln!(output, "{number}  [long line; read {name}:{number}-{number}]");
                } else {
                    let _ = writeln!(output, "{number}:{}|{visible}", hashline::tag(line));
                    anchors.push(Shown::key(number, &hashline::tag_bytes(line)));
                }
                matches += 1;
            }
            if !anchors.is_empty()
                && let Some(session) = &session
            {
                core.read_state.record_matches(session, &path, &anchors);
            }
            if truncated {
                break;
            }
        }
        if truncated {
            output.push_str("More matches exist. Use a longer literal or read the relevant file.\n");
        }
        if matches == 0 {
            output.push_str("No matching line in the tracked text files searched.\n");
        }
        if partial {
            output.push_str("Some tracked files were unreadable or larger than 8 MiB. Read a suspected file directly.\n");
        }
        output
    })
    .await
    .map_err(|error| format!("Search interrupted ({error}). Retry the read."))
}
