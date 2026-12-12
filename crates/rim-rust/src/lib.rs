//! rim-rust: everything that knows about Rust specifically.
//! Syntax highlighting (tree-sitter) and cargo check / clippy diagnostics.
//! Later: rust-analyzer (LSP), rustfmt.

pub mod cargo;
pub mod highlight;

pub use cargo::{CheckKind, CheckResult, find_project_root, run_check, spawn_check};
pub use highlight::Highlighter;
