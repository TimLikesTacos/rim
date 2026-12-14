use std::path::PathBuf;

use crate::buffer::Position;

/// Where a diagnostic came from. Each source is shown distinctly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DiagnosticSource {
    Compiler,
    Clippy,
    /// A failing test (`cargo test`), located at its panic.
    Test,
    /// yaml-language-server (syntax and schema errors in YAML files).
    Yaml,
    /// rustfmt couldn't parse the file (shown at once on save, before cargo).
    Rustfmt,
}

impl DiagnosticSource {
    /// Short name shown in the UI.
    pub fn label(self) -> &'static str {
        match self {
            DiagnosticSource::Compiler => "rustc",
            DiagnosticSource::Clippy => "clippy",
            DiagnosticSource::Test => "test",
            DiagnosticSource::Yaml => "yaml",
            DiagnosticSource::Rustfmt => "rustfmt",
        }
    }
}

/// Totals from the last `cargo test` run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TestSummary {
    pub passed: usize,
    pub failed: usize,
    pub ignored: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Error,
    Warning,
    Note,
    Help,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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
    /// The full text, when there's more than `message`: rustc's rendered
    /// error (code snippet, notes, help), a failing test's output. Shown
    /// with `Space d` / `K` in the problems panel.
    pub detail: Option<String>,
}
