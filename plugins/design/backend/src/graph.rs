//! The design records in the memory plugin's graph (memory@1: `memory.graph.*`, `memory.stream.*`),
//! called through the frame. Nothing else holds them.
//!
//! Memory may start after this plugin, or restart: a call it refuses as away (`unavailable`,
//! `connection_closed`, `draining`) is tried again every second, up to the caller's patience.

use crate::frame::Frame;
use cc_protocol::contracts::memory::{
    GraphEdge, GraphLayer, GraphNode, GraphPutParams, GraphPutResult, GraphQueryParams, GraphQueryResult, GraphRef, GraphRetireParams, GraphRetireResult,
    MachineInfo, StreamAppendParams, StreamAppendResult, methods,
};
use cc_protocol::{RpcError, codes, parse_params, to_value};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use std::time::Duration;
use tokio::sync::OnceCell;

/// Tries while memory is away, one second apart, for a write.
pub const PATIENT: u32 = 30;
/// Tries for a read on a request's path.
pub const BRIEF: u32 = 5;

/// Whether memory refused a call as away (worth trying again).
fn away(error: &RpcError) -> bool {
    matches!(error.code.as_str(), codes::UNAVAILABLE | codes::CONNECTION_CLOSED | codes::DRAINING)
}

pub struct Graph {
    frame: Frame,
    machine: OnceCell<String>,
}

impl Graph {
    pub fn new(frame: Frame) -> Self {
        Self { frame, machine: OnceCell::new() }
    }

    async fn call<P: Serialize, R: DeserializeOwned>(&self, method: &str, params: &P, tries: u32) -> Result<R, RpcError> {
        let value = to_value(params)?;
        let mut attempt = 1;
        loop {
            match self.frame.call(method, value.clone()).await {
                Ok(answer) => return parse_params(answer),
                Err(error) if away(&error) && attempt < tries => {
                    if attempt == 1 {
                        tracing::info!("design: memory is away ({method}: {}); trying again every second", error.message);
                    }
                    attempt += 1;
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                Err(error) => {
                    let code = if error.code == codes::UNKNOWN_METHOD { codes::UNAVAILABLE } else { error.code.as_str() };
                    return Err(RpcError::new(code, format!("design keeps its records in the memory plugin's graph (memory@1): {method}: {}", error.message)));
                }
            }
        }
    }

    /// This computer's root node (asked once).
    pub async fn machine(&self) -> Result<GraphRef, RpcError> {
        let key = self
            .machine
            .get_or_try_init(|| async {
                let info: MachineInfo = self.call(methods::GRAPH_MACHINE, &json!({}), PATIENT).await?;
                Ok::<_, RpcError>(info.key)
            })
            .await?
            .clone();
        Ok(gref("Machine", &key))
    }

    /// Merge nodes and edges into the workspace layer.
    pub async fn put(&self, nodes: Vec<GraphNode>, edges: Vec<GraphEdge>) -> Result<(), RpcError> {
        if nodes.is_empty() && edges.is_empty() {
            return Ok(());
        }
        let params = GraphPutParams { nodes, edges, layer: GraphLayer::Workspace, at_ms: None };
        let _: GraphPutResult = self.call(methods::GRAPH_PUT, &params, PATIENT).await?;
        Ok(())
    }

    /// Mark nodes as gone (a later put brings them back).
    pub async fn retire(&self, refs: Vec<GraphRef>, reason: &str) -> Result<(), RpcError> {
        if refs.is_empty() {
            return Ok(());
        }
        let params = GraphRetireParams { refs, reason: Some(reason.to_owned()), at_ms: None };
        let _: GraphRetireResult = self.call(methods::GRAPH_RETIRE, &params, PATIENT).await?;
        Ok(())
    }

    /// One read-only statement; its rows.
    pub async fn query(&self, cypher: &str, params: Value) -> Result<Vec<Vec<Value>>, RpcError> {
        let params = GraphQueryParams { cypher: cypher.to_owned(), params: params.as_object().cloned().unwrap_or_default(), limit: Some(5000) };
        let result: GraphQueryResult = self.call(methods::GRAPH_QUERY, &params, BRIEF).await?;
        Ok(result.rows)
    }

    /// Append records to a stream (kept a year: the history of a design is read back for undo).
    pub async fn append(&self, topic: &str, records: Vec<Value>) -> Result<(), RpcError> {
        if records.is_empty() {
            return Ok(());
        }
        let params = StreamAppendParams { topic: topic.to_owned(), records, retention_days: Some(365) };
        let _: StreamAppendResult = self.call(methods::STREAM_APPEND, &params, PATIENT).await?;
        Ok(())
    }
}

pub fn gref(label: &str, key: &str) -> GraphRef {
    GraphRef { label: label.to_owned(), key: key.to_owned() }
}

pub fn node(label: &str, key: &str, props: Value, temporal: Value) -> GraphNode {
    GraphNode {
        label: label.to_owned(),
        key: key.to_owned(),
        props: props.as_object().cloned().unwrap_or_default(),
        temporal: temporal.as_object().cloned().unwrap_or_default(),
    }
}

pub fn edge(from: GraphRef, rel: &str, to: GraphRef) -> GraphEdge {
    GraphEdge { from, rel: rel.to_owned(), to, props: Map::new(), temporal: Map::new() }
}

/// A node cell of a query row (`{id, labels, properties}`): its properties.
pub fn props_of(cell: &Value) -> Map<String, Value> {
    cell.get("properties").and_then(Value::as_object).cloned().unwrap_or_default()
}

/// A row `[node, temporal value, ...]`: the node's properties with each temporal value under its
/// name (a temporal property is read by name, beside the node).
pub fn row_props(row: &[Value], temporal: &[&str]) -> Map<String, Value> {
    let mut props = props_of(row.first().unwrap_or(&Value::Null));
    for (at, name) in temporal.iter().enumerate() {
        if let Some(value) = row.get(at + 1).filter(|value| !value.is_null()) {
            props.insert((*name).to_owned(), value.clone());
        }
    }
    props
}

pub fn text(props: &Map<String, Value>, name: &str) -> String {
    props.get(name).and_then(Value::as_str).unwrap_or_default().to_owned()
}

pub fn opt_text(props: &Map<String, Value>, name: &str) -> Option<String> {
    props.get(name).and_then(Value::as_str).filter(|value| !value.is_empty()).map(str::to_owned)
}

pub fn number(props: &Map<String, Value>, name: &str) -> u64 {
    props.get(name).and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f.max(0.0) as u64))).unwrap_or(0)
}

pub fn opt_number(props: &Map<String, Value>, name: &str) -> Option<u64> {
    props.get(name).filter(|v| !v.is_null()).map(|_| number(props, name))
}

pub fn float(props: &Map<String, Value>, name: &str) -> f64 {
    props.get(name).and_then(Value::as_f64).unwrap_or(0.0)
}

pub fn texts(props: &Map<String, Value>, name: &str) -> Vec<String> {
    props.get(name).and_then(Value::as_array).map(|l| l.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default()
}

/// An optional value as a property: `None` removes the property.
pub fn or_null<T: Serialize>(value: &Option<T>) -> Value {
    value.as_ref().map(|v| serde_json::to_value(v).unwrap_or(Value::Null)).unwrap_or(Value::Null)
}
