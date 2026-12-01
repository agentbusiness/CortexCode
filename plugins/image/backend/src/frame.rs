//! Calls to other plugins through the frame (memory, the model, design, the tools, the frame's own
//! records) and event publishing. The connection arrives with the first call the frame makes.

use cc_protocol::{Ctx, RpcError, codes};
use serde_json::Value;
use std::sync::{Arc, OnceLock};

#[derive(Clone, Default)]
pub struct Frame {
    ctx: Arc<OnceLock<Ctx>>,
}

impl Frame {
    /// Keep the frame connection (the first one stays).
    pub fn set(&self, ctx: &Ctx) {
        let _ = self.ctx.set(ctx.clone());
    }

    /// Call a method of any category; the frame routes it to the plugin that serves it.
    pub async fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let Some(ctx) = self.ctx.get().cloned() else {
            return Err(RpcError::new(codes::UNAVAILABLE, format!("no frame connection for `{method}`")));
        };
        ctx.call(method, params).await
    }

    /// The plugin's configuration from the frame (its `[backend.config]` and the frame config's
    /// values); null before the first call.
    pub fn config(&self) -> Value {
        self.ctx.get().map(Ctx::config).unwrap_or(Value::Null)
    }

    pub fn publish(&self, topic: &str, data: Value) {
        if let Some(ctx) = self.ctx.get() {
            ctx.publish(topic, data);
        }
    }
}

/// Whether a call failed because nothing serves the method now (no such plugin is installed, or
/// it is restarting).
pub fn absent(error: &RpcError) -> bool {
    matches!(error.code.as_str(), codes::UNAVAILABLE | codes::UNKNOWN_METHOD | codes::CONNECTION_CLOSED | codes::DRAINING)
}
