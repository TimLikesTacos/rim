use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

use rim_core::config::RustConfig;
use rim_core::{Diagnostic, DiagnosticSource};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckKind {
    /// `cargo check`
    Check,
    /// `cargo clippy`
    Clippy,
}

impl CheckKind {
    pub fn source(self) -> DiagnosticSource {
        match self {
            CheckKind::Check => DiagnosticSource::Compiler,
            CheckKind::Clippy => DiagnosticSource::Clippy,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CheckResult {
    pub kind: CheckKind,
    /// Already filtered according to `RustConfig` (warnings off, ignored codes).
    pub diagnostics: Vec<Diagnostic>,
    /// Set if cargo itself couldn't run (not found, bad manifest, ...).
    pub error: Option<String>,
}

/// Walk up from `start` to the nearest directory containing `Cargo.toml`.
pub fn find_project_root(start: &Path) -> Option<PathBuf> {
    let start = if start.is_file() {
        start.parent()?
    } else {
        start
    };
    start
        .ancestors()
        .find(|d| d.join("Cargo.toml").is_file())
        .map(Path::to_path_buf)
}

/// Run a check on a background thread; send exactly one `CheckResult` when done.
pub fn spawn_check(_root: PathBuf, kind: CheckKind, _config: RustConfig, tx: Sender<CheckResult>) {
    // TODO(rust agent): run cargo with --message-format=json, parse, filter.
    let _ = tx.send(CheckResult {
        kind,
        diagnostics: Vec::new(),
        error: Some("not implemented".into()),
    });
}
