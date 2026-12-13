//! rim-rust: everything that knows about Rust specifically.
//! Syntax highlighting (tree-sitter), cargo check / clippy diagnostics and
//! cargo test failures.
//! rust-analyzer client for hover and rename. rustfmt, and project text
//! search (not Rust-specific, but a background job like the checks).
//! Spell checking of comments and Markdown prose.

pub mod cargo;
pub mod fmt;
pub mod highlight;
pub mod lsp;
pub mod search;
pub mod spell;
pub mod terminal;
pub mod test;

pub use cargo::{CheckKind, CheckResult, find_project_root, run_check, spawn_check};
pub use highlight::Highlighter;
