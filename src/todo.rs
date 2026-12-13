//! `:todo <text>`: queue a note about developing *rim itself*.
//!
//! Always writes to `TODO.md` in the rim repo (path baked in at compile time),
//! no matter which project rim is editing, so dogfooding notes land in one
//! place for Claude to work through. See CLAUDE.md.

use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rim_core::config::TodoContext;

pub const TODO_FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/TODO.md");

const HEADER: &str = "# rim dev todos\n\n\
Queued from inside rim with `:todo <text>`. Claude: these are tasks from the\n\
user. Work through unchecked items and tick them (`- [x]`) when done.\n\n";

/// Append a todo, noting the file being edited as `how` says; returns
/// the number of open (unchecked) items.
pub fn add(text: &str, file: Option<&Path>, how: TodoContext) -> io::Result<usize> {
    let context = file.and_then(|f| describe(f, how));
    add_to(Path::new(TODO_FILE), text, context.as_deref(), now_utc())
}

/// How the note names `file`. `TODO.md` is committed (and may be public),
/// so by default only the path inside the file's project is kept: useful
/// later, without the home folder, machine layout or project name.
fn describe(file: &Path, how: TodoContext) -> Option<PathBuf> {
    match how {
        TodoContext::None => None,
        TodoContext::Full => Some(file.to_path_buf()),
        TodoContext::Relative => Some(match project_root(file) {
            Some(root) => file.strip_prefix(&root).ok()?.to_path_buf(),
            None => PathBuf::from(file.file_name()?),
        }),
    }
}

/// The nearest folder above `file` holding a `.git` (dir, or file for
/// worktrees and submodules).
fn project_root(file: &Path) -> Option<PathBuf> {
    file.ancestors()
        .skip(1)
        .find(|dir| dir.join(".git").exists())
        .map(Path::to_path_buf)
}

/// Number of open items (0 if the file doesn't exist).
pub fn open_count() -> usize {
    std::fs::read_to_string(TODO_FILE)
        .map(|s| count_open(&s))
        .unwrap_or(0)
}

fn add_to(file: &Path, text: &str, context: Option<&Path>, when: String) -> io::Result<usize> {
    let exists = file.exists();
    let mut f = OpenOptions::new().create(true).append(true).open(file)?;
    if !exists {
        f.write_all(HEADER.as_bytes())?;
    }
    let ctx = context
        .map(|p| format!(", in {}", p.display()))
        .unwrap_or_default();
    // One line per item: newlines in the text would break the list.
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    writeln!(f, "- [ ] {text} _({when}{ctx})_")?;
    drop(f);
    Ok(count_open(&std::fs::read_to_string(file)?))
}

fn count_open(s: &str) -> usize {
    s.lines()
        .filter(|l| l.trim_start().starts_with("- [ ]"))
        .count()
}

/// "YYYY-MM-DD HH:MM UTC" without pulling in a date crate.
fn now_utc() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (days, rem) = (secs / 86_400, secs % 86_400);
    // Civil-from-days (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02} UTC",
        rem / 3600,
        rem % 3600 / 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appends_with_header_and_counts() {
        let dir = std::env::temp_dir().join(format!("rim-todo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("TODO.md");
        let _ = std::fs::remove_file(&file);
        let n = add_to(
            &file,
            "make  tree\nwider",
            Some(Path::new("/x/a.rs")),
            "T".into(),
        )
        .unwrap();
        assert_eq!(n, 1);
        let n = add_to(&file, "second", None, "T".into()).unwrap();
        assert_eq!(n, 2);
        let s = std::fs::read_to_string(&file).unwrap();
        assert!(s.starts_with("# rim dev todos"));
        assert!(s.contains("- [ ] make tree wider _(T, in /x/a.rs)_\n- [ ] second _(T)_\n"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn context_hides_machine_details_by_default() {
        let dir = std::env::temp_dir().join(format!("rim-todo-ctx-{}", std::process::id()));
        let file = dir.join("proj/src/deep/mod.rs");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::create_dir_all(dir.join("proj/.git")).unwrap();
        let rel = |how| describe(&file, how).map(|p| p.display().to_string());
        assert_eq!(
            rel(TodoContext::Relative).as_deref(),
            Some("src/deep/mod.rs")
        );
        assert_eq!(rel(TodoContext::None), None);
        assert_eq!(rel(TodoContext::Full), Some(file.display().to_string()));
        // Outside any repo: just the file name.
        let loose = dir.join("loose.rs");
        assert_eq!(
            describe(&loose, TodoContext::Relative),
            Some(PathBuf::from("loose.rs"))
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn date_format() {
        let d = now_utc();
        assert_eq!(d.len(), "2026-12-12 14:03 UTC".len());
        assert!(d.starts_with("20"));
    }
}
