//! `cc-preview` executable: serve `preview@1` to the frame.
//!
//! The project's app, running and kept running: each service a project declares (or the person
//! named once) runs as a background job of the tools plugin with a free port, is watched until it
//! answers, restarted when it crashes, shown in a browser tab of its own, and what goes wrong in
//! it is pushed as events. Records live in the memory plugin's graph; secrets in the Keychain.

mod command;
mod frame;
mod graph;
mod net;
mod output;
mod remote;
mod secrets;
mod service;
mod skills;
mod sources;
mod store;
mod supervisor;
mod tab;

use crate::frame::Frame;
use crate::service::{COMMANDS, Core, PROVIDES};
use cc_protocol::contracts::frame::topics::PROJECT_DELETED;
use cc_protocol::contracts::lifecycle::{Hello, ProbeCheck, ProbeReport};
use cc_protocol::contracts::preview::CONTRACT;
use cc_protocol::{BoxFuture, Call, Ctx, Plugin, PluginEnv, RpcError, run_plugin};
use serde_json::Value;
use std::sync::Arc;
use std::time::Instant;

struct PreviewPlugin {
    frame: Frame,
    core: Arc<Core>,
}

impl PreviewPlugin {
    /// The frame connection arrives with the first call.
    fn core(&self, ctx: &Ctx) -> Arc<Core> {
        self.frame.set(ctx);
        self.core.clone()
    }
}

fn check(name: &str, started: Instant, outcome: Result<String, String>) -> ProbeCheck {
    let ms = started.elapsed().as_millis() as u64;
    match outcome {
        Ok(detail) => ProbeCheck { name: name.into(), ok: true, detail, ms },
        Err(detail) => ProbeCheck { name: name.into(), ok: false, detail, ms },
    }
}

/// The self-test, without the other plugins: the stamping plugin is in the data folder, the
/// secrets store answers, the skills are listed.
async fn probe(core: Arc<Core>) -> ProbeReport {
    let mut checks = Vec::new();

    let started = Instant::now();
    let outcome = match skills::stamp_file(&core.env) {
        Some(path) => match std::fs::metadata(&path) {
            Ok(meta) if meta.len() > 0 => Ok(format!("{}", path.display())),
            _ => Err(format!("{} is empty", path.display())),
        },
        None => Err(format!("data/stamp/{} is missing", skills::STAMP_FILE)),
    };
    checks.push(check("stamp plugin", started, outcome));

    let started = Instant::now();
    let outcome = tokio::task::spawn_blocking(secrets::reachable).await.map_err(|error| error.to_string()).and_then(|answer| answer.map(|store| format!("{store} answers")));
    checks.push(check("secrets store", started, outcome));

    let started = Instant::now();
    let outcome = match skills::describe(&core.env) {
        Ok(description) if !description.skills.is_empty() => Ok(format!("{} skills", description.skills.len())),
        Ok(_) => Err("no skills in data/skills".to_owned()),
        Err(error) => Err(error.message),
    };
    checks.push(check("skills", started, outcome));

    ProbeReport::from_checks(checks)
}

impl Plugin for PreviewPlugin {
    fn handle(&self, ctx: Ctx, call: Call) -> BoxFuture<'static, Result<Value, RpcError>> {
        let core = self.core(&ctx);
        core.dispatch(&call.method, call.params)
    }

    fn probe(&self, ctx: Ctx) -> BoxFuture<'static, Result<ProbeReport, RpcError>> {
        let core = self.core(&ctx);
        Box::pin(async move { Ok(probe(core).await) })
    }

    /// A deleted project takes its previews, commands and secrets with it.
    fn event(&self, ctx: Ctx, topic: String, data: Value) -> BoxFuture<'static, ()> {
        let core = self.core(&ctx);
        Box::pin(async move {
            if topic == PROJECT_DELETED
                && let Some(project_id) = data.get("project_id").and_then(Value::as_str)
            {
                core.project_deleted(project_id).await;
            }
        })
    }

    /// The skills folder is watched, and the previews an earlier run left running are watched
    /// again.
    fn activate(&self, ctx: Ctx) -> BoxFuture<'static, Result<(), RpcError>> {
        let core = self.core(&ctx);
        Box::pin(async move {
            skills::watch(ctx);
            // Memory may come up after this plugin: the records are read without holding the start.
            tokio::spawn(async move { core.adopt().await });
            Ok(())
        })
    }
}

fn main() {
    cortex_stats_kit::start("CORTEX_LOG", "warn", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("cc-preview: cannot start the async runtime: {error}");
            std::process::exit(1);
        }
    };
    let code = runtime.block_on(async {
        let env = match PluginEnv::from_env() {
            Ok(env) => env,
            Err(error) => {
                eprintln!("cc-preview: {error}");
                return 2;
            }
        };
        if let Err(error) = std::fs::create_dir_all(&env.data_dir) {
            eprintln!("cc-preview: cannot create {}: {error}", env.data_dir.display());
            return 1;
        }
        let mut hello = Hello::new("cc-preview", env!("CARGO_PKG_VERSION"), "preview", CONTRACT);
        hello.provides = PROVIDES.iter().map(|method| (*method).to_owned()).collect();
        hello.commands = COMMANDS.iter().map(|method| (*method).to_owned()).collect();
        hello.subscribes = vec![PROJECT_DELETED.to_owned()];
        let frame = Frame::default();
        let plugin = Arc::new(PreviewPlugin { frame: frame.clone(), core: Core::new(env, frame) });
        match run_plugin(hello, plugin).await {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("cc-preview: {error}");
                1
            }
        }
    });
    std::process::exit(code);
}
