//! `cc-design` executable: serve `design@1` to the frame.
//!
//! Mockups as real HTML and CSS whose parts carry stable ids (`data-cx`): versions, comments,
//! notes, options, approval, a local page server for the board, the project's own styles (tokens
//! and parts), capture of a running page, the check of a built page against a screen, export and
//! import, the project's icon sets. Records live in the memory plugin's graph; a mockup's bytes
//! are files under `<home>/designs/`.

mod browser;
mod capture;
mod color;
mod comments;
mod compare;
mod export;
mod fig;
mod files;
mod frame;
mod graph;
mod html;
mod icons;
mod import;
mod jsx;
mod live;
mod parts;
mod pen;
mod remote;
mod serve;
mod server;
mod service;
mod share;
mod skills;
mod store;
mod styles;
mod tokenfiles;
mod writer;

use crate::service::{COMMANDS, Core, PROVIDES};
use crate::frame::Frame;
use cc_protocol::contracts::design::CONTRACT;
use cc_protocol::contracts::frame::topics::PROJECT_DELETED;
use cc_protocol::contracts::lifecycle::{Hello, ProbeCheck, ProbeReport};
use cc_protocol::{BoxFuture, Call, Ctx, Plugin, PluginEnv, RpcError, run_plugin};
use serde_json::Value;
use std::sync::Arc;
use std::time::Instant;

struct DesignPlugin {
    frame: Frame,
    core: Arc<Core>,
}

impl DesignPlugin {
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

/// The self-test, run for real and without the other plugins: a screen is parsed, stamped and
/// edited; a version is written to a scratch folder and read back; the skills are listed; the
/// page server answers.
async fn probe(core: Arc<Core>) -> ProbeReport {
    use cc_protocol::contracts::design::Op;
    let mut checks = Vec::new();

    let started = Instant::now();
    let mut doc = html::Document::parse("<main><h1>Title</h1><button class=\"primary\">Save</button></main>");
    doc.ensure_body();
    let mut seq = 0;
    doc.stamp(&mut seq);
    let parts = doc.parts();
    let unique = parts.iter().collect::<std::collections::HashSet<_>>().len() == parts.len();
    let button = parts.last().cloned().unwrap_or_default();
    let edited = doc.apply(&Op::SetText { part: button.clone(), text: "Export".into() }, &mut seq).and_then(|_| doc.apply(&Op::Duplicate { part: button.clone() }, &mut seq));
    let outcome = match edited {
        Ok(created) if parts.len() == 4 && unique && created.len() == 1 && doc.outer_html(&button).is_some_and(|markup| markup.contains(">Export<")) => Ok(format!("{} parts stamped, edits apply", parts.len())),
        Ok(_) => Err(format!("stamping or editing gave an unexpected screen: {}", doc.to_html())),
        Err(reason) => Err(reason),
    };
    checks.push(check("parts", started, outcome));

    let started = Instant::now();
    let scratch = core.env.data_dir.join(format!("probe-{}", uuid::Uuid::new_v4().simple()));
    let scratch_files = files::Files::new(&scratch);
    let content = files::ScreenContent { id: "s1".into(), html: doc.to_html(), css: "body { margin: 0 }".into() };
    let outcome = scratch_files
        .write_version("m-probe", 1, std::slice::from_ref(&content), None)
        .and_then(|written| scratch_files.read_screen("m-probe", 1, "s1").map(|read| (written, read)))
        .map_err(|error| error.message)
        .and_then(|(written, read)| match read {
            Some((html, css)) if html == content.html && css == content.css && written.sha256.len() == 64 => Ok(format!("{} files, sha256 {}", written.files.len(), &written.sha256[..12])),
            _ => Err("the version read back differs from what was written".to_owned()),
        });
    let _ = std::fs::remove_dir_all(&scratch);
    checks.push(check("version files", started, outcome));

    let started = Instant::now();
    let outcome = match skills::describe(&core.env) {
        Ok(description) if !description.skills.is_empty() => Ok(format!("{} skills", description.skills.len())),
        Ok(_) => Err("no skills in data/skills".to_owned()),
        Err(error) => Err(error.message),
    };
    checks.push(check("skills", started, outcome));

    let started = Instant::now();
    let outcome = match core.base_url().await {
        Ok(base_url) => Ok(format!("pages at {}", base_url.rsplit_once('/').map(|(origin, _)| origin).unwrap_or(&base_url))),
        Err(error) => Err(error.message),
    };
    checks.push(check("page server", started, outcome));

    let started = Instant::now();
    let problems = share::shares().shares.iter().flat_map(|share| share.problems()).collect::<Vec<_>>();
    checks.push(check("shares", started, if problems.is_empty() { Ok("design.mockups, design.boards".to_owned()) } else { Err(problems.join("; ")) }));

    let started = Instant::now();
    let sheet = ":root { --accent: #0a7; --space-2: 8px }\n[data-theme=\"dark\"] { --accent: #3c9 }\n@theme { --radius-card: 6px }";
    let tokens = styles::sheet_tokens("probe.css", sheet);
    let accent = tokens.iter().find(|token| token.name == "--accent").map(|token| (token.value.as_str(), token.kind.as_str()));
    let outcome = if tokens.len() == 3 && accent == Some(("#0a7", "color")) {
        Ok(format!("{} tokens, the default theme's values", tokens.len()))
    } else {
        Err(format!("a stylesheet's custom properties were read as {tokens:?}"))
    };
    checks.push(check("tokens", started, outcome));

    ProbeReport::from_checks(checks)
}

impl Plugin for DesignPlugin {
    fn handle(&self, ctx: Ctx, call: Call) -> BoxFuture<'static, Result<Value, RpcError>> {
        let core = self.core(&ctx);
        core.dispatch(&call.method, call.params)
    }

