//! `cc-stats`: this app's `stats@1` plugin, which is the SDK's (`cortex_stats_kit::plugin`): the
//! rows every process hands over are written as day files and delivered to a collector on the mesh
//! that manages this app's repository.

fn main() {
    cortex_stats_kit::plugin::main(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"), cc_protocol::release::DEFAULT_REPO);
}
