//! `cc-templates` executable: serve `templates@1` to the frame.
//!
//! The library of palettes, type pairs, scales, sections, pages, starters and backends: listed,
//! searched (structural facts, then the memory plugin's catalog search by meaning), mixed by a
//! seed, palettes made from one colour, a style applied to a mockup, and new projects made from a
//! starter. Records live in the memory plugin's graph; item bytes are files.

mod fetch;
mod frame;
mod graph;
mod hct;
mod library;
mod mix;
mod project;
mod service;
mod skills;
mod store;

use crate::frame::Frame;
use crate::service::{COMMANDS, Core, PROVIDES};
use cc_protocol::contracts::lifecycle::{Hello, ProbeCheck, ProbeReport};
use cc_protocol::contracts::templates::{CONTRACT, MixParams, kinds};
use cc_protocol::{BoxFuture, Call, Ctx, Plugin, RpcError, run_plugin, PluginEnv};
use serde_json::Value;
use std::sync::Arc;
use std::time::Instant;

struct TemplatesPlugin {
    frame: Frame,
    core: Arc<Core>,
}

impl TemplatesPlugin {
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

/// The self-test, run for real and without the other plugins: the core pack is read with every
/// kind in it; a palette made from one colour keeps the colour's hue and gives readable text; the
/// first palette, pair and scale mix with two seeds; the skills are listed.
async fn probe(core: Arc<Core>) -> ProbeReport {
    let mut checks = Vec::new();
    let library = core.library();

    let started = Instant::now();
    let counts: Vec<String> = kinds::ALL.iter().map(|kind| format!("{} {kind}", library.of_kind(kind).count())).collect();
    let missing: Vec<&&str> = [kinds::PALETTE, kinds::TYPE_PAIR, kinds::SCALE, kinds::SECTION, kinds::PAGE, kinds::STARTER].iter().filter(|kind| library.of_kind(kind).next().is_none()).collect();
    let outcome = if !library.problems.is_empty() {
        Err(format!("{} items could not be read: {}", library.problems.len(), library.problems.join("; ")))
    } else if !missing.is_empty() {
        Err(format!("the packs hold no {missing:?}"))
    } else {
        Ok(format!("{} packs: {}", library.packs.len(), counts.join(", ")))
    };
    checks.push(check("packs", started, outcome));

    let started = Instant::now();
    let outcome = service::from_color("#2f6fde").map_err(|error| error.message).and_then(|palette| {
        let accent = service::token(&palette.light, "--accent").and_then(hct::parse_hex).map(hct::Hct::from_rgb);
        let seed = hct::Hct::from_rgb([0x2f, 0x6f, 0xde]);
        let text = service::token(&palette.light, "--text").and_then(hct::parse_hex).map(hct::Hct::from_rgb);
        match (accent, text) {
            (Some(accent), Some(text)) if (accent.hue - seed.hue).abs() < 6.0 && (accent.tone - 40.0).abs() < 2.0 && text.tone < 15.0 => {
                Ok(format!("hue {:.0} kept, accent tone {:.1}, {} light and {} dark tokens", seed.hue, accent.tone, palette.light.len(), palette.dark.len()))
            }
            other => Err(format!("a palette from #2f6fde came out as {other:?}")),
        }
    });
    checks.push(check("palette from a colour", started, outcome));

    let started = Instant::now();
    let first = |kind: &str| library.of_kind(kind).next().map(|loaded| loaded.item.name.clone()).unwrap_or_default();
    let params = |seed| MixParams { palette: first(kinds::PALETTE), type_pair: first(kinds::TYPE_PAIR), scale: first(kinds::SCALE), seed, dark: false };
    let outcome = match (mix::mix(&library, &params(0)), mix::mix(&library, &params(1))) {
        (Ok(plain), Ok(varied)) if plain.tokens.iter().any(|token| token.name == "--accent") && plain.tokens.iter().any(|token| token.name == "--font-heading") => {
            Ok(format!("{} tokens; seed 1 took {}", plain.tokens.len(), varied.palette))
        }
        (Ok(plain), Ok(_)) => Err(format!("a mix lacks --accent or --font-heading: {:?}", plain.tokens.iter().map(|token| &token.name).collect::<Vec<_>>())),
        (Err(error), _) | (_, Err(error)) => Err(error.message),
    };
    checks.push(check("mix", started, outcome));

    let started = Instant::now();
    let outcome = match skills::describe(&core.env) {
        Ok(description) if !description.skills.is_empty() => Ok(format!("{} skills", description.skills.len())),
        Ok(_) => Err("no skills in data/skills".to_owned()),
        Err(error) => Err(error.message),
    };
    checks.push(check("skills", started, outcome));

    ProbeReport::from_checks(checks)
}

impl Plugin for TemplatesPlugin {
    fn handle(&self, ctx: Ctx, call: Call) -> BoxFuture<'static, Result<Value, RpcError>> {
        let core = self.core(&ctx);
        core.dispatch(&call.method, call.params)
    }

    fn probe(&self, ctx: Ctx) -> BoxFuture<'static, Result<ProbeReport, RpcError>> {
        let core = self.core(&ctx);
        Box::pin(async move { Ok(probe(core).await) })
    }

    /// The packs go into the graph and the catalog once memory answers; the skills are watched.
    fn activate(&self, ctx: Ctx) -> BoxFuture<'static, Result<(), RpcError>> {
        let core = self.core(&ctx);
        Box::pin(async move {
            skills::watch(ctx);
            tokio::spawn(async move {
                if let Err(error) = core.record().await {
                    tracing::warn!("templates: the library was not indexed ({}); search ranks by the request's words until the next start", error.message);
                }
            });
            Ok(())
        })
    }
}

fn main() {
    cortex_stats_kit::start("CORTEX_LOG", "warn", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("cc-templates: cannot start the async runtime: {error}");
            std::process::exit(1);
        }
    };
    let code = runtime.block_on(async {
        let env = match PluginEnv::from_env() {
            Ok(env) => env,
            Err(error) => {
                eprintln!("cc-templates: {error}");
                return 2;
            }
        };
        if let Err(error) = std::fs::create_dir_all(&env.data_dir) {
            eprintln!("cc-templates: cannot create {}: {error}", env.data_dir.display());
            return 1;
        }
        let mut hello = Hello::new("cc-templates", env!("CARGO_PKG_VERSION"), "templates", CONTRACT);
        hello.provides = PROVIDES.iter().map(|method| (*method).to_owned()).collect();
        hello.commands = COMMANDS.iter().map(|method| (*method).to_owned()).collect();
        let frame = Frame::default();
        let plugin = Arc::new(TemplatesPlugin { frame: frame.clone(), core: Core::new(env, frame) });
        match run_plugin(hello, plugin).await {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("cc-templates: {error}");
                1
            }
        }
    });
    std::process::exit(code);
}
