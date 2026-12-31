//! HL Desk sync, the parts without a window or a network: locking (crypto), who is in and how a
//! computer gets in (keys, pair), and merging changes into the three stores (store, engine). `driver` puts them together:
//! one thread that signs in, lets computers in and keeps the stores in step.
//! The protocol is in docs/sync-plan.md; the service in sync/.

pub mod crypto;
pub mod driver;
pub mod engine;
pub mod keys;
pub mod net;
pub mod pair;
pub mod store;

/// Part of everything that is hashed or locked: another version never opens or matches by accident.
pub const PROTOCOL: &str = "hl-desk-sync-1";

/// What went wrong, in words for the log. The app decides what a person sees.
pub type Result<T, E = String> = std::result::Result<T, E>;
