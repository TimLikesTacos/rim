//! Runs real `cargo check` / `cargo clippy` on tests/fixtures/sample.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use rim_core::config::RustConfig;
use rim_core::{DiagnosticSource, Position, Severity};
use rim_rust::{CheckKind, find_project_root, run_check, spawn_check};

/// A fresh copy of the fixture project, so builds don't litter the source tree.
fn fixture_copy(name: &str) -> PathBuf {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sample");
    let dst = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&dst);
    fs::create_dir_all(dst.join("src")).unwrap();
    for file in ["Cargo.toml", "src/lib.rs"] {
        fs::copy(src.join(file), dst.join(file)).unwrap();
    }
    dst
}

#[test]
fn check_reports_compiler_warnings() {
    let root = fixture_copy("check");
    let r = run_check(&root, CheckKind::Check, &RustConfig::default());
    assert_eq!(r.error, None);
    let codes: Vec<_> = r.diagnostics.iter().map(|d| d.code.as_deref()).collect();
    assert_eq!(
        codes,
        vec![Some("unused_variables"), Some("unused_variables")]
    );
    let d = &r.diagnostics[1];
    assert_eq!(d.path, root.join("src/lib.rs"));
    // After a line with CJK text: char columns, not bytes.
    assert_eq!(d.start, Position::new(8, 23));
    assert_eq!(d.severity, Severity::Warning);
    assert_eq!(d.source, DiagnosticSource::Compiler);
}

#[test]
fn clippy_reports_only_lints_and_respects_config() {
    let root = fixture_copy("clippy");
    let (tx, rx) = mpsc::channel();
    let mut config = RustConfig::default();
    spawn_check(root.clone(), CheckKind::Clippy, config.clone(), tx.clone());
    let r = rx.recv_timeout(Duration::from_secs(300)).unwrap();
    assert_eq!(r.error, None);
    let codes: Vec<_> = r.diagnostics.iter().map(|d| d.code.as_deref()).collect();
    assert_eq!(codes, vec![Some("clippy::needless_return")]);
    assert_eq!(r.diagnostics[0].source, DiagnosticSource::Clippy);
    assert_eq!(r.diagnostics[0].start, Position::new(4, 4));

    config.clippy.pedantic = true;
    config.clippy.ignore = vec!["must_use_candidate".into()];
    spawn_check(root, CheckKind::Clippy, config, tx);
    let r = rx.recv_timeout(Duration::from_secs(300)).unwrap();
    let codes: Vec<_> = r.diagnostics.iter().map(|d| d.code.as_deref()).collect();
    assert_eq!(
        codes,
        vec![
            Some("clippy::needless_return"),
            Some("clippy::cast_possible_truncation")
        ]
    );
}

#[test]
fn broken_manifest_is_an_error() {
    let root = fixture_copy("broken");
    fs::write(root.join("Cargo.toml"), "[package\n").unwrap();
    let r = run_check(&root, CheckKind::Check, &RustConfig::default());
    assert!(r.diagnostics.is_empty());
    assert!(r.error.is_some_and(|e| !e.is_empty()));
}

#[test]
fn project_root_prefers_workspace() {
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR")).join("roots");
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("ws/member/src")).unwrap();
    fs::write(
        tmp.join("ws/Cargo.toml"),
        "[workspace]\nmembers = [\"member\"]\n",
    )
    .unwrap();
    fs::write(
        tmp.join("ws/member/Cargo.toml"),
        "[package]\nname = \"member\"\n",
    )
    .unwrap();
    fs::write(tmp.join("ws/member/src/lib.rs"), "").unwrap();
    assert_eq!(
        find_project_root(&tmp.join("ws/member/src/lib.rs")),
        Some(tmp.join("ws"))
    );

    // A package with its own [workspace] is its own root.
    let sample = fixture_copy("root");
    assert_eq!(find_project_root(&sample.join("src/lib.rs")), Some(sample));

    // This crate belongs to rim's workspace.
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert_eq!(
        find_project_root(manifest_dir).as_deref(),
        manifest_dir.parent().and_then(Path::parent)
    );
}
