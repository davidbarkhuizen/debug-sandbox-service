//! Builds, runs and debugs native programs in a sandbox. See `docs/spec.md`.

/// The version, as `--version` says it.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod calls;
pub mod clients;
pub mod clock;
pub mod contexts;
pub mod errors;
pub mod files;
pub mod http;
pub mod log;
pub mod problems;
pub mod remote;
pub mod sandbox;
pub mod service;
pub mod stop;
pub mod tools;
