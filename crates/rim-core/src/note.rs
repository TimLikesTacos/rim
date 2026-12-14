//! Notes on lines (`Space n`): reminders for later, todos for Claude,
//! comments for a merge request. Plain text, one per line of code.
//!
//! A buffer's notes live on the [`Buffer`](crate::Buffer), like folds, and
//! move with its edits. All notes of a project are kept in one file,
//! `.rim/notes.md` (see [`NoteStore`]), readable by people and Claude:
//!
//! ```text
//! - src/app.rs:363: check the fallback
//!   > let Some(lang) = lang else {
//! ```
//!
//! The `>` line is the noted line's text when the note was written. If the
//! file changed outside rim, a note whose line no longer matches moves to
//! the nearest line that does.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use ropey::Rope;

/// A note on one line of a buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    /// Zero-based line.
    pub line: usize,
    pub text: String,
}

/// The notes of a buffer, sorted by line, at most one per line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Notes {
    notes: Vec<Note>,
}

impl Notes {
    pub fn is_empty(&self) -> bool {
        self.notes.is_empty()
    }

    pub fn len(&self) -> usize {
        self.notes.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Note> {
        self.notes.iter()
    }

    /// The note on `line`.
    pub fn at(&self, line: usize) -> Option<&Note> {
        self.notes.iter().find(|n| n.line == line)
    }

    /// Put `text` on `line`, replacing its note; empty text removes it.
    pub fn set(&mut self, line: usize, text: &str) {
        self.notes.retain(|n| n.line != line);
        let text = text.trim();
        if !text.is_empty() {
            let i = self.notes.partition_point(|n| n.line < line);
            self.notes.insert(
                i,
                Note {
                    line,
                    text: text.to_string(),
                },
            );
        }
    }

    /// The first note after `line`, wrapping around to the first one.
    pub fn next_after(&self, line: usize) -> Option<&Note> {
        self.notes
            .iter()
            .find(|n| n.line > line)
            .or(self.notes.first())
    }

    /// The last note before `line`, wrapping around to the last one.
    pub fn prev_before(&self, line: usize) -> Option<&Note> {
        self.notes
            .iter()
            .rev()
            .find(|n| n.line < line)
            .or(self.notes.last())
    }

    // ------------------------------------------------- following edits

    /// `n` new lines were inserted before old line `at`.
    pub(crate) fn insert_lines(&mut self, at: usize, n: usize) {
        for note in &mut self.notes {
            if note.line >= at {
                note.line += n;
            }
        }
    }

    /// Lines `first..=last` were removed. Their notes aren't thrown away:
    /// they land on the line that took their place.
    pub(crate) fn remove_lines(&mut self, first: usize, last: usize) {
        let n = last - first + 1;
        for note in &mut self.notes {
            if note.line > last {
                note.line -= n;
            } else if note.line >= first {
                note.line = first;
            }
        }
        self.merge_same_line();
    }

    /// Old lines `first..=last` became the `last - first + 1 + delta` lines
    /// starting at `first`.
    pub(crate) fn replace_lines(&mut self, first: usize, last: usize, delta: isize) {
        let new_last = (last as isize + delta).max(first as isize) as usize;
        for note in &mut self.notes {
            if note.line > last {
                note.line = note.line.saturating_add_signed(delta);
            } else if note.line > new_last {
                note.line = new_last;
            }
        }
        self.merge_same_line();
    }

    /// The text went from `old` to `new` in one go (undo / redo): each note
    /// goes to the line nearest its old spot with the same text, if any.
    pub(crate) fn retarget(&mut self, old: &Rope, new: &Rope) {
        for note in &mut self.notes {
            note.line = relocate(new, note.line, &anchor_of(old, note.line));
        }
        self.clamp(new);
    }

    /// Keep every note on a line of `text`.
    pub(crate) fn clamp(&mut self, text: &Rope) {
        let last = line_count(text).saturating_sub(1);
        for note in &mut self.notes {
            note.line = note.line.min(last);
        }
        self.merge_same_line();
    }

    /// Two notes pushed onto one line become one, texts joined.
    fn merge_same_line(&mut self) {
        self.notes.sort_by_key(|n| n.line);
        let mut merged: Vec<Note> = Vec::with_capacity(self.notes.len());
        for note in self.notes.drain(..) {
            match merged.last_mut() {
                Some(prev) if prev.line == note.line => {
                    prev.text.push_str(" / ");
                    prev.text.push_str(&note.text);
                }
                _ => merged.push(note),
            }
        }
        self.notes = merged;
    }
}

/// Lines of `text` as the editor counts them (a final newline doesn't
/// start another line).
fn line_count(text: &Rope) -> usize {
    let n = text.len_lines();
    if n > 1 && text.line(n - 1).len_chars() == 0 {
        n - 1
    } else {
        n
    }
}

/// `line` of `text`, trimmed: what a note remembers of its line.
fn anchor_of(text: &Rope, line: usize) -> String {
    if line >= line_count(text) {
        return String::new();
    }
    text.line(line).to_string().trim().to_string()
}

/// A note as stored: where, what, and the line's text to find it again.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stored {
    line: usize,
    text: String,
    anchor: String,
}

