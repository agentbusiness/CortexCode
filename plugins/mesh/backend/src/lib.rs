//! `cc-mesh`: the mesh@1 plugin. This person's CortexCode instances linked by key: pairing with a
//! short code, a signed membership log, encrypted connections over the local network or a relay,
//! capability cards, a member's window working in this computer's projects, and borrowing a
//! member's model (one tagged for the request's work) through the frame's own `model` contract, and
//! the services its plugins share (`services`); what the person shares with members and guests
//! (`shares`), a member's running app shown here (`forward`), the share gateway (`gateway`), and
//! files and container images sent as streams (`files`, `images`).

pub mod borrow;
pub mod card;
pub mod claims;
pub mod files;
pub mod forward;
pub mod gateway;
pub mod handover;
pub mod identity;
pub mod images;
#[cfg(target_os = "macos")]
pub mod keychain;
pub mod live;
pub mod local;
pub mod machine;
pub mod members;
pub mod net;
pub mod pairing;
pub mod place;
pub mod projects;
pub mod service;
pub mod services;
pub mod shares;
pub mod store;
pub mod words;

/// The app this mesh plugin belongs to, as its card and its local file name it.
pub const SOFTWARE: &str = "cortexcode";

/// How early this app serves models on its computer (`Card::sharing_priority`): the highest first.
pub const SHARING_PRIORITY: u32 = 30;

/// The app as the Keychain names it (`<APP> mesh identity`).
pub const APP: &str = "CortexCode";
