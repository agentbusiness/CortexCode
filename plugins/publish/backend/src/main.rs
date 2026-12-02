//! `cc-publish` executable: serve `publish@1` to the frame.
//!
//! The project's app on a phone, on the person's own account, on a server, on a domain: the
//! running preview served on the local network with a QR code; a static build uploaded to
//! Cloudflare, GitHub Pages, Netlify or Vercel; an image run behind Caddy on the person's own
//! server over SSH, or through Fly.io, Render, Railway, Coolify or Dokploy; who may see it at our
//! own gate; the check before it goes out; versions, Roll back and domains. Records live in the
//! memory plugin's graph; secrets in the Keychain.

mod access;
mod caddy;
mod check;
mod domains;
mod frame;
mod graph;
mod hosts;
mod jobs;
mod phone;
mod project;
mod secrets;
mod service;
mod skills;
mod store;
mod targets;

use crate::frame::Frame;
use crate::service::{COMMANDS, Core, PROVIDES};
use cc_protocol::contracts::frame::topics::PROJECT_DELETED;
use cc_protocol::contracts::lifecycle::{Hello, ProbeCheck, ProbeReport};
use cc_protocol::contracts::publish::CONTRACT;
use cc_protocol::{BoxFuture, Call, Ctx, Plugin, PluginEnv, RpcError, run_plugin};
use serde_json::Value;
use std::sync::Arc;
use std::time::Instant;

struct PublishPlugin {
    frame: Frame,
    core: Arc<Core>,
}

impl PublishPlugin {
    /// The frame connection arrives with the first call.
    fn core(&self, ctx: &Ctx) -> Arc<Core> {
        self.frame.set(ctx);
        self.core.clone()
    }
}

fn probe_check(name: &str, started: Instant, outcome: Result<String, String>) -> ProbeCheck {
    let ms = started.elapsed().as_millis() as u64;
    match outcome {
        Ok(detail) => ProbeCheck { name: name.into(), ok: true, detail, ms },
        Err(detail) => ProbeCheck { name: name.into(), ok: false, detail, ms },
    }
}

/// The self-test, without the other plugins: the hosts' data reads, the secrets store answers,
/// the skills are listed, a QR code renders, the gate's binaries are in the data folder (a
/// missing one is said, not failed: a dev build has none).
async fn probe(core: Arc<Core>) -> ProbeReport {
    let mut checks = Vec::new();

    let started = Instant::now();
    let outcome = hosts::load(&core.env).and_then(|hosts| if hosts.is_empty() { Err("data/hosts/hosts.toml lists no host".to_owned()) } else { Ok(format!("{} hosts", hosts.len())) });
    checks.push(probe_check("hosts", started, outcome));

    let started = Instant::now();
    let outcome = tokio::task::spawn_blocking(secrets::reachable).await.map_err(|error| error.to_string()).and_then(|answer| answer.map(|store| format!("{store} answers")));
    checks.push(probe_check("secrets store", started, outcome));

    let started = Instant::now();
    let outcome = match skills::describe(&core.env) {
        Ok(description) if !description.skills.is_empty() => Ok(format!("{} skills", description.skills.len())),
        Ok(_) => Err("no skills in data/skills".to_owned()),
        Err(error) => Err(error.message),
    };
    checks.push(probe_check("skills", started, outcome));

    let started = Instant::now();
    let outcome = phone::qr_svg("http://192.0.2.1:8080/_cx/probe").map(|svg| format!("{} bytes of SVG", svg.len()));
    checks.push(probe_check("qr code", started, outcome));

    let started = Instant::now();
    let found: Vec<&str> = ["amd64", "arm64"].into_iter().filter(|arch| skills::gate_binary(&core.env, arch).is_some()).collect();
    let outcome = Ok(if found.is_empty() { "no gate binaries in data/gate (a dev build): servers can show sites to anyone only".to_owned() } else { format!("gate for linux {}", found.join(", ")) });
    checks.push(probe_check("gate", started, outcome));

    ProbeReport::from_checks(checks)
}

impl Plugin for PublishPlugin {
    fn handle(&self, ctx: Ctx, call: Call) -> BoxFuture<'static, Result<Value, RpcError>> {
        let core = self.core(&ctx);
        core.dispatch(&call.method, call.params)
    }

    fn probe(&self, ctx: Ctx) -> BoxFuture<'static, Result<ProbeReport, RpcError>> {
        let core = self.core(&ctx);
        Box::pin(async move { Ok(probe(core).await) })
    }

    /// A deleted project takes its records and its phone link with it.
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

    /// The skills folder is watched; publishes an earlier run left going are recorded as failed.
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
            eprintln!("cc-publish: cannot start the async runtime: {error}");
            std::process::exit(1);
        }
    };
    let code = runtime.block_on(async {
        let env = match PluginEnv::from_env() {
            Ok(env) => env,
            Err(error) => {
                eprintln!("cc-publish: {error}");
                return 2;
            }
        };
        if let Err(error) = std::fs::create_dir_all(&env.data_dir) {
            eprintln!("cc-publish: cannot create {}: {error}", env.data_dir.display());
            return 1;
        }
        let mut hello = Hello::new("cc-publish", env!("CARGO_PKG_VERSION"), "publish", CONTRACT);
        hello.provides = PROVIDES.iter().map(|method| (*method).to_owned()).collect();
        hello.commands = COMMANDS.iter().map(|method| (*method).to_owned()).collect();
        hello.subscribes = vec![PROJECT_DELETED.to_owned()];
        let frame = Frame::default();
        let plugin = Arc::new(PublishPlugin { frame: frame.clone(), core: Core::new(env, frame) });
        match run_plugin(hello, plugin).await {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("cc-publish: {error}");
                1
            }
        }
    });
    std::process::exit(code);
}
