//! CortexCode's protocol crate: the mesh SDK's Cortex Plugin Protocol (`cortex_protocol`: CPP/1,
//! the plugin runtime and the shared contracts), re-exported whole, with CortexCode's own
//! contracts beside the shared ones in [`contracts`] and its own helpers ([`hashline`],
//! [`checks`], [`release`]).

pub use cortex_protocol::*;

pub mod contracts;

// Shared helpers, features like the plugin contracts (see `contracts`).
#[cfg(feature = "checks")]
pub mod checks;
#[cfg(feature = "hashline")]
pub mod hashline;
#[cfg(feature = "release")]
pub mod release;
