//! `cargo check` / `cargo clippy` diagnostics.
//!
//! Cargo runs on a background thread with `--message-format=json`; each
//! `compiler-message` line becomes at most one [`Diagnostic`] (from the
//! message's primary span), filtered according to [`RustConfig`].
//!
//! Clippy uses its own target dir (`<target>/rim-clippy`). Check and clippy
//! fingerprint workspace crates differently, so sharing one dir would make
//! each run invalidate the other's work, and the two could not run at the
//! same time because of cargo's build-directory lock.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::Sender;

use rim_core::config::RustConfig;
use rim_core::{Diagnostic, DiagnosticSource, Position, Severity, TestSummary};
use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckKind {
    /// `cargo check`
    Check,
    /// `cargo clippy`
    Clippy,
    /// `cargo test`
    Test,
}

impl CheckKind {
    pub fn source(self) -> DiagnosticSource {
        match self {
            CheckKind::Check => DiagnosticSource::Compiler,
            CheckKind::Clippy => DiagnosticSource::Clippy,
            CheckKind::Test => DiagnosticSource::Test,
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
    /// Pass/fail totals, for `CheckKind::Test` runs that got that far.
    pub test_summary: Option<TestSummary>,
}

/// The cargo project `start` (a file or directory) belongs to. Prefers the
/// workspace root: from the nearest `Cargo.toml`, walk up to the first one
/// with a `[workspace]` table, like cargo does. Falls back to the nearest
/// `Cargo.toml` if there is no workspace above it.
pub fn find_project_root(start: &Path) -> Option<PathBuf> {
    let start = if start.is_file() {
        start.parent()?
    } else {
        start
    };
    let nearest = start.ancestors().find(|d| d.join("Cargo.toml").is_file())?;
    let workspace = nearest
        .ancestors()
        .find(|d| has_workspace_table(&d.join("Cargo.toml")));
    Some(workspace.unwrap_or(nearest).to_path_buf())
}

fn has_workspace_table(manifest: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(manifest) else {
        return false;
    };
    match text.parse::<toml::Table>() {
        Ok(table) => table.contains_key("workspace"),
        Err(_) => false,
    }
}

/// Run a check on a background thread; send exactly one `CheckResult` when done.
pub fn spawn_check(root: PathBuf, kind: CheckKind, config: RustConfig, tx: Sender<CheckResult>) {
    std::thread::spawn(move || {
        let result =
            std::panic::catch_unwind(|| run_check(&root, kind, &config)).unwrap_or_else(|_| {
                CheckResult {
                    kind,
                    diagnostics: Vec::new(),
                    error: Some("internal error while running cargo".into()),
                    test_summary: None,
                }
            });
        let _ = tx.send(result);
    });
}

/// Run a check and wait for it. `spawn_check` is this on a thread.
pub fn run_check(root: &Path, kind: CheckKind, config: &RustConfig) -> CheckResult {
    if kind == CheckKind::Test {
        return crate::test::run_tests(root);
    }
    let fail = |error: String| CheckResult {
        kind,
        diagnostics: Vec::new(),
        error: Some(error),
        test_summary: None,
    };
    let output = match cargo_command(root, kind, config).output() {
        Ok(output) => output,
        Err(e) => return fail(format!("could not run cargo: {e}")),
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let all = parse_messages(&stdout, root, kind);

    // A failed build with no compile errors means cargo itself failed
    // (bad manifest, clippy not installed, ...): say why.
    if !output.status.success() && !all.iter().any(|d| d.severity == Severity::Error) {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return fail(cargo_error(&stderr).unwrap_or_else(|| format!("cargo {}", output.status)));
    }

    // Clippy can't lint code that doesn't compile; saying "clean" would
    // hide the errors `check` just reported.
    if kind == CheckKind::Clippy && all.iter().any(is_build_error) {
        return fail(CLIPPY_BLOCKED.into());
    }

    CheckResult {
        kind,
        diagnostics: all.into_iter().filter(|d| keep(d, kind, config)).collect(),
        error: None,
        test_summary: None,
    }
}

fn cargo_command(root: &Path, kind: CheckKind, config: &RustConfig) -> Command {
    let mut cmd = Command::new("cargo");
    cmd.current_dir(root);
    match kind {
        CheckKind::Check => {
            cmd.arg("check");
        }
        CheckKind::Clippy => {
            let target = std::env::var_os("CARGO_TARGET_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| root.join("target"));
            cmd.arg("clippy")
                .arg("--target-dir")
                .arg(target.join("rim-clippy"));
        }
        CheckKind::Test => unreachable!("tests run through crate::test"),
    }
    cmd.args(["--message-format=json", "--all-targets", "--color=never"]);
    if kind == CheckKind::Clippy && config.clippy.pedantic {
        cmd.args(["--", "-W", "clippy::pedantic"]);
    }
    cmd
}

/// The most useful line of cargo's stderr when it failed on its own.
fn cargo_error(stderr: &str) -> Option<String> {
    let lines = || stderr.lines().map(str::trim).filter(|l| !l.is_empty());
    lines()
        .find(|l| l.starts_with("error"))
        .or_else(|| lines().next_back())
        .map(|l| l.strip_prefix("error: ").unwrap_or(l).to_string())
}

/// `CheckResult::error` when clippy didn't lint because the build failed.
pub const CLIPPY_BLOCKED: &str = "not run: the code doesn't compile";

/// A compile error (not a clippy lint set to deny).
fn is_build_error(d: &Diagnostic) -> bool {
    d.severity == Severity::Error && !d.code.as_deref().is_some_and(|c| c.starts_with("clippy::"))
}

/// Should this diagnostic be shown, given the check kind and config?
fn keep(d: &Diagnostic, kind: CheckKind, config: &RustConfig) -> bool {
    let code = d.code.as_deref();
    match kind {
        CheckKind::Check => {
            // Errors are always shown, whatever the config says.
            d.severity == Severity::Error
                || (config.compiler.warnings
                    && !code.is_some_and(|c| config.compiler.ignore.iter().any(|i| i == c)))
        }
        CheckKind::Clippy => {
            // Only clippy's own lints: compiler warnings come from `check`.
            let Some(lint) = code.and_then(|c| c.strip_prefix("clippy::")) else {
                return false;
            };
            !config
                .clippy
                .ignore
                .iter()
                .any(|i| i.strip_prefix("clippy::").unwrap_or(i) == lint)
        }
        // Test failures are never filtered.
        CheckKind::Test => true,
    }
}

/// Parse cargo's JSON output into diagnostics (unfiltered, deduplicated,
/// sorted by path and position). Relative paths are joined onto the
/// workspace root that `root` belongs to.
fn parse_messages(json: &str, root: &Path, kind: CheckKind) -> Vec<Diagnostic> {
    let workspace = find_project_root(root).unwrap_or_else(|| root.to_path_buf());
    let mut out: Vec<Diagnostic> = Vec::new();
    for line in json.lines() {
        let Ok(msg) = serde_json::from_str::<CargoMessage>(line) else {
            continue;
        };
        if msg.reason != "compiler-message" {
            continue;
        }
        let Some(d) = msg.message.and_then(|m| to_diagnostic(m, &workspace, kind)) else {
            continue;
        };
        // `--all-targets` compiles lib and lib-test from the same files.
        // (Compared without `detail`: the rendered text may differ a little.)
        let same = |o: &Diagnostic| {
            (&o.path, o.start, o.end, o.severity, &o.code, &o.message)
                == (&d.path, d.start, d.end, d.severity, &d.code, &d.message)
        };
        if !out.iter().any(same) {
            out.push(d);
        }
    }
    out.sort_by(|a, b| (&a.path, a.start).cmp(&(&b.path, b.start)));
    out
}

fn to_diagnostic(m: CompilerMessage, workspace: &Path, kind: CheckKind) -> Option<Diagnostic> {
    let severity = match m.level.as_str() {
        "error" | "error: internal compiler error" => Severity::Error,
        "warning" => Severity::Warning,
        "note" => Severity::Note,
        "help" => Severity::Help,
        _ => return None, // "failure-note" and friends
    };
    if m.message.starts_with("aborting due to") {
        return None;
    }
    let span = m.spans.into_iter().find(|s| s.is_primary)?;
    if span.file_name.starts_with('<') {
        return None; // e.g. `<anon>`: nowhere to show it
    }
    // rustc lines and columns are 1-based; columns count chars.
    let pos =
        |line: usize, col: usize| Position::new(line.saturating_sub(1), col.saturating_sub(1));
    let message = match span.label {
        Some(label) if !label.is_empty() => format!("{}: {label}", m.message),
        _ => m.message,
    };
    Some(Diagnostic {
        path: workspace.join(&span.file_name),
        start: pos(span.line_start, span.column_start),
        end: pos(span.line_end, span.column_end),
        severity,
        source: kind.source(),
        code: m.code.map(|c| c.code),
        message,
        detail: m
            .rendered
            .map(|r| r.trim_end().to_string())
            .filter(|r| !r.is_empty()),
    })
}

/// One line of `cargo --message-format=json`; only the parts we use.
#[derive(Deserialize)]
struct CargoMessage {
    reason: String,
    message: Option<CompilerMessage>,
}

#[derive(Deserialize)]
struct CompilerMessage {
    message: String,
    /// rustc's full human-readable output for this message.
    #[serde(default)]
    rendered: Option<String>,
    level: String,
    code: Option<Code>,
    spans: Vec<Span>,
}

#[derive(Deserialize)]
struct Code {
    code: String,
}

#[derive(Deserialize)]
struct Span {
    file_name: String,
    line_start: usize,
    line_end: usize,
    column_start: usize,
    column_end: usize,
    is_primary: bool,
    label: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Trimmed-down real output of `cargo clippy --message-format=json`
    /// on tests/fixtures/sample, plus an error and the noise around it.
    const SAMPLE: &str = r#"{"reason":"compiler-artifact","package_id":"path+file:///ws#0.1.0","target":{"name":"sample"},"filenames":[]}
{"reason":"compiler-message","package_id":"path+file:///ws#0.1.0","message":{"rendered":"warning: unused variable","$message_type":"diagnostic","children":[{"children":[],"code":null,"level":"help","message":"if this is intentional, prefix it with an underscore","rendered":null,"spans":[]}],"code":{"code":"unused_variables","explanation":null},"level":"warning","message":"unused variable: `also_unused`","spans":[{"byte_end":146,"byte_start":135,"column_end":35,"column_start":24,"expansion":null,"file_name":"src/lib.rs","is_primary":true,"label":null,"line_end":9,"line_start":9,"suggested_replacement":null,"suggestion_applicability":null,"text":[]}]}}
{"reason":"compiler-message","package_id":"path+file:///ws#0.1.0","message":{"rendered":"warning: unused variable","$message_type":"diagnostic","children":[],"code":{"code":"unused_variables","explanation":null},"level":"warning","message":"unused variable: `also_unused`","spans":[{"byte_end":146,"byte_start":135,"column_end":35,"column_start":24,"expansion":null,"file_name":"src/lib.rs","is_primary":true,"label":null,"line_end":9,"line_start":9,"suggested_replacement":null,"suggestion_applicability":null,"text":[]}]}}
{"reason":"compiler-message","package_id":"path+file:///ws#0.1.0","message":{"rendered":"warning: unneeded `return` statement","$message_type":"diagnostic","children":[],"code":{"code":"clippy::needless_return","explanation":null},"level":"warning","message":"unneeded `return` statement","spans":[{"byte_end":137,"byte_start":124,"column_end":18,"column_start":5,"expansion":null,"file_name":"src/lib.rs","is_primary":true,"label":null,"line_end":5,"line_start":5,"suggested_replacement":null,"suggestion_applicability":null,"text":[]}]}}
{"reason":"compiler-message","package_id":"path+file:///ws#0.1.0","message":{"rendered":"error[E0308]: mismatched types","$message_type":"diagnostic","children":[],"code":{"code":"E0308","explanation":"..."},"level":"error","message":"mismatched types","spans":[{"byte_end":20,"byte_start":15,"column_end":12,"column_start":7,"expansion":null,"file_name":"src/main.rs","is_primary":false,"label":"expected due to this","line_end":1,"line_start":1,"suggested_replacement":null,"suggestion_applicability":null,"text":[]},{"byte_end":30,"byte_start":25,"column_end":20,"column_start":15,"expansion":null,"file_name":"src/main.rs","is_primary":true,"label":"expected `u32`, found `&str`","line_end":2,"line_start":2,"suggested_replacement":null,"suggestion_applicability":null,"text":[]}]}}
{"reason":"compiler-message","package_id":"path+file:///ws#0.1.0","message":{"rendered":"error: aborting due to 1 previous error","$message_type":"diagnostic","children":[],"code":null,"level":"error","message":"aborting due to 1 previous error","spans":[]}}
{"reason":"compiler-message","package_id":"path+file:///ws#0.1.0","message":{"rendered":"warning: 2 warnings emitted","$message_type":"diagnostic","children":[],"code":null,"level":"warning","message":"2 warnings emitted","spans":[]}}
{"reason":"compiler-message","package_id":"path+file:///ws#0.1.0","message":{"rendered":"","$message_type":"diagnostic","children":[],"code":null,"level":"failure-note","message":"For more information about this error, try `rustc --explain E0308`.","spans":[]}}
not json at all
{"reason":"build-finished","success":false}
"#;

    fn root() -> PathBuf {
        PathBuf::from("/nonexistent/ws")
    }

    fn codes(ds: &[Diagnostic]) -> Vec<&str> {
        ds.iter()
            .map(|d| d.code.as_deref().unwrap_or("-"))
            .collect()
    }

    fn filtered(kind: CheckKind, config: &RustConfig) -> Vec<Diagnostic> {
        parse_messages(SAMPLE, &root(), kind)
            .into_iter()
            .filter(|d| keep(d, kind, config))
            .collect()
    }

    #[test]
    fn parses_primary_spans() {
        let ds = parse_messages(SAMPLE, &root(), CheckKind::Check);
        // Duplicate (lib + lib test) collapsed; summaries and notes skipped.
        assert_eq!(
            codes(&ds),
            vec!["clippy::needless_return", "unused_variables", "E0308"]
        );
        let unused = &ds[1];
        assert_eq!(unused.path, PathBuf::from("/nonexistent/ws/src/lib.rs"));
        assert_eq!(unused.start, Position::new(8, 23));
        assert_eq!(unused.end, Position::new(8, 34));
        assert_eq!(unused.severity, Severity::Warning);
        assert_eq!(unused.source, DiagnosticSource::Compiler);
        assert_eq!(unused.message, "unused variable: `also_unused`");
        // The full text is kept for the detail view.
        assert_eq!(unused.detail.as_deref(), Some("warning: unused variable"));

        let err = &ds[2];
        assert_eq!(err.severity, Severity::Error);
        assert_eq!(err.start, Position::new(1, 14));
        assert_eq!(
            err.message,
            "mismatched types: expected `u32`, found `&str`"
        );
    }

    #[test]
    fn clippy_keeps_only_clippy_lints() {
        let ds = filtered(CheckKind::Clippy, &RustConfig::default());
        assert_eq!(codes(&ds), vec!["clippy::needless_return"]);
        assert_eq!(ds[0].source, DiagnosticSource::Clippy);
    }

    #[test]
    fn clippy_ignore_with_or_without_prefix() {
        for name in ["needless_return", "clippy::needless_return"] {
            let mut config = RustConfig::default();
            config.clippy.ignore = vec![name.into()];
            assert!(filtered(CheckKind::Clippy, &config).is_empty(), "{name}");
        }
    }

    #[test]
    fn compiler_warnings_off_keeps_errors() {
        let mut config = RustConfig::default();
        config.compiler.warnings = false;
        assert_eq!(codes(&filtered(CheckKind::Check, &config)), vec!["E0308"]);
    }

    #[test]
    fn compiler_ignore_hides_warning_codes_not_errors() {
        let mut config = RustConfig::default();
        config.compiler.ignore = vec!["unused_variables".into(), "E0308".into()];
        assert_eq!(
            codes(&filtered(CheckKind::Check, &config)),
            vec!["clippy::needless_return", "E0308"]
        );
    }

    #[test]
    fn cargo_error_line() {
        let stderr = "    Updating index\nerror: no such command: `clippy`\n\n\tView all installed commands with `cargo --list`\n";
        assert_eq!(
            cargo_error(stderr).as_deref(),
            Some("no such command: `clippy`")
        );
        assert_eq!(cargo_error("  \n").as_deref(), None);
    }

    #[test]
    fn pedantic_flag() {
        let mut config = RustConfig::default();
        let args = |c: &RustConfig, k| {
            cargo_command(&root(), k, c)
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        assert!(!args(&config, CheckKind::Clippy).contains(&"clippy::pedantic".into()));
        config.clippy.pedantic = true;
        assert!(args(&config, CheckKind::Clippy).ends_with(&[
            "--".into(),
            "-W".into(),
            "clippy::pedantic".into()
        ]));
        assert!(!args(&config, CheckKind::Check).contains(&"--".into()));
    }
}
