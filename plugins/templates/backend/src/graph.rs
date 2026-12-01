//! The templates records in the memory plugin's graph (memory@1: `memory.graph.*`,
//! `memory.stream.*`, `memory.catalog.*`), called through the frame. Nothing else holds them.
//!
//! Memory may start after this plugin, or restart: a call it refuses as away (`unavailable`,
//! `connection_closed`, `draining`) is tried again every second, up to the caller's patience.

use crate::frame::Frame;
use cc_protocol::contracts::memory::{
    GraphEdge, GraphLayer, GraphNode, GraphPutParams, GraphPutResult, GraphQueryParams, GraphQueryResult, GraphRef, GraphRetireParams, GraphRetireResult,
    MachineInfo, StreamAppendParams, StreamAppendResult, StreamReadParams, StreamReadResult, methods,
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

    pub async fn call<P: Serialize, R: DeserializeOwned>(&self, method: &str, params: &P, tries: u32) -> Result<R, RpcError> {
        let value = to_value(params)?;
        let mut attempt = 1;
        loop {
            match self.frame.call(method, value.clone()).await {
                Ok(answer) => return parse_params(answer),
                Err(error) if away(&error) && attempt < tries => {
                    if attempt == 1 {
                        tracing::info!("templates: memory is away ({method}: {}); trying again every second", error.message);
                    }
                    attempt += 1;
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                Err(error) => {
                    let code = if error.code == codes::UNKNOWN_METHOD { codes::UNAVAILABLE } else { error.code.as_str() };
                    return Err(RpcError::new(code, format!("templates keeps its records in the memory plugin's graph (memory@1): {method}: {}", error.message)));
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

    pub async fn put(&self, nodes: Vec<GraphNode>, edges: Vec<GraphEdge>) -> Result<(), RpcError> {
        if nodes.is_empty() && edges.is_empty() {
            return Ok(());
        }
        let params = GraphPutParams { nodes, edges, layer: GraphLayer::Workspace, at_ms: None };
        let _: GraphPutResult = self.call(methods::GRAPH_PUT, &params, PATIENT).await?;
        Ok(())
    }

    pub async fn retire(&self, refs: Vec<GraphRef>, reason: &str) -> Result<(), RpcError> {
        if refs.is_empty() {
            return Ok(());
        }
        let params = GraphRetireParams { refs, reason: Some(reason.to_owned()), at_ms: None };
        let _: GraphRetireResult = self.call(methods::GRAPH_RETIRE, &params, PATIENT).await?;
        Ok(())
    }

    pub async fn query(&self, cypher: &str, params: Value) -> Result<Vec<Vec<Value>>, RpcError> {
        let params = GraphQueryParams { cypher: cypher.to_owned(), params: params.as_object().cloned().unwrap_or_default(), limit: Some(5000) };
        let result: GraphQueryResult = self.call(methods::GRAPH_QUERY, &params, BRIEF).await?;
        Ok(result.rows)
    }

    pub async fn append(&self, topic: &str, records: Vec<Value>) -> Result<(), RpcError> {
        if records.is_empty() {
            return Ok(());
        }
        let params = StreamAppendParams { topic: topic.to_owned(), records, retention_days: Some(90) };
        let _: StreamAppendResult = self.call(methods::STREAM_APPEND, &params, PATIENT).await?;
        Ok(())
    }

    /// A topic's records since a time, in order.
    pub async fn read(&self, topic: &str, since_ms: u64) -> Result<StreamReadResult, RpcError> {
        let params = StreamReadParams { topic: topic.to_owned(), from_offset: None, since_ms: Some(since_ms), limit: Some(5000) };
        self.call(methods::STREAM_READ, &params, BRIEF).await
    }
}

pub fn gref(label: &str, key: &str) -> GraphRef {
    GraphRef { label: label.to_owned(), key: key.to_owned() }
}

pub fn node(label: &str, key: &str, props: Value) -> GraphNode {
    GraphNode { label: label.to_owned(), key: key.to_owned(), props: props.as_object().cloned().unwrap_or_default(), temporal: Map::new() }
}

pub fn edge(from: GraphRef, rel: &str, to: GraphRef) -> GraphEdge {
    GraphEdge { from, rel: rel.to_owned(), to, props: Map::new(), temporal: Map::new() }
}

/// A list property: `null` (the property goes) when empty, never an empty list of no type.
pub fn list(values: &[String]) -> Value {
    if values.is_empty() { Value::Null } else { json!(values) }
}