/// Every note of a project, kept in `<project root>/.rim/notes.md`.
#[derive(Debug, Clone)]
pub struct NoteStore {
    root: PathBuf,
    /// Notes per file, by path relative to `root` (`/` separated).
    files: BTreeMap<String, Vec<Stored>>,
}

impl NoteStore {
    /// The store file of a project.
    pub fn file_for(root: &Path) -> PathBuf {
        root.join(".rim").join("notes.md")
    }

    /// Read the project's notes; none yet is fine. Errors name the line.
    pub fn load(root: &Path) -> Result<Self, String> {
        let file = Self::file_for(root);
        let files = match std::fs::read_to_string(&file) {
            Ok(s) => parse(&s).map_err(|e| format!("{}: {e}", file.display()))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(format!("{}: {e}", file.display())),
        };
        Ok(Self {
            root: root.to_path_buf(),
            files,
        })
    }

    /// The path a file's notes are filed under, if it's in the project.
    fn key(&self, path: &Path) -> Option<String> {
        let rel = path.strip_prefix(&self.root).ok()?;
        Some(
            rel.components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/"),
        )
    }

    /// The notes of the file at `path`, whose text is `text`. A note whose
    /// line changed (outside rim) moves to the nearest line matching what
    /// it remembers, if there is one.
    pub fn notes_for(&self, path: &Path, text: &Rope) -> Notes {
        let mut notes = Notes::default();
        let Some(stored) = self.key(path).and_then(|k| self.files.get(&k)) else {
            return notes;
        };
        for s in stored {
            let line = relocate(text, s.line, &s.anchor);
            let text = match notes.at(line) {
                Some(n) => format!("{} / {}", n.text, s.text),
                None => s.text.clone(),
            };
            notes.set(line, &text);
        }
        notes.clamp(text);
        notes
    }

    /// Record the notes of `path` (with its current `text`) and write the
    /// store file. A file outside the project can't have notes.
    pub fn update(&mut self, path: &Path, notes: &Notes, text: &Rope) -> Result<(), String> {
        let Some(key) = self.key(path) else {
            return Err(format!("{} is outside the project", path.display()));
        };
        let stored: Vec<Stored> = notes
            .iter()
            .map(|n| Stored {
                line: n.line,
                text: n.text.clone(),
                anchor: anchor_of(text, n.line),
            })
            .collect();
        if self
            .files
            .get(&key)
            .map_or(stored.is_empty(), |s| *s == stored)
        {
            return Ok(());
        }
        if stored.is_empty() {
            self.files.remove(&key);
        } else {
            self.files.insert(key, stored);
        }
        self.write().map_err(|e| format!("saving notes: {e}"))
    }

    /// A file or directory moved from `from` to `to`: its notes follow.
    pub fn moved(&mut self, from: &Path, to: &Path) -> Result<(), String> {
        let Some(to) = self.key(to) else {
            return self.removed(from); // moved out of the project
        };
        self.rekey(from, |rest| Some(join_key(to.clone(), rest)))
    }

    /// A file or directory was deleted: its notes go too.
    pub fn removed(&mut self, path: &Path) -> Result<(), String> {
        self.rekey(path, |_| None)
    }

