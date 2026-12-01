//! Named catalogs searched by meaning (`memory.catalog.put`, `memory.catalog.search`): a plugin's
//! own items (a template library, a list of anything with a summary) kept in the app's graph and
//! ranked by IronGraph's automatic embedding index, the same model as code and note search.
//!
//! ```text
//! (:Catalog {key: catalog, first_ms, last_ms})-[:ON]->(:Machine)
//! (:CatalogItem {key: <catalog>/<item key>, name: item key, catalog, text, tags})-[:IN]->(:Catalog)
//! ```
//!
//! A put is the catalog's whole content: every item is written through the graph's own put (so it
//! keeps `first_ms`, `last_ms` and the checks of [`crate::graphapi`]), and the catalog's live items
//! the put left out are retired. A search binds the catalog's live items (with every tag asked)
//! and ranks them; IronGraph embeds after a write, in write order, so items written a moment ago
//! are counted in `pending` instead of being ranked. Part of the shared standard: the same file
//! in CortexCode and CortexTerm.

use crate::graphapi::GraphStore;
use cc_protocol::RpcError;
use cc_protocol::contracts::memory::{
    CatalogHit, CatalogPutParams, CatalogPutResult, CatalogSearchParams, CatalogSearchResult, GraphEdge, GraphLayer, GraphNode, GraphPutParams, GraphQueryParams,
    GraphRef, GraphRetireParams,
};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};

const CATALOG: &str = "Catalog";
const ITEM: &str = "CatalogItem";
/// Items per graph put (two writes each: the node and its edge).
const CHUNK: usize = 2000;
const TEXT_CHARS: usize = 4000;
const KEY_BYTES: usize = 200;
const SEARCH_MAX: u32 = 200;
/// Rows a listing of one catalog reads at most.
const LIST_ROWS: u32 = 5000;

fn valid_catalog(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && name.chars().next().is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
}

fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= KEY_BYTES && key.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-' | '/'))
}

fn item_key(catalog: &str, key: &str) -> String {
    format!("{catalog}/{key}")
}

fn node(label: &str, key: &str, props: Value) -> GraphNode {
    GraphNode { label: label.to_owned(), key: key.to_owned(), props: props.as_object().cloned().unwrap_or_default(), temporal: Map::new() }
}

fn edge(from: GraphRef, rel: &str, to: GraphRef) -> GraphEdge {
    GraphEdge { from, rel: rel.to_owned(), to, props: Map::new(), temporal: Map::new() }
}

fn gref(label: &str, key: &str) -> GraphRef {
    GraphRef { label: label.to_owned(), key: key.to_owned() }
}

