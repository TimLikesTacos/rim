//! Inlay hints: types rust-analyzer infers (`let x: Vec<u8> = ...`), shown
//! inline but not part of the text. A buffer's hints live on the
//! [`Buffer`](crate::Buffer), like folds and notes, and follow its edits
//! until fresh ones arrive.

use crate::buffer::Position;

/// One hint, drawn just before the char at `pos` (or at the line's end).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct InlayHint {
    /// Zero-based, char columns.
    pub pos: Position,
    /// What's drawn, e.g. `: Vec<u8>`, padding included.
    pub label: String,
}

/// The hints of a buffer, and the buffer version they were computed for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inlays {
    hints: Vec<InlayHint>,
    version: Option<u64>,
}

impl Inlays {
    /// Hints computed for buffer version `version`.
    pub fn new(mut hints: Vec<InlayHint>, version: u64) -> Self {
        hints.sort_by_key(|h| h.pos);
        Self {
            hints,
            version: Some(version),
        }
    }

    /// The buffer version these were computed for (`None`: never). Hints
    /// from an older version have been moved along with the edits since.
    pub fn version(&self) -> Option<u64> {
        self.version
    }

    /// The hints on `line`, by column.
    pub fn on_line(&self, line: usize) -> &[InlayHint] {
        let start = self.hints.partition_point(|h| h.pos.line < line);
        let len = self.hints[start..].partition_point(|h| h.pos.line == line);
        &self.hints[start..start + len]
    }

    pub fn is_empty(&self) -> bool {
        self.hints.is_empty()
    }

    /// `n` chars were inserted at `pos` (on one line): later hints on the
    /// line move right with the text.
    pub(crate) fn insert_chars(&mut self, pos: Position, n: usize) {
        for h in &mut self.hints {
            if h.pos.line == pos.line && h.pos.col >= pos.col {
                h.pos.col += n;
            }
        }
    }

    /// Chars `start..end` of one line were deleted: hints inside go, later
    /// ones move left.
    pub(crate) fn delete_chars(&mut self, line: usize, start: usize, end: usize) {
        self.hints
            .retain(|h| !(h.pos.line == line && h.pos.col > start && h.pos.col < end));
        for h in &mut self.hints {
            if h.pos.line == line && h.pos.col >= end {
                h.pos.col -= end - start;
            } else if h.pos.line == line && h.pos.col > start {
                h.pos.col = start;
            }
        }
    }

    /// `n` whole lines were inserted before line `at`.
    pub(crate) fn insert_lines(&mut self, at: usize, n: usize) {
        for h in &mut self.hints {
            if h.pos.line >= at {
                h.pos.line += n;
            }
        }
    }

    /// Old lines `first..=last` became `last - first + 1 + delta` lines: hints
    /// on them are dropped (they'd be in the wrong place), later ones move.
    pub(crate) fn replace_lines(&mut self, first: usize, last: usize, delta: isize) {
        self.hints
            .retain(|h| h.pos.line < first || h.pos.line > last);
        for h in &mut self.hints {
            if h.pos.line > last {
                h.pos.line = h.pos.line.saturating_add_signed(delta);
            }
        }
    }

    /// Whole lines `first..=last` were deleted.
    pub(crate) fn remove_lines(&mut self, first: usize, last: usize) {
        self.replace_lines(first, last, -((last - first + 1) as isize));
    }

    /// The server's hints may have changed: keep showing these, but ask again.
    pub(crate) fn mark_stale(&mut self) {
        self.version = None;
    }

    /// The text changed in an unknown way (undo / redo): drop everything
    /// until fresh hints arrive.
    pub(crate) fn clear(&mut self) {
        self.hints.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hint(line: usize, col: usize) -> InlayHint {
        InlayHint {
            pos: Position::new(line, col),
            label: ": T".into(),
        }
    }

    fn positions(i: &Inlays) -> Vec<(usize, usize)> {
        i.hints.iter().map(|h| (h.pos.line, h.pos.col)).collect()
    }

    #[test]
    fn hints_follow_edits() {
        let mut i = Inlays::new(vec![hint(3, 9), hint(1, 5), hint(1, 9)], 7);
        assert_eq!(i.on_line(1).len(), 2);
        // Typing at the hint's column (extending the name) pushes it right.
        i.insert_chars(Position::new(1, 5), 2);
        assert_eq!(positions(&i), [(1, 7), (1, 11), (3, 9)]);
        i.delete_chars(1, 0, 3);
        assert_eq!(positions(&i), [(1, 4), (1, 8), (3, 9)]);
        i.insert_lines(2, 2);
        assert_eq!(positions(&i), [(1, 4), (1, 8), (5, 9)]);
        i.remove_lines(0, 1);
        assert_eq!(positions(&i), [(3, 9)]);
        assert_eq!(i.version(), Some(7));
    }
}
