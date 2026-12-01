//! Pictures made on a member when this computer cannot make them (`docs/BUILDER-PLAN.md` 9.3
//! step 3; the tag `image` and the lent methods are `cc_protocol::contracts::model::pictures`, a
//! standard change of 2026-11-30).
//!
//! When this machine has no graphics processor the engine can use, or too little memory for the
//! picture models (`image.machine.get` says `can_make: false`), and a member reachable now lends
//! a picture model (its card lists one tagged `image`), the job runs there under the same switch
//! as its language model (`mesh.lend`):
//!
//! 1. A local job is made at once, so the conversation shows it as any other.
//! 2. The files it needs (the picture to change, a brushed mask) are sent to the member first
//!    (`mesh.file.send`, a stream of any size).
//! 3. The member's job is started (`mesh.call`) and read every 700 ms; its stages, steps and note
//!    become this job's, with "Made on <computer>" in the note.
//! 4. Each finished picture is read back (`image.read`, one picture per answer, well under the 64
//!    MiB of one answer), recorded and signed here as this computer's own.
//!
//! A stop here stops the member's job. Style references of the project stay here: the member gets
//! the prompt with the style line already in it.

use crate::jobs::{Cell, Reporter};
use crate::pixels;
use crate::service::{Core, new_id};
use base64::Engine as _;
use cc_protocol::contracts::image::{Job, Picture, kinds, stages, states};
use cc_protocol::contracts::model::tags;
use cc_protocol::contracts::now_ms;
use cc_protocol::RpcError;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// How often the member's job is read.
const POLL: Duration = Duration::from_millis(700);

/// A member that makes pictures for this computer.
#[derive(Debug, Clone)]
pub struct Lender {
    pub node: String,
    pub name: String,
}

/// What the pictures made on the member are recorded as here.
pub struct Origin {
    pub kind: &'static str,
    pub prompt: String,
    pub size: String,
    pub project_id: Option<String>,
    pub session_id: Option<String>,
    pub edit_of: Option<String>,
}

impl Core {
    /// A member to make the pictures, when this computer cannot and one can.
    pub async fn lender_when_needed(&self) -> Option<Lender> {
        if self.machine().await.can_make {
            return None;
        }
        let peers = self.frame.call("mesh.peers", json!({})).await.ok()?;
        let mut found: Vec<(u8, Lender)> = Vec::new();
        for peer in peers.get("peers").and_then(Value::as_array).into_iter().flatten() {
            if peer.get("reachable").and_then(Value::as_bool) != Some(true) {
                continue;
            }
            let lends = peer.get("card").and_then(|card| card.get("models")).and_then(Value::as_array).is_some_and(|models| {
                models.iter().any(|model| model.get("tags").and_then(Value::as_array).is_some_and(|tags_| tags_.iter().any(|tag| tag.as_str() == Some(tags::IMAGE))))
            });
            if !lends {
                continue;
            }
            let member = peer.get("member");
            let node = member.and_then(|member| member.get("node")).and_then(Value::as_str).unwrap_or_default().to_owned();
            let name = member.and_then(|member| member.get("name")).and_then(Value::as_str).unwrap_or("another computer").to_owned();
            // The nearest first: this network, then across networks, then through a relay.
            let rank = match peer.get("path").and_then(Value::as_str) {
                Some("lan") => 0,
                Some("direct") => 1,
                _ => 2,
            };
            if !node.is_empty() {
                found.push((rank, Lender { node, name }));
            }
        }
        found.sort_by_key(|(rank, _)| *rank);
        found.into_iter().next().map(|(_, lender)| lender)
    }

