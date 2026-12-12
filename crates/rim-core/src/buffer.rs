use std::fs::File;
use std::io::{self, BufReader, BufWriter};
use std::path::{Path, PathBuf};

use ropey::Rope;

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
#[derive(Debug, Clone)]
pub struct Buffer {
    text: Rope,
    path: Option<PathBuf>,
    dirty: bool,
    /// Bumped on every edit. Consumers (highlighter, etc.) cache on this.
    version: u64,
}

impl Buffer {
    pub fn empty() -> Self {
        Self {
            text: Rope::new(),
            path: None,
            dirty: false,
            version: 0,
        }
    }

    pub fn from_text(s: &str) -> Self {
        Self {
            text: Rope::from_str(s),
            path: None,
            dirty: false,
            version: 0,
        }
    }

    /// Open a file. A path that doesn't exist yet gives an empty buffer bound
    /// to that path (like `nvim newfile.rs`).
    pub fn open(path: &Path) -> io::Result<Self> {
        let text = match File::open(path) {
            Ok(f) => Rope::from_reader(BufReader::new(f))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Rope::new(),
            Err(e) => return Err(e),
        };
        Ok(Self {
            text,
            path: Some(absolute(path)),
            dirty: false,
            version: 0,
        })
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
        let f = File::create(path)?;
        self.text.write_to(BufWriter::new(f))?;
        self.dirty = false;
        Ok(())
    }

    pub fn text(&self) -> &Rope {
        &self.text
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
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

    pub fn char_at(&self, pos: Position) -> Option<char> {
        if pos.line >= self.line_count() || pos.col >= self.line_len(pos.line) {
            return None;
        }
        Some(self.text.char(self.pos_to_char(pos)))
    }

    pub fn insert(&mut self, pos: Position, s: &str) {
        let idx = self.pos_to_char(pos);
        self.text.insert(idx, s);
        self.touch();
    }

    /// Delete the half-open char range [start, end).
    pub fn delete(&mut self, start: Position, end: Position) {
        let a = self.pos_to_char(start);
        let b = self.pos_to_char(end);
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        if a < b {
            self.text.remove(a..b);
            self.touch();
        }
    }

    /// Delete whole line `line` including its line ending.
    pub fn delete_line(&mut self, line: usize) {
        if line >= self.line_count() {
            return;
        }
        let (start, end) = if line + 1 < self.line_count() {
            (
                self.text.line_to_char(line),
                self.text.line_to_char(line + 1),
            )
        } else {
            // Last line: also eat the newline before it so no blank line is left.
            let s = self.text.line_to_char(line);
            (
                s.saturating_sub(usize::from(line > 0)),
                self.text.len_chars(),
            )
        };
        if start < end {
            self.text.remove(start..end);
            self.touch();
        }
    }

    fn touch(&mut self) {
        self.dirty = true;
        self.version += 1;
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
    fn delete_lines() {
        let mut b = Buffer::from_text("a\nb\nc");
        b.delete_line(1);
        assert_eq!(b.text().to_string(), "a\nc");
        b.delete_line(1);
        assert_eq!(b.text().to_string(), "a");
        b.delete_line(0);
        assert_eq!(b.text().to_string(), "");
    }
}