    /// Re-file the notes of every file at or under `path`: `to` gets the
    /// rest of the key below `path` and returns the new key (`None` drops them).
    fn rekey(&mut self, path: &Path, to: impl Fn(&str) -> Option<String>) -> Result<(), String> {
        let Some(prefix) = self.key(path) else {
            return Ok(());
        };
        let rest_of = |k: &str| -> Option<String> {
            if k == prefix {
                Some(String::new())
            } else {
                k.strip_prefix(&prefix)?.strip_prefix('/').map(String::from)
            }
        };
        let keys: Vec<String> = self
            .files
            .keys()
            .filter(|k| rest_of(k).is_some())
            .cloned()
            .collect();
        if keys.is_empty() {
            return Ok(());
        }
        for k in keys {
            let notes = self.files.remove(&k).unwrap_or_default();
            if let Some(new) = rest_of(&k).and_then(|rest| to(&rest)) {
                self.files.insert(new, notes);
            }
        }
        self.write().map_err(|e| format!("saving notes: {e}"))
    }

    /// Every note in the project: (absolute path, line, text), by file.
    pub fn all(&self) -> Vec<(PathBuf, usize, String)> {
        self.files
            .iter()
            .flat_map(|(k, notes)| {
                notes
                    .iter()
                    .map(move |n| (self.root.join(k), n.line, n.text.clone()))
            })
            .collect()
    }

    fn write(&self) -> io::Result<()> {
        let file = Self::file_for(&self.root);
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(file, render(&self.files))
    }
}

/// `key` with `rest` (a `/`-separated path below it) appended.
fn join_key(key: String, rest: &str) -> String {
    match (key.is_empty(), rest.is_empty()) {
        (_, true) => key,
        (true, false) => rest.to_string(),
        (false, false) => format!("{key}/{rest}"),
    }
}

/// The line that `anchor` was on: `line` if it still matches, else the
/// nearest line that does, else `line`.
fn relocate(text: &Rope, line: usize, anchor: &str) -> usize {
    if anchor.is_empty() || anchor_of(text, line) == anchor {
        return line;
    }
    let count = line_count(text);
    (1..count)
        .flat_map(|d| [line.checked_sub(d), Some(line + d)])
        .flatten()
        .filter(|&l| l < count)
        .find(|&l| anchor_of(text, l) == anchor)
        .unwrap_or(line)
}

const HEADER: &str = "# rim notes\n\n\
Notes on lines of code, written in rim with `Space n`. Each note is\n\
`- <file>:<line>: <text>`, then the line's text after `>` so rim can find\n\
it again when the file changes.\n";

fn render(files: &BTreeMap<String, Vec<Stored>>) -> String {
    let mut out = String::from(HEADER);
    for (path, notes) in files {
        out.push('\n');
        for n in notes {
            out.push_str(&format!("- {path}:{}: {}\n", n.line + 1, n.text));
            out.push_str(&format!("  > {}\n", n.anchor));
        }
    }
    out
}

fn parse(s: &str) -> Result<BTreeMap<String, Vec<Stored>>, String> {
    let mut files: BTreeMap<String, Vec<Stored>> = BTreeMap::new();
    let mut last: Option<String> = None;
    for (i, line) in s.lines().enumerate() {
        if let Some(rest) = line.strip_prefix("- ") {
            let (path, n, text) = split_note(rest)
                .ok_or_else(|| format!("line {}: expected `- <file>:<line>: <text>`", i + 1))?;
            files.entry(path.clone()).or_default().push(Stored {
                line: n.saturating_sub(1),
                text,
                anchor: String::new(),
            });
            last = Some(path);
        } else if let Some(anchor) = line.trim_start().strip_prefix('>') {
            let note = last
                .as_ref()
                .and_then(|p| files.get_mut(p))
                .and_then(|v| v.last_mut())
                .ok_or_else(|| format!("line {}: `>` line without a note", i + 1))?;
            note.anchor = anchor.trim().to_string();
        }
        // Anything else (the header, blank lines) is prose.
    }
    Ok(files)
}