    /// A job made on a member: `method` with `params` there, `inputs` (param, local file) sent
    /// first; `count` pictures come back.
    pub async fn lend(self: &Arc<Self>, lender: Lender, method: &'static str, params: Value, inputs: Vec<(&'static str, PathBuf)>, count: u32, origin: Origin) -> Result<Arc<Cell>, RpcError> {
        let cell = self.new_job(origin.kind, count);
        let core = self.clone();
        let task_cell = cell.clone();
        tokio::spawn(async move {
            let reporter = Reporter::new(task_cell, core.frame.clone());
            let outcome = core.run_lent(&reporter, &lender, method, params, inputs, &origin).await;
            core.finish(&reporter, outcome).await;
        });
        Ok(cell)
    }

    async fn mesh_call(&self, node: &str, method: &str, params: Value) -> Result<Value, String> {
        self.frame.call("mesh.call", json!({ "node": node, "method": method, "params": params })).await.map_err(|error| error.message)
    }

    async fn run_lent(&self, reporter: &Reporter, lender: &Lender, method: &str, mut params: Value, inputs: Vec<(&'static str, PathBuf)>, origin: &Origin) -> Result<(), String> {
        let made_on = format!("Made on {}", lender.name);
        reporter.update(None, true, |job| {
            job.state = states::RUNNING.to_owned();
            job.stage = stages::QUEUED.to_owned();
            job.note = made_on.clone();
        });
        for (param, path) in inputs {
            let sent = self.frame.call("mesh.file.send", json!({ "member": lender.node, "path": path.to_string_lossy() })).await.map_err(|error| format!("the picture could not be sent to {}: {}", lender.name, error.message))?;
            params[param] = sent.get("path").cloned().unwrap_or(Value::Null);
        }
        // The member's own project and session are not this one's; its files are named above.
        if let Some(object) = params.as_object_mut() {
            for local in ["project_id", "session_id", "references"] {
                object.remove(local);
            }
            object.insert("wait".to_owned(), json!(false));
        }
        let started = self.mesh_call(&lender.node, method, params).await.map_err(|why| format!("{} did not start the picture: {why}", lender.name))?;
        let mut remote: Job = serde_json::from_value(started).map_err(|error| error.to_string())?;
        loop {
            if reporter.cell.cancel.is_cancelled() {
                let _ = self.mesh_call(&lender.node, "image.job.stop", json!({ "job_id": remote.job_id })).await;
                return Err(crate::install::STOPPED.to_owned());
            }
            if states::ended(&remote.state) {
                break;
            }
            tokio::select! {
                _ = tokio::time::sleep(POLL) => {}
                _ = reporter.cell.cancel.cancelled() => continue,
            }
            match self.mesh_call(&lender.node, "image.job.get", json!({ "job_id": remote.job_id })).await {
                Ok(value) => {
                    if let Ok(job) = serde_json::from_value::<Job>(value) {
                        remote = job;
                    }
                }
                Err(why) => return Err(format!("{} stopped answering while it made the picture ({why}); try again", lender.name)),
            }
            let (stage, step, of, note, model) = (remote.stage.clone(), remote.step, remote.of, remote.note.clone(), remote.model.clone());
            let note = if note.is_empty() { made_on.clone() } else { format!("{note} ({made_on})") };
            reporter.update(None, false, |job| {
                if !states::ended(&stage) {
                    job.stage = stage;
                }
                job.step = step;
                job.of = of;
                job.note = note;
                job.model = model;
            });
        }
        if remote.state != states::DONE {
            return Err(remote.error.unwrap_or_else(|| format!("{} did not finish the picture", lender.name)));
        }
        let prompt = if remote.prompt.is_empty() { origin.prompt.clone() } else { remote.prompt.clone() };
        for item in remote.items.iter().filter(|item| item.done) {
            let Some(key) = item.picture.clone() else { continue };
            let read = self.mesh_call(&lender.node, "image.read", json!({ "path": key, "size": "full" })).await.map_err(|why| format!("the picture could not be brought back from {}: {why}", lender.name))?;
            let mime = read.get("mime").and_then(Value::as_str).unwrap_or_default().to_owned();
            let bytes = base64::engine::general_purpose::STANDARD.decode(read.get("data").and_then(Value::as_str).unwrap_or_default()).map_err(|error| error.to_string())?;
            let picture = Picture {
                key: new_id("pic"),
                kind: origin.kind.to_owned(),
                prompt: prompt.clone(),
                model: remote.model.clone(),
                size: origin.size.clone(),
                made_ms: now_ms(),
                project_id: origin.project_id.clone(),
                session_id: origin.session_id.clone(),
                edit_of: origin.edit_of.clone(),
                ..Picture::default()
            };
            let picture = if mime == "image/svg+xml" {
                let path = self.picture_path(&picture.key, "svg");
                std::fs::create_dir_all(&self.pictures).map_err(|error| error.to_string())?;
                std::fs::write(&path, &bytes).map_err(|error| error.to_string())?;
                let mut picture = picture;
                picture.path = path.to_string_lossy().into_owned();
                if let Err(error) = self.store.put(&picture).await {
                    tracing::warn!("image: a drawing made on a member was not recorded: {}", error.message);
                }
                picture
            } else {
                let decoded = tokio::task::spawn_blocking(move || image::load_from_memory(&bytes).map(|image| pixels::from_image(&image)).map_err(|error| error.to_string())).await.map_err(|error| error.to_string())??;
                self.keep_made(decoded, picture, Some(origin.kind != kinds::GENERATE)).await?
            };
            Self::item_done(reporter, item.index, &picture);
        }
        Ok(())
    }
}
