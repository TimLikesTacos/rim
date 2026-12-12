use std::path::PathBuf;

use crate::buffer::Position;

/// Where a diagnostic came from. Compiler and clippy are shown differently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiagnosticSource {
    Compiler,
    Clippy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Error,
    Warning,
    Note,
    Help,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// Absolute path of the file this diagnostic points at.
    pub path: PathBuf,
    /// Zero-based, char columns.
    pub start: Position,
    /// Zero-based, char columns, exclusive.
    pub end: Position,
    pub severity: Severity,
    pub source: DiagnosticSource,
    /// Lint / error code, e.g. `E0308`, `unused_variables`, `clippy::needless_return`.
    pub code: Option<String>,
    pub message: String,
}
