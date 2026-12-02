//! `cc-image` executable: serve `image@1` to the frame.
//!
//! Pictures made and changed on this computer: stable-diffusion.cpp (vendored, built per graphics
//! backend into `sd/` beside this executable) behind the [`engine::Engine`] trait, the models as
//! data (`data/models.toml`), one engine thread, staged runs beside the language model, cut-outs,
//! larger copies, SVG tracing, saving into a project and the icon set, content credentials.
//! Records live in the memory plugin's graph; a picture's bytes are files under `<home>/pictures/`.

mod catalog;
mod credentials;
mod cutout;
mod engine;
mod frame;
mod graph;
mod install;
mod jobs;
mod lend;
mod pixels;
mod project;
mod prompting;
mod room;
mod service;
mod skills;
mod store;
mod vector;
mod worker;

use crate::frame::Frame;
use crate::service::{COMMANDS, Core, PROVIDES};
use cc_protocol::contracts::frame::topics::PROJECT_DELETED;
use cc_protocol::contracts::image::CONTRACT;
use cc_protocol::contracts::lifecycle::{Hello, ProbeCheck, ProbeReport, SwapPolicy};
use cc_protocol::{BoxFuture, Call, Ctx, Plugin, PluginEnv, RpcError, run_plugin};
use serde_json::Value;
use std::sync::Arc;
use std::time::Instant;

struct ImagePlugin {
    frame: Frame,
    core: Arc<Core>,
}

impl ImagePlugin {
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

/// The self-test, run for real: the engine library loads with every function the plugin calls
/// (a machine whose graphics driver is missing passes and says it makes no pictures); the models
/// file parses and names a model for every size; the picture folder takes a file; a picture is
/// written, scaled, cut and pasted by code; the skills are listed.
async fn probe(core: Arc<Core>) -> ProbeReport {
    let mut checks = Vec::new();

    let started = Instant::now();
    let outcome = tokio::task::spawn_blocking(engine::sdcpp::probe).await.unwrap_or_else(|error| Err(error.to_string()));
    checks.push(check("engine", started, outcome));

    let started = Instant::now();
    let outcome = catalog::load(&core.env).and_then(|catalog| {
        let models = catalog.models();
        let files: usize = models.iter().map(|model| model.files.len()).sum();
        if models.iter().any(|model| model.files.values().any(|file| file.key.is_empty())) {
            return Err("a model file names no engine option (`key`)".to_owned());
        }
        Ok(format!("{} models, {files} files, {} sizes", models.len(), catalog.sizes.len()))
    });
    checks.push(check("models.toml", started, outcome));

    let started = Instant::now();
    let probe_file = core.pictures.join(format!(".probe-{}.png", uuid::Uuid::new_v4().simple()));
    let outcome = (|| {
        let made = engine::Pixels { width: 64, height: 48, channels: 3, data: (0..64 * 48 * 3).map(|at| (at % 251) as u8).collect() };
        pixels::save_png(&probe_file, &made)?;
        let read = pixels::load(&probe_file)?;
        let area = pixels::area_of(&cc_protocol::contracts::image::Region { x: 0.25, y: 0.25, w: 0.5, h: 0.5 }, read.width, read.height);
        let patch = pixels::crop(&read, area.x, area.y, area.w, area.h)?;
        let mask = pixels::box_mask(read.width, read.height, area);
        let pasted = pixels::paste(&read, &patch, area, &mask, 1.0)?;
        let webp = pixels::webp(&pasted, 80.0);
        if read.width == 64 && read.height == 48 && pasted.data.len() == read.data.len() && !webp.is_empty() {
            Ok(format!("{} writable; a picture written, read, cut, pasted and encoded", core.pictures.display()))
        } else {
            Err("the probe picture came back changed".to_owned())
        }
    })();
    let _ = std::fs::remove_file(&probe_file);
    checks.push(check("picture folder", started, outcome));

    let started = Instant::now();
    let outcome = match skills::describe(&core.env) {
        Ok(description) if !description.skills.is_empty() => Ok(format!("{} skills", description.skills.len())),
        Ok(_) => Err("no skills in data/skills".to_owned()),
        Err(error) => Err(error.message),
    };
    checks.push(check("skills", started, outcome));

    ProbeReport::from_checks(checks)
}

impl Plugin for ImagePlugin {
    fn handle(&self, ctx: Ctx, call: Call) -> BoxFuture<'static, Result<Value, RpcError>> {
        let core = self.core(&ctx);
        core.dispatch(&call.method, call.params, call.cancel)
    }

    fn probe(&self, ctx: Ctx) -> BoxFuture<'static, Result<ProbeReport, RpcError>> {
        let core = self.core(&ctx);
        Box::pin(async move { Ok(probe(core).await) })
    }

    /// A deleted project takes its pictures with it.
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

    /// The skills folder is watched.
    fn activate(&self, ctx: Ctx) -> BoxFuture<'static, Result<(), RpcError>> {
        let _ = self.core(&ctx);
        Box::pin(async move {
            skills::watch(ctx);
            Ok(())
        })
    }
}

fn main() {
    cortex_stats_kit::start("CORTEX_LOG", "warn", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("cc-image: cannot start the async runtime: {error}");
            std::process::exit(1);
        }
    };
    let code = runtime.block_on(async {
        let env = match PluginEnv::from_env() {
            Ok(env) => env,
            Err(error) => {
                eprintln!("cc-image: {error}");
                return 2;
            }
        };
        for dir in [env.data_dir.clone(), env.home.join("pictures")] {
            if let Err(error) = std::fs::create_dir_all(&dir) {
                eprintln!("cc-image: cannot create {}: {error}", dir.display());
                return 1;
            }
        }
        let mut hello = Hello::new("cc-image", env!("CARGO_PKG_VERSION"), "image", CONTRACT);
        hello.provides = PROVIDES.iter().map(|method| (*method).to_owned()).collect();
        hello.commands = COMMANDS.iter().map(|method| (*method).to_owned()).collect();
        hello.subscribes = vec![PROJECT_DELETED.to_owned()];
        hello.swap = SwapPolicy::DrainFirst;
        let frame = Frame::default();
        let plugin = Arc::new(ImagePlugin { frame: frame.clone(), core: Core::new(env, frame) });
        match run_plugin(hello, plugin).await {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("cc-image: {error}");
                1
            }
        }
    });
    std::process::exit(code);
}
