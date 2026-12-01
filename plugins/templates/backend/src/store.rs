//! The templates records (`docs/GRAPH-MODEL.md`, "Templates"), all in the memory plugin's graph,
//! WORKSPACE layer of the main project:
//!
//! ```text
//! (:TemplatePack {key: name@version, name, version, title, origin, path, items})-[:ON]->(:Machine)
//! (:Template {key: item name, name, kind, title, summary, tags, licence, source, verified, pack})
//!     -[:IN]->(:TemplatePack)
//! (:StyleSet {key: project id, project_id})-[:FROM {current, chosen_ms, replaced_ms?}]->(:Template)
//!     the items a project's style was mixed from (palette, type pair, scale): the current
//!     style's edges `current: true`, an earlier style's put again `current: false` (memory@1
//!     retires nodes only); the StyleSet is the design plugin's record of the project's look,
//!     put here only when absent, with its `-[:OF]->(:Project)`
//! (:Project)-[:STARTED_FROM]->(:Template)                         the starter a project was made
//!     from, and the backend merged into it (a second edge, to a `kind: backend` item)
//! (:Project)-[:HOSTED_ON]->(:Template {kind: host})               where it was made to run, when the
//!     person chose a place (the publish card reads it)
//! (:CatalogItem {key: templates/<catalog key>})                    the memory plugin's catalog
//!     entry of each item (`memory.catalog.put {catalog: "templates"}`), for search by meaning
//! stream `templates.jobs`   one record per line of a project creation or pack download:
//!     {job_id, line, state, project_id?, at_ms} (90 days)
//! ```
//!
//! Item bytes are files (`<home>/templates/<pack>/<version>/…`, or the core pack in the plugin's
//! data); the nodes name them. A pack or item that is gone is retired, never deleted.

use crate::graph::{Graph, edge, gref, list, node};
use crate::library::Library;
use cc_protocol::RpcError;
use cc_protocol::contracts::memory::{CatalogEntry, CatalogPutParams, CatalogPutResult, GraphEdge, GraphNode, methods as memory_methods};
use cc_protocol::contracts::now_ms;
use cc_protocol::contracts::templates::CATALOG;
use serde_json::{Value, json};
use std::collections::HashSet;

pub const PACK: &str = "TemplatePack";
pub const TEMPLATE: &str = "Template";
pub const STYLE_SET: &str = "StyleSet";
pub const JOBS: &str = "templates.jobs";
/// Nodes and edges one put carries at most are 5000; batches stay well under it.
const BATCH: usize = 1200;

/// Write the installed packs and their items, retire what is gone, and index every item in the
/// memory catalog. Returns what the catalog put answered.
pub async fn record(graph: &Graph, library: &Library) -> Result<CatalogPutResult, RpcError> {
    let machine = graph.machine().await?;
    let mut nodes: Vec<GraphNode> = Vec::new();
    let mut edges: Vec<GraphEdge> = Vec::new();
    let mut packs: Vec<String> = Vec::new();
    for pack in &library.packs {
        let key = format!("{}@{}", pack.name, pack.version);
        packs.push(key.clone());
        nodes.push(node(
            PACK,
            &key,
            json!({"name": pack.name, "version": pack.version, "title": pack.title, "origin": pack.origin, "path": pack.dir.display().to_string(), "items": pack.items}),
        ));
        edges.push(edge(gref(PACK, &key), "ON", machine.clone()));
    }
    graph.put(nodes, edges).await?;
    let mut nodes: Vec<GraphNode> = Vec::new();
    let mut edges: Vec<GraphEdge> = Vec::new();
    for loaded in library.items.values() {
        let item = &loaded.item;
        let pack = library.packs.iter().find(|pack| pack.name == item.pack).map(|pack| format!("{}@{}", pack.name, pack.version)).unwrap_or_default();
        nodes.push(node(
            TEMPLATE,
            &item.name,
            json!({
                "name": item.name, "kind": item.meta.kind, "title": item.title, "summary": item.description, "tags": list(&item.meta.tags),
                "licence": item.meta.licence, "source": item.meta.source, "verified": item.meta.verified, "pack": pack,
            }),
        ));
        edges.push(edge(gref(TEMPLATE, &item.name), "IN", gref(PACK, &pack)));
        // A pack node with its edge rides in every batch, so each batch hangs from the graph.
        if nodes.len() + edges.len() >= BATCH {
            graph.put(std::mem::take(&mut nodes), std::mem::take(&mut edges)).await?;
        }
    }
    graph.put(nodes, edges).await?;
    // What is no longer installed is retired.
    let rows = graph.query(&format!("MATCH (t:{TEMPLATE}) WHERE t.ended_ms IS NULL RETURN t.key"), json!({})).await?;
    let gone: Vec<_> = rows.iter().filter_map(|row| row.first().and_then(Value::as_str)).filter(|key| !library.items.contains_key(*key)).map(|key| gref(TEMPLATE, key)).collect();
    graph.retire(gone, "no longer installed").await?;
    let rows = graph.query(&format!("MATCH (p:{PACK}) WHERE p.ended_ms IS NULL RETURN p.key"), json!({})).await?;
    let installed: HashSet<String> = packs.iter().cloned().collect();
    let gone: Vec<_> = rows.iter().filter_map(|row| row.first().and_then(Value::as_str)).filter(|key| !installed.contains(*key)).map(|key| gref(PACK, key)).collect();
    graph.retire(gone, "replaced or removed").await?;
    // The catalog takes keys of lowercase letters, digits, `.`, `_`, `-` and `/`: each item's name
    // made so; an item whose name gives no key, or the same key as another, is left out (and
    // said in the log), never the whole put.
    let mut keys: HashSet<String> = HashSet::new();
    let mut items: Vec<CatalogEntry> = Vec::new();
    for loaded in library.items.values() {
        let key = catalog_key(&loaded.item.name);
        if key.is_empty() {
            tracing::warn!("templates: the item `{}` has a name the catalog cannot key; it is not searchable by meaning", loaded.item.name);
            continue;
        }
        if !keys.insert(key.clone()) {
            tracing::warn!("templates: the item `{}` gives the catalog key `{key}`, which another item has; it is not searchable by meaning", loaded.item.name);
            continue;
        }
        items.push(CatalogEntry { key, text: loaded.search_text(), tags: loaded.facets() });
    }
    graph.call(memory_methods::CATALOG_PUT, &CatalogPutParams { catalog: CATALOG.to_owned(), items }, crate::graph::PATIENT).await
}