/// `src/a.rs:12: text` -> ("src/a.rs", 12, "text").
fn split_note(s: &str) -> Option<(String, usize, String)> {
    let mut from = 0;
    while let Some(i) = s[from..].find(':').map(|i| i + from) {
        let rest = &s[i + 1..];
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        if digits > 0 && rest[digits..].starts_with(':') {
            let n = rest[..digits].parse().ok()?;
            let text = rest[digits + 1..].trim().to_string();
            return Some((s[..i].to_string(), n, text));
        }
        from = i + 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notes(items: &[(usize, &str)]) -> Notes {
        let mut n = Notes::default();
        for (l, t) in items {
            n.set(*l, t);
        }
        n
    }

    fn lines(n: &Notes) -> Vec<(usize, &str)> {
        n.iter().map(|n| (n.line, n.text.as_str())).collect()
    }

    #[test]
    fn set_replace_remove_and_navigate() {
        let mut n = notes(&[(5, "b"), (2, "a")]);
        assert_eq!(lines(&n), [(2, "a"), (5, "b")]);
        n.set(5, "  c ");
        assert_eq!(n.at(5).unwrap().text, "c");
        assert_eq!(n.next_after(2).unwrap().line, 5);
        assert_eq!(n.next_after(5).unwrap().line, 2); // wraps
        assert_eq!(n.prev_before(2).unwrap().line, 5); // wraps
        n.set(5, "");
        assert_eq!(lines(&n), [(2, "a")]);
    }

    #[test]
    fn follow_line_edits() {
        let mut n = notes(&[(2, "a"), (5, "b"), (9, "c")]);
        n.insert_lines(3, 2);
        assert_eq!(lines(&n), [(2, "a"), (7, "b"), (11, "c")]);
        // Deleting a noted line keeps its note on the line that's there now.
        n.remove_lines(6, 7);
        assert_eq!(lines(&n), [(2, "a"), (6, "b"), (9, "c")]);
        // Joining lines 1-2 into one: the note comes along, later ones shift.
        n.replace_lines(1, 2, -1);
        assert_eq!(lines(&n), [(1, "a"), (5, "b"), (8, "c")]);
        // Two notes squeezed onto one line are both kept.
        n.remove_lines(1, 5);
        assert_eq!(lines(&n), [(1, "a / b"), (3, "c")]);
        n.clamp(&Rope::from_str("x\ny\n"));
        assert_eq!(lines(&n), [(1, "a / b / c")]);
    }

    #[test]
    fn file_round_trip() {
        let mut files = BTreeMap::new();
        files.insert(
            "src/a.rs".to_string(),
            vec![Stored {
                line: 362,
                text: "check: this".into(),
                anchor: "let x = 1;".into(),
            }],
        );
        let s = render(&files);
        assert!(s.contains("- src/a.rs:363: check: this\n  > let x = 1;\n"));
        assert_eq!(parse(&s).unwrap(), files);
        assert!(parse("- no line number here").is_err());
        assert!(parse("  > orphan").is_err());
    }

    #[test]
    fn notes_follow_moved_files() {
        let dir = std::env::temp_dir().join(format!("rim-notes-mv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = NoteStore::load(&dir).unwrap();
        let text = Rope::from_str("fn a() {}\n");
        for f in ["src/m/a.rs", "src/mod.rs", "src/m.rs"] {
            store
                .update(&dir.join(f), &notes(&[(0, f)]), &text)
                .unwrap();
        }
        // `src/m` moves; `src/m.rs` and `src/mod.rs` only share the prefix.
        store.moved(&dir.join("src/m"), &dir.join("src/n")).unwrap();
        let keys: Vec<_> = store.files.keys().cloned().collect();
        assert_eq!(keys, ["src/m.rs", "src/mod.rs", "src/n/a.rs"]);
        store.removed(&dir.join("src/m.rs")).unwrap();
        assert_eq!(store.files.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn store_relocates_moved_lines() {
        let dir = std::env::temp_dir().join(format!("rim-notes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("src").join("a.rs");

        let mut store = NoteStore::load(&dir).unwrap();
        let text = Rope::from_str("fn a() {}\nfn b() {}\n");
        store
            .update(&path, &notes(&[(1, "look at b")]), &text)
            .unwrap();
        let written = std::fs::read_to_string(NoteStore::file_for(&dir)).unwrap();
        assert!(written.contains("- src/a.rs:2: look at b\n  > fn b() {}\n"));

        // Lines added above `fn b` outside rim: the note finds it again.
        let store = NoteStore::load(&dir).unwrap();
        let moved = Rope::from_str("// new\n\nfn a() {}\nfn b() {}\n");
        assert_eq!(lines(&store.notes_for(&path, &moved)), [(3, "look at b")]);
        assert_eq!(store.all(), [(path.clone(), 1, "look at b".to_string())]);
        // Outside the project: no notes.
        assert!(
            store
                .notes_for(Path::new("/elsewhere/a.rs"), &moved)
                .is_empty()
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
