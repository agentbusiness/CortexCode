//! CortexCode's own declarations of what the shared contracts leave to each app: its model tags and
//! its flow. A record or a call from before tags and flows were named carries none (an empty tag,
//! an empty `flows` or `flow`): CortexCode reads it as its declared default here.

/// The work a model is for, as CortexCode names it. A model plugin declares its model's tags
/// (`model::ModelInfo::tags`); a request names one (`mesh.claim {tag}`), and only a model with that
/// tag takes it. A computer that does not know a tag never claims a model by it.
pub mod tags {
    /// Writing and changing code: the chat flow, its agents and their background calls.
    pub const CODING: &str = "coding";
    /// Making and changing pictures (the `image@1` plugin). Not a language model: a computer's card
    /// lists its picture model under this tag (`image::pictures`) so a member that cannot make
    /// pictures asks one that can.
    pub const IMAGE: &str = "image";
}

/// CortexCode's tag: what an empty tag on the wire means.
pub fn default_tag() -> String {
    tags::CODING.to_owned()
}

/// A model's tags as read from the wire: empty (a peer from before tags) is CortexCode's default.
pub fn tags_or_default(tags: &[String]) -> Vec<String> {
    if tags.is_empty() { vec![default_tag()] } else { tags.to_vec() }
}

/// CortexCode's flows (`frame::flows`).
pub mod flows {
    /// CortexCode's own flow, and every project's and session's from before flows were named.
    pub const CODING: &str = "coding";

    /// The flow a new session or project gets when none is named.
    pub fn default_flow() -> String {
        CODING.to_owned()
    }

    /// The flows a new project gets when none are named.
    pub fn default_flows() -> Vec<String> {
        vec![default_flow()]
    }

    /// A session's flow as read from a record: empty (from before flows were named) is
    /// [`CODING`].
    pub fn flow_or_default(flow: &str) -> &str {
        if flow.is_empty() { CODING } else { flow }
    }

    /// A project's flows as read from a record: none (from before flows were named) is
    /// [`default_flows`].
    pub fn flows_or_default(flows: &[String]) -> Vec<String> {
        if flows.is_empty() { default_flows() } else { flows.to_vec() }
    }
}