/// An item's key in the memory catalog: its name in lowercase, any character the catalog does not
/// take (`a-z 0-9 . _ - /`) made `-`, at most 200 bytes. Empty when nothing is left.
pub fn catalog_key(name: &str) -> String {
    let key: String = name
        .trim()
        .chars()
        .map(|c| c.to_ascii_lowercase())
        .map(|c| if c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-' | '/') { c } else { '-' })
        .take(200)
        .collect();
    if key.chars().all(|c| matches!(c, '-' | '.' | '_' | '/')) { String::new() } else { key }
}

/// The items a project's style was mixed from: `(:StyleSet)-[:FROM {current, chosen_ms}]->(:Template)`.
/// A new style makes its items' edges current (one `chosen_ms` for all of them) and retires the
/// earlier origins' edges: `memory@1` retires nodes only, so an earlier edge is put again with
/// `current: false` and `replaced_ms`; readers take only `current` edges (the design plugin's
/// `styles::from_templates`).
pub async fn style_from(graph: &Graph, project_id: &str, items: &[String]) -> Result<(), RpcError> {
    let exists = graph.query(&format!("MATCH (s:{STYLE_SET} {{key: $key}}) RETURN s.key"), json!({"key": project_id})).await?;
    let set = gref(STYLE_SET, project_id);
    let now = now_ms();
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    if exists.is_empty() {
        nodes.push(node(STYLE_SET, project_id, json!({"project_id": project_id})));
        edges.push(edge(set.clone(), "OF", gref("Project", project_id)));
    } else {
        let rows = graph
            .query(&format!("MATCH (s:{STYLE_SET} {{key: $key}})-[r:FROM]->(t:{TEMPLATE}) WHERE r.ended_ms IS NULL AND (r.current IS NULL OR r.current = true) RETURN t.key"), json!({"key": project_id}))
            .await?;
        for earlier in rows.iter().filter_map(|row| row.first().and_then(Value::as_str)).filter(|key| !items.iter().any(|name| name.as_str() == *key)) {
            let mut from = edge(set.clone(), "FROM", gref(TEMPLATE, earlier));
            from.props.insert("current".into(), json!(false));
            from.props.insert("replaced_ms".into(), json!(now));
            edges.push(from);
        }
    }
    for name in items {
        let mut from = edge(set.clone(), "FROM", gref(TEMPLATE, name));
        from.props.insert("current".into(), json!(true));
        from.props.insert("chosen_ms".into(), json!(now));
        edges.push(from);
    }
    graph.put(nodes, edges).await
}

/// `(:Project)-[:STARTED_FROM]->(:Template)` for the starter and the backend, and
/// `(:Project)-[:HOSTED_ON]->(:Template)` for the host when one was chosen.
pub async fn started_from(graph: &Graph, project_id: &str, items: &[String], host: Option<&str>) -> Result<(), RpcError> {
    let project = gref("Project", project_id);
    let mut edges: Vec<GraphEdge> = items.iter().map(|name| edge(project.clone(), "STARTED_FROM", gref(TEMPLATE, name))).collect();
    if let Some(host) = host {
        let mut on = edge(project.clone(), "HOSTED_ON", gref(TEMPLATE, host));
        on.props.insert("chosen_ms".into(), json!(now_ms()));
        edges.push(on);
    }
    graph.put(Vec::new(), edges).await
}

/// One line of a job, to the stream.
pub async fn job_line(graph: &Graph, job_id: &str, line: &str, state: &str, project_id: Option<&str>) -> Result<(), RpcError> {
    graph.append(JOBS, vec![json!({"job_id": job_id, "line": line, "state": state, "project_id": project_id, "at_ms": now_ms()})]).await
}
