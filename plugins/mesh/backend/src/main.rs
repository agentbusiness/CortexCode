//! `cc-mesh` executable: CortexCode's `mesh@1` plugin, the mesh SDK's frame plugin
//! (`cortex_mesh::frame`) with what CortexCode declares about itself ([`config`]) and what only it
//! adds to this computer's card ([`amend`]): its picture model, its agents' limit and whether its
//! containers answer.

use cc_protocol::contracts::image::{methods as image_methods, pictures};
use cc_protocol::contracts::mesh::{Card, ModelCard};
use cc_protocol::contracts::{frontier, own};
use cc_protocol::{BoxFuture, Ctx};
use cortex_mesh::{Config, Lent};
use serde_json::{Value, json};
use std::time::Duration;

/// How long a card's question to another plugin may take before the card goes without its answer.
const ASK_WAIT: Duration = Duration::from_secs(5);

/// CortexCode as the mesh knows it.
fn config() -> Config {
    let names = |methods: &[&str]| methods.iter().map(|method| (*method).to_owned()).collect();
    Config {
        software: "cortexcode".to_owned(),
        app: "CortexCode".to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        sharing_priority: 30,
        hands_over: true,
        default_tag: own::default_tag(),
        relays: vec!["https://relay.athlera.ai".to_owned()],
        lends: vec![
            // The frontier CLIs signed in here (`agents.frontier.*`).
            Lent { methods: names(frontier::LENT), file_params: Vec::new(), is_key: None },
            // The picture model's jobs: their files are picture keys or files a member sent.
            Lent { methods: names(pictures::LENT), file_params: names(pictures::FILE_PARAMS), is_key: Some(pictures::is_key) },
        ],
    }
}

/// A plugin's answer, or None when it does not answer in time or at all.
async fn ask(ctx: &Ctx, method: &str) -> Option<Value> {
    tokio::time::timeout(ASK_WAIT, ctx.call(method, json!({}))).await.ok()?.ok()
}

/// What only CortexCode adds to the card the mesh built.
fn amend<'a>(ctx: &'a Ctx, card: &'a mut Card) -> BoxFuture<'a, ()> {
    Box::pin(async move {
        // The picture model, when this computer's image plugin is active and can make pictures:
        // lent like a language model, under the tag `image`.
        if card.plugins.iter().any(|plugin| plugin.category == pictures::PLUGIN && plugin.active)
            && let Some(machine) = ask(ctx, image_methods::MACHINE_GET).await
            && machine.get("can_make").and_then(Value::as_bool) == Some(true)
        {
            card.models.push(ModelCard {
                plugin: pictures::PLUGIN.to_owned(),
                model_id: machine.get("model").and_then(Value::as_str).unwrap_or_default().to_owned(),
                variant: if machine.get("can_edit").and_then(Value::as_bool) == Some(true) { "edit".to_owned() } else { String::new() },
                family: pictures::FAMILY.to_owned(),
                tags: vec![own::tags::IMAGE.to_owned()],
                slots: 1,
                loaded: machine.get("loaded").and_then(Value::as_bool) == Some(true),
                ..ModelCard::default()
            });
        }
        card.agent_limit = ask(ctx, "agents.scheduler").await.and_then(|scheduler| scheduler.get("max_parallel").and_then(Value::as_u64)).unwrap_or(0) as u32;
        card.docker = ask(ctx, "container.list").await.is_some();
    })
}

fn main() {
    cortex_mesh::frame::main(config(), env!("CARGO_PKG_NAME"), Some(amend));
}