/// The catalog's live items: `(item key, tags)`.
async fn live(store: &GraphStore, catalog: &str) -> Result<Vec<(String, Vec<String>)>, RpcError> {
    let mut params = Map::new();
    params.insert("catalog".into(), json!(catalog));
    let rows = store
        .query(GraphQueryParams {
            cypher: format!("MATCH (i:{ITEM} {{catalog: $catalog}}) WHERE i.ended_ms IS NULL RETURN i.name, i.tags"),
            params,
            limit: Some(LIST_ROWS),
        })
        .await?;
    Ok(rows
        .rows
        .iter()
        .filter_map(|row| {
            let key = row.first()?.as_str()?.to_owned();
            let tags = row.get(1).and_then(Value::as_array).map(|tags| tags.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
            Some((key, tags))
        })
        .collect())
}

/// `memory.catalog.put`.
pub async fn put(store: &GraphStore, request: CatalogPutParams) -> Result<CatalogPutResult, RpcError> {
    let catalog = request.catalog.trim().to_owned();
    if !valid_catalog(&catalog) {
        return Err(RpcError::invalid_params(format!("`{catalog}` is not a catalog name: lowercase letters, digits, `.`, `_` and `-`, at most 100 bytes")));
    }
    let mut seen: HashSet<String> = HashSet::new();
    for item in &request.items {
        if !valid_key(&item.key) {
            return Err(RpcError::invalid_params(format!("`{}` is not an item key: lowercase letters, digits, `.`, `_`, `-` and `/`, at most {KEY_BYTES} bytes", item.key)));
        }
        if !seen.insert(item.key.clone()) {
            return Err(RpcError::invalid_params(format!("the item `{}` is in the put twice; give each key once", item.key)));
        }
    }
    let machine = gref("Machine", &store.machine().key);
    let root = gref(CATALOG, &catalog);
    let mut put = 0u32;
    // An empty put still keeps the catalog itself.
    let chunks: Vec<&[cc_protocol::contracts::memory::CatalogEntry]> = if request.items.is_empty() { vec![&[]] } else { request.items.chunks(CHUNK).collect() };
    for chunk in chunks {
        let mut nodes = vec![node(CATALOG, &catalog, json!({}))];
        let mut edges = vec![edge(root.clone(), "ON", machine.clone())];
        for item in chunk {
            let text: String = item.text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(TEXT_CHARS).collect();
            let tags: Vec<String> = item.tags.iter().map(|tag| tag.trim().to_lowercase()).filter(|tag| !tag.is_empty()).collect();
            let key = item_key(&catalog, &item.key);
            // No tags: the property goes (`null`), never an empty list of no type.
            let tags = if tags.is_empty() { Value::Null } else { json!(tags) };
            nodes.push(node(ITEM, &key, json!({"name": item.key, "catalog": catalog, "text": text, "tags": tags})));
            edges.push(edge(gref(ITEM, &key), "IN", root.clone()));
        }
        put += chunk.len() as u32;
        store.put(GraphPutParams { nodes, edges, layer: GraphLayer::Workspace, at_ms: None }).await?;
    }
    let gone: Vec<GraphRef> = live(store, &catalog).await?.into_iter().filter(|(key, _)| !seen.contains(key)).map(|(key, _)| gref(ITEM, &item_key(&catalog, &key))).collect();
    let mut retired = 0u32;
    for chunk in gone.chunks(CHUNK) {
        retired += store.retire(GraphRetireParams { refs: chunk.to_vec(), reason: Some("left out of the catalog".to_owned()), at_ms: None }).await?;
    }
    Ok(CatalogPutResult { put, retired })
}

/// `memory.catalog.search`.
pub async fn search(store: &GraphStore, request: CatalogSearchParams) -> Result<CatalogSearchResult, RpcError> {
    let query = request.query.trim();
    if query.is_empty() {
        return Err(RpcError::invalid_params("memory.catalog.search needs `query`: the words to rank the items by"));
    }
    if !valid_catalog(&request.catalog) {
        return Err(RpcError::invalid_params(format!("`{}` is not a catalog name", request.catalog)));
    }
    let wanted: Vec<String> = request.tags.iter().map(|tag| tag.trim().to_lowercase()).filter(|tag| !tag.is_empty()).collect();
    let scope: Vec<String> = live(store, &request.catalog)
        .await?
        .into_iter()
        .filter(|(_, tags)| wanted.iter().all(|tag| tags.contains(tag)))
        .map(|(key, _)| item_key(&request.catalog, &key))
        .collect();
    if scope.is_empty() {
        return Ok(CatalogSearchResult::default());
    }
    let mut params = Map::new();
    params.insert("keys".into(), json!(scope));
    params.insert("text".into(), json!(query));
    params.insert("k".into(), json!(scope.len()));
    let rows = store
        .query(GraphQueryParams {
            cypher: format!(
                "UNWIND $keys AS k MATCH (i:{ITEM} {{key: k}}) WHERE i.ended_ms IS NULL WITH i SEARCH i IN (EMBEDDING INDEX semantic_nodes FOR TEXT $text LIMIT $k) SCORE AS score RETURN i.name, score"
            ),
            params,
            limit: Some(LIST_ROWS),
        })
        .await?;
    let mut best: HashMap<String, f64> = HashMap::new();
    for row in &rows.rows {
        let (Some(key), Some(score)) = (row.first().and_then(Value::as_str), row.get(1).and_then(Value::as_f64)) else { continue };
        let entry = best.entry(key.to_owned()).or_insert(score);
        if score > *entry {
            *entry = score;
        }
    }
    let pending = (scope.len() as u64).saturating_sub(best.len() as u64);
    let mut hits: Vec<CatalogHit> = best.into_iter().map(|(key, score)| CatalogHit { key, score }).collect();
    hits.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.key.cmp(&b.key)));
    hits.truncate(request.limit.clamp(1, SEARCH_MAX) as usize);
    Ok(CatalogSearchResult { hits, pending })
}
