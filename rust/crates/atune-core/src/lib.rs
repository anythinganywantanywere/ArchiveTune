//! atune-core — shared domain types, errors, config (M1).
//! Kotlin sources mapped here: none directly; this crate is the common
//! vocabulary the other crates build on (AGENT.md §3).
#![forbid(unsafe_code)]
pub mod error;
pub mod types;
pub mod zip;
pub use error::{AtuneError, Result};
pub use types::{SongId, VideoId};

/// Crate version, also exposed over FFI for the Kotlin shell to log.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
