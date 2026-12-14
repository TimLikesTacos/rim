//! `cargo test`: run the suite and turn failures into diagnostics located at
//! their panic, plus pass/fail totals.
//!
//! libtest's JSON output is still nightly-only, so this parses the normal
//! human-readable output, which has been stable for years.

use std::path::Path;
use std::process::Command;

use rim_core::{Diagnostic, DiagnosticSource, Position, Severity, TestSummary};

use crate::cargo::{CheckKind, CheckResult};

/// Run the whole test suite and wait for it.
pub fn run_tests(root: &Path) -> CheckResult {
    let fail = |error: String| CheckResult {
        kind: CheckKind::Test,
        diagnostics: Vec::new(),
        error: Some(error),
        test_summary: None,
    };
    let output = Command::new("cargo")
        .current_dir(root)
        .args(["test", "--no-fail-fast", "--color=never"])
        .env("RUST_BACKTRACE", "0")
        .output();
    let output = match output {
        Ok(o) => o,
        Err(e) => return fail(format!("could not run cargo: {e}")),
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed = parse(&stdout, root);
    if !output.status.success() && parsed.summary.is_none() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return fail(if stderr.contains("could not compile") {
            "tests don't compile (see :check)".into()
        } else {
            stderr
                .lines()
                .find(|l| l.starts_with("error"))
                .unwrap_or("cargo test failed")
                .to_string()
        });
    }
    CheckResult {
        kind: CheckKind::Test,
        diagnostics: parsed.failures,
        error: None,
        test_summary: Some(parsed.summary.unwrap_or_default()),
    }
}

#[derive(Debug, Default)]
struct Parsed {
    failures: Vec<Diagnostic>,
    /// None if no `test result:` line was seen at all.
    summary: Option<TestSummary>,
}

fn parse(stdout: &str, root: &Path) -> Parsed {
    let mut out = Parsed::default();
    let lines: Vec<&str> = stdout.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if let Some(rest) = line.strip_prefix("test result: ") {
            let s = out.summary.get_or_insert_with(TestSummary::default);
            s.passed += count(rest, "passed");
            s.failed += count(rest, "failed");
            s.ignored += count(rest, "ignored");
        } else if let Some(name) = line
            .strip_prefix("---- ")
            .and_then(|l| l.strip_suffix(" stdout ----"))
        {
            // The failure's captured output runs until the next block or list.
            let end = lines[i + 1..]
                .iter()
                .position(|l| {
                    l.starts_with("---- ") || *l == "failures:" || l.starts_with("test result: ")
                })
                .map_or(lines.len(), |n| i + 1 + n);
            out.failures.push(failure(name, &lines[i + 1..end], root));
            i = end;
            continue;
        }
        i += 1;
    }
    out
}

/// "3 passed; 1 failed; ..." -> the number before `word`.
fn count(s: &str, word: &str) -> usize {
    s.split(';')
        .filter_map(|part| {
            part.trim()
                .trim_start_matches("ok. ")
                .trim_start_matches("FAILED. ")
                .strip_suffix(word)
        })
        .find_map(|n| n.trim().parse().ok())
        .unwrap_or(0)
}

fn failure(name: &str, block: &[&str], root: &Path) -> Diagnostic {
    // thread 'tests::x' panicked at src/lib.rs:10:5:
    // thread 'tests::x' (9381) panicked at src/lib.rs:10:5:   (newer Rust)
    let panic = block
        .iter()
        .position(|l| l.starts_with("thread '") && l.contains(" panicked at "));
    let location = panic.and_then(|p| {
        let loc = block[p]
            .split(" panicked at ")
            .nth(1)?
            .trim()
            .trim_end_matches(':');
        let mut parts = loc.rsplitn(3, ':');
        let col: usize = parts.next()?.parse().ok()?;
        let line: usize = parts.next()?.parse().ok()?;
        let path = root.join(parts.next()?);
        path.is_file()
            .then_some((path, line.saturating_sub(1), col.saturating_sub(1)))
    });
    // The panic message: lines after the panic line, minus libtest's notes.
    let detail: Vec<&str> = match panic {
        Some(p) => block[p + 1..]
            .iter()
            .copied()
            .filter(|l| !l.starts_with("note: "))
            .collect(),
        None => block.to_vec(),
    };
    let detail = detail
        .iter()
        .map(|l| l.trim_end())
        .filter(|l| !l.is_empty())
        .take(6)
        .collect::<Vec<_>>()
        .join("\n");
    let message = if detail.is_empty() {
        format!("{name} failed")
    } else {
        format!("{name}: {detail}")
    };
    // All of it for the detail view: the panic line, message and notes.
    let full = block
        .iter()
        .map(|l| l.trim_end())
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string();
    let (path, line, col) = location.unwrap_or_else(|| (root.to_path_buf(), 0, 0));
    Diagnostic {
        path,
        start: Position::new(line, col),
        end: Position::new(line, col + 1),
        severity: Severity::Error,
        source: DiagnosticSource::Test,
        code: Some(name.to_string()),
        message,
        detail: Some(full).filter(|f| !f.is_empty()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "
running 3 tests
test tests::ok_one ... ok
test tests::bad ... FAILED
test tests::no_panic - should panic ... FAILED

failures:

---- tests::bad stdout ----

thread 'tests::bad' panicked at src/lib.rs:2:5:
assertion `left == right` failed
  left: 1
 right: 2
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

---- tests::no_panic stdout ----
note: test did not panic as expected

failures:
    tests::bad
    tests::no_panic

test result: FAILED. 1 passed; 2 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s

running 1 test
test src/lib.rs - doc (line 1) ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s
";

    #[test]
    fn parses_failures_and_totals() {
        let dir = std::env::temp_dir().join(format!("rim-test-parse-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/lib.rs"), "fn a() {}\n").unwrap();

        let p = parse(SAMPLE, &dir);
        assert_eq!(
            p.summary,
            Some(TestSummary {
                passed: 2,
                failed: 2,
                ignored: 1
            })
        );
        assert_eq!(p.failures.len(), 2);

        let bad = &p.failures[0];
        assert_eq!(bad.path, dir.join("src/lib.rs"));
        assert_eq!(bad.start, Position::new(1, 4));
        assert_eq!(bad.code.as_deref(), Some("tests::bad"));
        assert!(
            bad.message
                .starts_with("tests::bad: assertion `left == right` failed\n  left: 1")
        );
        assert!(!bad.message.contains("RUST_BACKTRACE"));

        // No panic location: points at the project root, keeps the note.
        let np = &p.failures[1];
        assert_eq!(np.path, dir);
        assert!(np.message.contains("did not panic as expected"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn newer_panic_format_with_thread_id() {
        let dir = std::env::temp_dir().join(format!("rim-test-parse2-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/lib.rs"), "").unwrap();
        let out = "---- tests::bad stdout ----\n\nthread 'tests::bad' (9381) panicked at src/lib.rs:14:9:\nboom\n\nfailures:\n";
        let p = parse(out, &dir);
        assert_eq!(p.failures[0].path, dir.join("src/lib.rs"));
        assert_eq!(p.failures[0].start, Position::new(13, 8));
        assert_eq!(p.failures[0].message, "tests::bad: boom");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn no_result_line_means_no_summary() {
        assert!(
            parse("error: could not compile", Path::new("/"))
                .summary
                .is_none()
        );
    }
}
