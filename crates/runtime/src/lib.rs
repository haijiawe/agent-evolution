//! Reusable agent runtime assembly.
//!
//! This crate owns the bridge tools, the context tools and the tool wiring that
//! used to live in `agent-evolution-cli`. The CLI keeps its command parsing, OAuth login
//! and memory prompt wiring; those are product adapters, not runtime policy.
//!
//! The next step is to rename `BuildOptions`/`WiredTools` into the stable
//! `RuntimeOptions`/`Runtime` facade.

pub mod bridges;
pub mod context_tools;
pub mod wiring;

pub use wiring::{build, BuildOptions, McpAuth, WiredTools};
