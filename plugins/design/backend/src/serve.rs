//! `design.serve.resolve`: how the project is served for a look, so a check of a built screen
//! knows what to start and which address to open.
//!
//! The language plugins declare it (`lang@1` describe's `servers`): a command, the address it
//! answers on, the marker files it applies to and the programs it needs. This asks the active
//! language plugins and answers the first server that applies to the project
//! (`lang::servers::first`: one that runs the project's own package script comes first, with
//! the port that script names). Nothing is started here: the caller runs the command and stops
//! it.

use crate::service::Core;
use crate::styles;
use cc_protocol::contracts::design::{ServeResolveParams, ServeResolveResult};
use cc_protocol::contracts::lang::{CONTRACT, Description, servers};
use cc_protocol::{RpcError, parse_params};
use serde_json::{Value, json};
use std::path::Path;

pub async fn resolve(core: &Core, p: ServeResolveParams) -> Result<ServeResolveResult, RpcError> {
    let root = styles::project_root(core, &p.project_id).await?;
    let listed = core.frame.call("frame.plugins.list", json!({})).await?;
    let mut descriptions: Vec<Description> = Vec::new();
    for entry in listed.get("plugins").and_then(Value::as_array).into_iter().flatten() {
        let field = |name: &str| entry.get(name).and_then(Value::as_str).unwrap_or("");
        if field("contract") != CONTRACT || field("state") != "active" {
            continue;
        }
        // A language plugin that does not answer now declares nothing for this look.
        if let Ok(description) = core.frame.call(&format!("{}.describe", field("category")), json!({})).await.and_then(parse_params::<Description>) {
            descriptions.push(description);
        }
    }
    Ok(match servers::first(Path::new(&root), &descriptions, std::env::var_os("PATH").as_deref()) {
        Some(server) => ServeResolveResult { command: Some(server.command), url: Some(server.url), name: Some(server.name), ready: server.ready },
        None => ServeResolveResult::default(),
    })
}
