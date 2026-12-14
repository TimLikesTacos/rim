//! rustfmt: format a buffer's text (on save, or with `:fmt`).
//!
//! Runs `rustfmt --emit stdout` on stdin, in the file's directory so the
//! project's `rustfmt.toml` is found, with the edition from the nearest
//! Cargo.toml. Synchronous but bounded by [`TIMEOUT`], so a hung rustfmt
//! can't freeze the editor.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use rim_core::Position;

/// How long rustfmt may take before we give up (and save unformatted).
pub const TIMEOUT: Duration = Duration::from_secs(2);

/// Edition used when no Cargo.toml says otherwise.
const DEFAULT_EDITION: &str = "2024";

/// Why rustfmt couldn't format a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FmtError {
    /// Short reason, e.g. "syntax error: expected `;`".
    pub message: String,
    /// Where in the file the error is (zero-based, char columns), when
    /// rustfmt said: a syntax error it found while parsing.
    pub at: Option<Position>,
}

impl std::fmt::Display for FmtError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<String> for FmtError {
    fn from(message: String) -> Self {
        FmtError { message, at: None }
    }
}

/// Format `text` (a whole `.rs` file) as rustfmt would for the file at
/// `path`. Returns the formatted text, or why it couldn't be formatted.
pub fn format(text: &str, path: &Path) -> Result<String, FmtError> {
    let dir = path
        .parent()
        .filter(|d| d.is_dir())
        .unwrap_or_else(|| Path::new("."));
    let edition = edition_for(dir);
    let mut child = Command::new("rustfmt")
        .args(["--emit", "stdout", "--edition", &edition])
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "rustfmt isn't installed (rustup component add rustfmt)".to_string()
            } else {
                format!("can't run rustfmt: {e}")
            }
        })
        .map_err(FmtError::from)?;

    // Feed stdin and drain the pipes on threads, so a big file can't
    // deadlock on full pipe buffers while we wait with a timeout.
    let mut stdin = child.stdin.take().expect("piped");
    let input = text.to_string();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(input.as_bytes());
    });
    let mut stdout = child.stdout.take().expect("piped");
    let out = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stdout.read_to_string(&mut s);
        s
    });
    let mut stderr = child.stderr.take().expect("piped");
    let err = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s
    });

    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() < TIMEOUT => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(String::from("rustfmt timed out").into());
            }
            Err(e) => return Err(format!("rustfmt: {e}").into()),
        }
    };
    let _ = writer.join();
    let stdout = out.join().unwrap_or_default();
    let stderr = err.join().unwrap_or_default();
    if status.success() {
        return Ok(stdout);
    }
    let first = stderr.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let first = first.strip_prefix("error: ").unwrap_or(first);
    Err(if status.code() == Some(1) {
        FmtError {
            message: format!("syntax error: {first}"),
            at: error_position(&stderr),
        }
    } else {
        format!("rustfmt failed: {first}").into()
    })
}

/// The location of the first error in rustfmt's stderr: its
/// ` --> <stdin>:LINE:COL` line (1-based; columns count chars, as rustc's do).
fn error_position(stderr: &str) -> Option<Position> {
    let loc = stderr
        .lines()
        .find_map(|l| l.trim_start().strip_prefix("--> <stdin>:"))?;
    let (line, col) = loc.trim().split_once(':')?;
    let (line, col): (usize, usize) = (line.parse().ok()?, col.parse().ok()?);
    Some(Position::new(line.checked_sub(1)?, col.saturating_sub(1)))
}

/// The Rust edition for files in `dir`: `package.edition` of the nearest
/// Cargo.toml, following `edition.workspace = true` up to the workspace
/// root. Falls back to 2024.
pub fn edition_for(dir: &Path) -> String {
    let mut inherit = false;
    for d in dir.ancestors() {
        let Ok(text) = std::fs::read_to_string(d.join("Cargo.toml")) else {
            continue;
        };
        let Ok(toml) = text.parse::<toml::Table>() else {
            continue;
        };
        if !inherit && let Some(package) = toml.get("package") {
            match package.get("edition") {
                Some(toml::Value::String(e)) => return e.clone(),
                Some(toml::Value::Table(t)) if t.get("workspace").is_some() => inherit = true,
                // A package without an edition is 2015, but nobody means that.
                _ => return DEFAULT_EDITION.into(),
            }
        }
        if let Some(ws) = toml.get("workspace") {
            return ws
                .get("package")
                .and_then(|p| p.get("edition"))
                .and_then(toml::Value::as_str)
                .unwrap_or(DEFAULT_EDITION)
                .to_string();
        }
    }
    DEFAULT_EDITION.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syntax_error_has_position() {
        let stderr = "error: this file contains an unclosed delimiter\n --> <stdin>:4:3\n  |\n";
        assert_eq!(error_position(stderr), Some(Position::new(3, 2)));
        assert_eq!(error_position("error: nope\n"), None);
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("rim-fmt-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        dir
    }

    #[test]
    fn edition_from_package() {
        let dir = temp_dir("pkg");
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"x\"\nedition = \"2018\"\n",
        )
        .unwrap();
        assert_eq!(edition_for(&dir.join("src")), "2018");
    }

    #[test]
    fn edition_from_workspace() {
        let dir = temp_dir("ws");
        std::fs::write(
            dir.join("Cargo.toml"),
            "[workspace]\nmembers = [\"m\"]\n[workspace.package]\nedition = \"2021\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("m/src")).unwrap();
        std::fs::write(
            dir.join("m/Cargo.toml"),
            "[package]\nname = \"m\"\nedition.workspace = true\n",
        )
        .unwrap();
        assert_eq!(edition_for(&dir.join("m/src")), "2021");
    }

    #[test]
    fn edition_default() {
        let dir = temp_dir("none");
        std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
        assert_eq!(edition_for(&dir.join("src")), "2024");
    }

    #[test]
    fn formats_and_reports_syntax_errors() {
        let dir = temp_dir("run");
        let path = dir.join("src/lib.rs");
        assert_eq!(
            format("fn main(){let x=1;}\n", &path).unwrap(),
            "fn main() {\n    let x = 1;\n}\n"
        );
        let err = format("fn main(){let x=1\n", &path).unwrap_err();
        assert!(err.message.starts_with("syntax error: "), "{err}");
        assert!(err.message.contains("unclosed delimiter"), "{err}");
        assert!(err.at.is_some(), "{err:?}");
    }

    #[test]
    fn uses_project_rustfmt_toml() {
        let dir = temp_dir("cfg");
        std::fs::write(dir.join("rustfmt.toml"), "tab_spaces = 2\n").unwrap();
        let path = dir.join("src/lib.rs");
        assert_eq!(
            format("fn main(){let x=1;}\n", &path).unwrap(),
            "fn main() {\n  let x = 1;\n}\n"
        );
    }
}
