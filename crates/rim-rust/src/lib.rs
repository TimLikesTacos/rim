//! rim-rust: everything that knows about Rust specifically.
//! Syntax highlighting (tree-sitter), cargo check / clippy diagnostics and
//! cargo test failures.
//! Later: rust-analyzer (LSP), rustfmt.

pub mod cargo;
pub mod highlight;
pub mod test;

pub use cargo::{CheckKind, CheckResult, find_project_root, run_check, spawn_check};
pub use highlight::Highlighter;
