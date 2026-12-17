use std::fs::File;
use std::io::{self, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

use ropey::Rope;

use crate::fold::Folds;
use crate::inlay::{InlayHint, Inlays};
use crate::note::Notes;

/// Zero-based line and *char* column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Hash)]
pub struct Position {
    pub line: usize,
    pub col: usize,
}

impl Position {
    pub const fn new(line: usize, col: usize) -> Self {
        Self { line, col }
    }
}

/// A text buffer backed by a rope.
///
/// Like vim, the file's final line ending terminates the last line rather
/// than starting a new empty one: it is stripped on load and written back on
/// save, so `"a\nb\n"` is the two lines `a` and `b`. Non-empty files are
/// always saved with a final line ending (rustfmt wants one anyway).
#[derive(Debug, Clone)]
pub struct Buffer {
    /// The text without the file's final line ending.
    text: Rope,
    /// Line ending for new lines and the end of the file: `"\n"` or `"\r\n"`.
    eol: &'static str,
    path: Option<PathBuf>,
    dirty: bool,
    /// Changes on every edit, and is unique across all buffers, so consumers
    /// (highlighter, undo) can cache on it even when switching files.
    version: u64,
    /// Closed folds; they follow edits (see [`Folds`]).
    folds: Folds,
    /// Notes on lines; they follow edits too (see [`Notes`]).
    notes: Notes,
    /// Inlay hints (inferred types); they follow edits until refreshed.
    inlays: Inlays,
}

impl Buffer {
    fn from_rope(mut text: Rope, path: Option<PathBuf>) -> Self {
        let eol = detect_eol(&text);
        let n = text.len_chars();
        if n > 0 && text.char(n - 1) == '\n' {
            let cr = n > 1 && text.char(n - 2) == '\r';
            text.remove(n - 1 - usize::from(cr)..n);
        }
        Self {
            text,
            eol,
            path,
            dirty: false,
            version: next_version(),
            folds: Folds::default(),
            notes: Notes::default(),
            inlays: Inlays::default(),
        }
    }

    pub fn empty() -> Self {
        Self::from_rope(Rope::new(), None)
    }

    pub fn from_text(s: &str) -> Self {
        Self::from_rope(Rope::from_str(s), None)
    }

    /// Open a file. A path that doesn't exist yet gives an empty buffer bound
    /// to that path (like `nvim newfile.rs`).
    pub fn open(path: &Path) -> io::Result<Self> {
        let text = match File::open(path) {
            Ok(f) => Rope::from_reader(BufReader::new(f))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Rope::new(),
            Err(e) => return Err(e),
        };
        Ok(Self::from_rope(text, Some(absolute(path))))
    }

    pub fn save(&mut self) -> io::Result<()> {
        let path = self
            .path
            .clone()
            .ok_or_else(|| io::Error::other("no file name"))?;
        self.write_to(&path)
    }

    pub fn save_as(&mut self, path: &Path) -> io::Result<()> {
        self.write_to(path)?;
        self.path = Some(absolute(path));
        Ok(())
    }

    fn write_to(&mut self, path: &Path) -> io::Result<()> {
        let mut w = BufWriter::new(File::create(path)?);
        self.text.write_to(&mut w)?;
        if self.text.len_chars() > 0 {
            w.write_all(self.eol.as_bytes())?;
        }
        w.flush()?;
        self.dirty = false;
        Ok(())
    }

    /// The text, without the file's final line ending (see [`Buffer`]).
    pub fn text(&self) -> &Rope {
        &self.text
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// The file moved (or, with `None`, was deleted): the text stays as is.
    pub fn set_path(&mut self, path: Option<PathBuf>) {
        self.path = path.map(|p| absolute(&p));
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    /// Number of lines. Always >= 1.
    pub fn line_count(&self) -> usize {
        self.text.len_lines()
    }

    /// The line ending new lines should use: `"\r\n"` if the file's first
    /// line ending is CRLF, else `"\n"`.
    pub fn line_ending(&self) -> &'static str {
        self.eol
    }

    /// Number of chars in `line`'s line ending (0, 1 or 2).
    fn ending_len(&self, line: usize) -> usize {
        self.text.line(line).len_chars() - self.line_len(line)
    }

    /// Length of a line in chars, excluding the line ending.
    pub fn line_len(&self, line: usize) -> usize {
        if line >= self.text.len_lines() {
            return 0;
        }
        let l = self.text.line(line);
        let mut n = l.len_chars();
        if n > 0 && l.char(n - 1) == '\n' {
            n -= 1;
            if n > 0 && l.char(n - 1) == '\r' {
                n -= 1;
            }
        }
        n
    }

    /// The line's text without the line ending.
    pub fn line_string(&self, line: usize) -> String {
        if line >= self.text.len_lines() {
            return String::new();
        }
        self.text
            .line(line)
            .chars()
            .take(self.line_len(line))
            .collect()
    }

    /// Clamp a position into the buffer (col may sit one past the last char).
    pub fn clamp(&self, pos: Position) -> Position {
        let line = pos.line.min(self.line_count() - 1);
        Position::new(line, pos.col.min(self.line_len(line)))
    }

    pub fn pos_to_char(&self, pos: Position) -> usize {
        let pos = self.clamp(pos);
        self.text.line_to_char(pos.line) + pos.col
    }

    pub fn char_to_pos(&self, idx: usize) -> Position {
        let idx = idx.min(self.text.len_chars());
        let line = self.text.char_to_line(idx);
        Position::new(line, idx - self.text.line_to_char(line))
    }

    /// The text in the half-open range [start, end), line endings included.
    pub fn slice_string(&self, start: Position, end: Position) -> String {
        let a = self.pos_to_char(start);
        let b = self.pos_to_char(end);
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        self.text.slice(a..b).to_string()
    }

    pub fn char_at(&self, pos: Position) -> Option<char> {
        if pos.line >= self.line_count() || pos.col >= self.line_len(pos.line) {
            return None;
        }
        Some(self.text.char(self.pos_to_char(pos)))
    }

    pub fn insert(&mut self, pos: Position, s: &str) {
        let pos = self.clamp(pos);
        let idx = self.pos_to_char(pos);
        let before = self.line_count();
        let at_line_end = pos.col == self.line_len(pos.line);
        self.text.insert(idx, s);
        let added = self.line_count() - before;
        let breaks = |c: Option<char>| matches!(c, Some('\n' | '\r'));
        if added == 0 {
            self.folds.edit_line(pos.line);
            self.inlays.insert_chars(pos, s.chars().count());
        } else if pos.col == 0 && breaks(s.chars().last()) {
            // Whole lines in front of this one.
            self.folds.insert_lines(pos.line, added);
            self.notes.insert_lines(pos.line, added);
            self.inlays.insert_lines(pos.line, added);
        } else if at_line_end && breaks(s.chars().next()) {
            // Whole lines after this one.
            self.folds.insert_lines(pos.line + 1, added);
            self.notes.insert_lines(pos.line + 1, added);
            self.inlays.insert_lines(pos.line + 1, added);
        } else {
            self.folds.replace_lines(pos.line, pos.line, added as isize);
            self.notes.replace_lines(pos.line, pos.line, added as isize);
            self.inlays
                .replace_lines(pos.line, pos.line, added as isize);
        }
        self.touch();
    }

    /// Delete the half-open char range [start, end).
    pub fn delete(&mut self, start: Position, end: Position) {
        let a = self.pos_to_char(start);
        let b = self.pos_to_char(end);
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        if a < b {
            let (start, end) = (self.char_to_pos(a), self.char_to_pos(b));
            self.text.remove(a..b);
            if start.line == end.line {
                self.folds.edit_line(start.line);
                self.inlays.delete_chars(start.line, start.col, end.col);
            } else if start.col == 0 && end.col == 0 {
                self.folds.remove_lines(start.line, end.line - 1);
                self.notes.remove_lines(start.line, end.line - 1);
                self.inlays.remove_lines(start.line, end.line - 1);
            } else {
                let delta = start.line as isize - end.line as isize;
                self.folds.replace_lines(start.line, end.line, delta);
                self.notes.replace_lines(start.line, end.line, delta);
                self.inlays.replace_lines(start.line, end.line, delta);
            }
            self.touch();
        }
    }

    /// Delete whole line `line` including its line ending.
    pub fn delete_line(&mut self, line: usize) {
        self.delete_lines(line, line);
    }

    /// Delete lines `first..=last` including their line endings. Deleting the
    /// last line also removes the line ending before it, so no blank line is
    /// left behind.
    pub fn delete_lines(&mut self, first: usize, last: usize) {
        let count = self.line_count();
        if first >= count || first > last {
            return;
        }
        let last = last.min(count - 1);
        let start = self.text.line_to_char(first);
        let (start, end) = if last + 1 < count {
            (start, self.text.line_to_char(last + 1))
        } else if first > 0 {
            (start - self.ending_len(first - 1), self.text.len_chars())
        } else {
            (start, self.text.len_chars())
        };
        if start < end {
            self.text.remove(start..end);
            self.folds.remove_lines(first, last);
            self.notes.remove_lines(first, last);
            self.inlays.remove_lines(first, last);
            self.touch();
        }
    }

    /// Replace the whole text (used by undo/redo). Counts as an edit.
    pub(crate) fn restore(&mut self, text: Rope) {
        self.notes.retarget(&self.text, &text);
        self.inlays.clear();
        self.text = text;
        self.touch();
    }

    fn touch(&mut self) {
        self.dirty = true;
        self.version = next_version();
        self.folds.validate(&self.text);
    }

    /// The bracket at `pos` and its match, if `pos` is on a bracket in
    /// code (not in a string or comment). With `or_before`, a bracket just
    /// before `pos` counts too (in insert mode, right after typing it).
    pub fn bracket_match(&self, pos: Position, or_before: bool) -> Option<(Position, Position)> {
        let is_bracket = |p: Position| self.char_at(p).is_some_and(|c| "{}()[]".contains(c));
        let at = if is_bracket(pos) {
            pos
        } else if or_before && pos.col > 0 && is_bracket(Position::new(pos.line, pos.col - 1)) {
            Position::new(pos.line, pos.col - 1)
        } else {
            return None;
        };
        let idx = self.pos_to_char(at);
        let (open, close) = crate::fold::bracket_pairs(&self.text)
            .into_iter()
            .find(|&(o, c)| o == idx || c == idx)?;
        let other = if open == idx { close } else { open };
        Some((at, self.char_to_pos(other)))
    }

    /// Inlay hints (see [`Inlays`]).
    pub fn inlays(&self) -> &Inlays {
        &self.inlays
    }

    /// Fresh hints, computed for buffer version `version`. Ignored if the
    /// text changed since (the old ones keep following edits meanwhile).
    pub fn set_inlays(&mut self, hints: Vec<InlayHint>, version: u64) {
        if version == self.version {
            self.inlays = Inlays::new(hints, version);
        }
    }

    /// Ask for fresh hints even though the text didn't change.
    pub fn invalidate_inlays(&mut self) {
        self.inlays.mark_stale();
    }

    /// Closed folds.
    pub fn folds(&self) -> &Folds {
        &self.folds
    }

    pub fn folds_mut(&mut self) -> &mut Folds {
        &mut self.folds
    }

    /// Notes on lines.
    pub fn notes(&self) -> &Notes {
        &self.notes
    }

    pub fn notes_mut(&mut self) -> &mut Notes {
        &mut self.notes
    }
}

fn next_version() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// `"\r\n"` if the first line ending is CRLF, else `"\n"`.
fn detect_eol(text: &Rope) -> &'static str {
    let first = text.line(0);
    let n = first.len_chars();
    if n >= 2 && first.char(n - 1) == '\n' && first.char(n - 2) == '\r' {
        "\r\n"
    } else {
        "\n"
    }
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_len_strips_endings() {
        let b = Buffer::from_text("ab\r\ncd\nef");
        assert_eq!(b.line_len(0), 2);
        assert_eq!(b.line_len(1), 2);
        assert_eq!(b.line_len(2), 2);
    }

    #[test]
    fn insert_and_delete() {
        let mut b = Buffer::from_text("hello\nworld");
        b.insert(Position::new(1, 0), "big ");
        assert_eq!(b.line_string(1), "big world");
        b.delete(Position::new(0, 0), Position::new(0, 5));
        assert_eq!(b.line_string(0), "");
        assert!(b.is_dirty());
    }

    #[test]
    fn bracket_matching_skips_strings() {
        let b = Buffer::from_text("fn f(a: &str) {\n    g(\")\", [1]);\n}");
        let p = Position::new;
        assert_eq!(b.bracket_match(p(0, 14), false), Some((p(0, 14), p(2, 0))));
        assert_eq!(b.bracket_match(p(2, 0), false), Some((p(2, 0), p(0, 14))));
        // `)` inside the string is skipped: `g(` matches the real `)`.
        assert_eq!(b.bracket_match(p(1, 5), false), Some((p(1, 5), p(1, 14))));
        assert_eq!(b.bracket_match(p(1, 7), false), None);
        // Right after a bracket, in insert mode.
        assert_eq!(b.bracket_match(p(0, 13), false), None);
        assert_eq!(b.bracket_match(p(0, 13), true), Some((p(0, 12), p(0, 4))));
    }

    #[test]
    fn delete_lines() {
        let mut b = Buffer::from_text("a\nb\nc");
        b.delete_line(1);
        assert_eq!(b.text().to_string(), "a\nc");
        b.delete_line(1);
        assert_eq!(b.text().to_string(), "a");
        b.delete_line(0);
        assert_eq!(b.text().to_string(), "");
    }

    #[test]
    fn delete_last_line_crlf() {
        let mut b = Buffer::from_text("a\r\nb\r\nc");
        b.delete_line(2);
        assert_eq!(b.text().to_string(), "a\r\nb");
        let mut b = Buffer::from_text("a\r\nb\r\n");
        b.delete_line(1);
        assert_eq!(b.text().to_string(), "a");
    }

    #[test]
    fn delete_line_range() {
        let mut b = Buffer::from_text("a\nb\nc\nd");
        b.delete_lines(1, 2);
        assert_eq!(b.text().to_string(), "a\nd");
        b.delete_lines(0, 5);
        assert_eq!(b.text().to_string(), "");
        assert_eq!(b.line_count(), 1);
    }

    #[test]
    fn trailing_newline_is_not_a_line() {
        let b = Buffer::from_text("a\nb\n");
        assert_eq!(b.line_count(), 2);
        assert_eq!(b.text().to_string(), "a\nb");
        assert_eq!(
            b.slice_string(Position::new(0, 1), Position::new(1, 1)),
            "\nb"
        );
        assert_eq!(Buffer::from_text("\n").line_count(), 1);
        assert_eq!(Buffer::from_text("").line_count(), 1);
        assert_eq!(Buffer::from_text("a\n\n").line_count(), 2);
        assert_eq!(Buffer::from_text("a\r\n").text().to_string(), "a");
    }

    #[test]
    fn detects_line_ending() {
        assert_eq!(Buffer::from_text("a\r\nb").line_ending(), "\r\n");
        assert_eq!(Buffer::from_text("a\r\n").line_ending(), "\r\n");
        assert_eq!(Buffer::from_text("a\nb").line_ending(), "\n");
        assert_eq!(Buffer::from_text("").line_ending(), "\n");
    }

    #[test]
    fn save_round_trips_final_newline() {
        let path = std::env::temp_dir().join(format!("rim_core_eol_{}.rs", std::process::id()));
        for (input, saved) in [
            ("a\nb\n", "a\nb\n"),
            ("a\nb", "a\nb\n"),
            ("a\r\nb\r\n", "a\r\nb\r\n"),
            ("", ""),
        ] {
            let mut b = Buffer::from_text(input);
            b.save_as(&path).unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);
            assert!(!b.is_dirty());
            let reopened = Buffer::open(&path).unwrap();
            assert_eq!(reopened.text(), b.text());
        }
        std::fs::remove_file(&path).unwrap();
    }
}
