//! Applying formatter output (rustfmt runs in the app; core can't spawn
//! processes). Only the changed lines are replaced, as one undo step.

use std::path::Path;

use super::{Editor, Snapshot};
use crate::buffer::Buffer;

impl Editor {
    /// Every open buffer: the active one first, then the background ones.
    pub fn buffers(&self) -> impl Iterator<Item = &Buffer> {
        std::iter::once(&self.buffer).chain(self.hidden.iter().map(|d| &d.buffer))
    }

    /// `Action::Formatted`: replace the open file at `path` with `text`
    /// (whole-file content, final line ending included). A no-op if nothing
    /// changed; otherwise one undo step, and the cursor stays on its line.
    pub(super) fn apply_formatted(&mut self, path: &Path, text: &str) {
        let text = text
            .strip_suffix("\r\n")
            .or_else(|| text.strip_suffix('\n'))
            .unwrap_or(text);
        if self.buffer.path() == Some(path) {
            // `apply` takes care of the undo step for the active buffer.
            if replace_changed_lines(&mut self.buffer, text) {
                self.clamp_cursor();
            }
        } else if let Some(d) = self
            .hidden
            .iter_mut()
            .find(|d| d.buffer.path() == Some(path))
        {
            let before = Snapshot {
                text: d.buffer.text().clone(),
                cursor: d.cursor,
                version: d.buffer.version(),
            };
            if replace_changed_lines(&mut d.buffer, text) {
                d.undo_stack.push(before);
                d.redo_stack.clear();
                d.cursor = d.buffer.clamp(d.cursor);
            }
        }
    }
}

/// Make `buffer`'s text `new`, touching only the lines between the common
/// first and last lines. Returns whether anything changed.
fn replace_changed_lines(buffer: &mut Buffer, new: &str) -> bool {
    let old = buffer.text().to_string();
    if old == new {
        return false;
    }
    let old_lines: Vec<&str> = old.split_inclusive('\n').collect();
    let new_lines: Vec<&str> = new.split_inclusive('\n').collect();
    let prefix = old_lines
        .iter()
        .zip(&new_lines)
        .take_while(|(a, b)| a == b)
        .count();
    let max_suffix = old_lines.len().min(new_lines.len()) - prefix;
    let suffix = old_lines
        .iter()
        .rev()
        .zip(new_lines.iter().rev())
        .take(max_suffix)
        .take_while(|(a, b)| a == b)
        .count();
    let chars = |lines: &[&str]| lines.iter().map(|l| l.chars().count()).sum::<usize>();
    let start = chars(&old_lines[..prefix]);
    let end = chars(&old_lines[..old_lines.len() - suffix]);
    let insert = new_lines[prefix..new_lines.len() - suffix].concat();
    let (start, end) = (buffer.char_to_pos(start), buffer.char_to_pos(end));
    buffer.delete(start, end);
    buffer.insert(start, &insert);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Action, Config, Position};

    #[test]
    fn replaces_only_changed_lines() {
        let cases = [
            ("a\nb\nc", "a\nB\nc"),
            ("a\nb\nc", "a\nc"),
            ("a\nc", "a\nb\nb2\nc"),
            ("x", "y"),
            ("a\nb", "a\nb;"),
            ("", "fn x() {}"),
            ("a\r\nb\r\n}", "a\r\nb2\r\n}"),
            ("same\nsame\nsame", "same\nsame"),
        ];
        for (old, new) in cases {
            let mut b = Buffer::from_text(old);
            assert!(replace_changed_lines(&mut b, new));
            assert_eq!(b.text().to_string(), new, "{old:?} -> {new:?}");
        }
        let mut b = Buffer::from_text("same");
        let v = b.version();
        assert!(!replace_changed_lines(&mut b, "same"));
        assert_eq!(b.version(), v);
    }

    fn temp_file(name: &str, text: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("rim-core-fmt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn formatted_is_one_undo_step_and_keeps_cursor_line() {
        let path = temp_file("active.rs", "fn main(){\nlet x=1;\nlet y=2;}\n");
        let mut e = Editor::new(Buffer::open(&path).unwrap(), Config::default());
        e.cursor = Position::new(2, 6);
        e.apply(Action::Formatted {
            path: path.clone(),
            text: "fn main() {\n    let x = 1;\n    let y = 2;\n}\n".into(),
        });
        assert_eq!(
            e.buffer.text().to_string(),
            "fn main() {\n    let x = 1;\n    let y = 2;\n}"
        );
        assert_eq!(e.cursor, Position::new(2, 6));
        assert!(e.buffer.is_dirty());
        e.apply(Action::Undo);
        assert_eq!(
            e.buffer.text().to_string(),
            "fn main(){\nlet x=1;\nlet y=2;}"
        );
        e.apply(Action::Undo);
        assert_eq!(e.message.as_ref().unwrap().text, "already at oldest change");

        // Already formatted: no undo step at all.
        let mut e = Editor::new(Buffer::open(&path).unwrap(), Config::default());
        e.apply(Action::Formatted {
            path: path.clone(),
            text: "fn main(){\nlet x=1;\nlet y=2;}\n".into(),
        });
        assert!(!e.buffer.is_dirty());
        e.apply(Action::Undo);
        assert_eq!(e.message.as_ref().unwrap().text, "already at oldest change");
    }

    #[test]
    fn formats_background_documents() {
        let a = temp_file("bg_a.rs", "fn a(){}\n");
        let b = temp_file("bg_b.rs", "fn b() {}\n");
        let mut e = Editor::new(Buffer::open(&a).unwrap(), Config::default());
        e.apply(Action::OpenFile(b.clone()));
        e.apply(Action::Formatted {
            path: a.clone(),
            text: "fn a() {}\n".into(),
        });
        assert_eq!(e.buffer.text().to_string(), "fn b() {}");
        let bg = e.buffers().find(|x| x.path() == Some(&a)).unwrap();
        assert_eq!(bg.text().to_string(), "fn a() {}");
        e.apply(Action::OpenFile(a));
        e.apply(Action::Undo);
        assert_eq!(e.buffer.text().to_string(), "fn a(){}");
    }
}
