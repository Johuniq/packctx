//! packctx: pack a repository into a token-budgeted, task-ranked context bundle.
//!
//! The binary is a thin wrapper over this library; see [`pack::pack`] for the
//! main entry point.

pub mod budget;
pub mod cli;
pub mod config;
pub mod git;
pub mod graph;
pub mod lang;
pub mod mcp;
pub mod pack;
pub mod rank;
pub mod redact;
pub mod relevance;
pub mod render;
pub mod resolve;
pub mod stats;
pub mod symbols;
pub mod text;
pub mod tokens;
pub mod walk;

pub use pack::{Mode, Options, Packed, Report, pack};