    fn probe(&self, ctx: Ctx) -> BoxFuture<'static, Result<ProbeReport, RpcError>> {
        let core = self.core(&ctx);
        Box::pin(async move { Ok(probe(core).await) })
    }

    /// A deleted project takes its mockups with it.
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

    /// The page server starts before the first request, and the skills folder is watched.
    fn activate(&self, ctx: Ctx) -> BoxFuture<'static, Result<(), RpcError>> {
        let core = self.core(&ctx);
        Box::pin(async move {
            skills::watch(ctx);
            if let Err(error) = core.base_url().await {
                tracing::warn!("design: the page server did not start ({}); the next call tries again", error.message);
            }
            Ok(())
        })
    }
}

fn main() {
    cortex_stats_kit::start("CORTEX_LOG", "warn", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("cc-design: cannot start the async runtime: {error}");
            std::process::exit(1);
        }
    };
    let code = runtime.block_on(async {
        let env = match PluginEnv::from_env() {
            Ok(env) => env,
            Err(error) => {
                eprintln!("cc-design: {error}");
                return 2;
            }
        };
        if let Err(error) = std::fs::create_dir_all(&env.data_dir) {
            eprintln!("cc-design: cannot create {}: {error}", env.data_dir.display());
            return 1;
        }
        let mut hello = Hello::new("cc-design", env!("CARGO_PKG_VERSION"), "design", CONTRACT);
        hello.provides = PROVIDES.iter().map(|method| (*method).to_owned()).collect();
        hello.commands = COMMANDS.iter().map(|method| (*method).to_owned()).collect();
        hello.subscribes = vec![PROJECT_DELETED.to_owned()];
        let frame = Frame::default();
        let plugin = Arc::new(DesignPlugin { frame: frame.clone(), core: Core::new(env, frame) });
        match run_plugin(hello, plugin).await {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("cc-design: {error}");
                1
            }
        }
    });
    std::process::exit(code);
}
