//! Builds, runs and debugs native programs in a sandbox. See `docs/spec.md`.

/// The version, as `--version` says it.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod files;
pub mod sandbox;
pub mod service;
