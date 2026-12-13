//! Lists of places in files: project search results, LSP references.
//!
//! Shared contract between features: producers build a [`LocationList`] and
//! apply `Action::ShowLocations`; the UI shows the active list (in the
//! bottom panel, in place of problems) and lets you step through it.

use std::path::PathBuf;

use crate::buffer::Position;

/// One place in a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    /// Absolute path.
    pub path: PathBuf,
    /// Zero-based, char column.
    pub pos: Position,
    /// The line's text (trimmed), shown next to the location.
    pub text: String,
    /// What matched, as a char range into `text` (highlighted in the list).
    pub highlight: Option<std::ops::Range<usize>>,
}

impl Location {
    /// A location on `line` (the full line's text): `text` is the trimmed
    /// line and the `len` chars at `pos` are highlighted.
    pub fn on_line(path: PathBuf, pos: Position, line: &str, len: usize) -> Self {
        let line = line.trim_end_matches(['\n', '\r']);
        let leading = line.chars().take_while(|c| c.is_whitespace()).count();
        let text = line.trim().to_string();
        let start = pos.col.saturating_sub(leading);
        let end = (start + len).min(text.chars().count());
        Location {
            path,
            pos,
            text,
            highlight: (len > 0 && start < end).then_some(start..end),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_line_trims_and_shifts_the_highlight() {
        let l = Location::on_line("a.rs".into(), Position::new(3, 8), "    let foo = 1;\n", 3);
        assert_eq!(l.text, "let foo = 1;");
        assert_eq!(l.highlight, Some(4..7));
        let none = Location::on_line("a.rs".into(), Position::new(0, 0), "x", 0);
        assert_eq!(none.highlight, None);
    }
}

/// A titled list of locations, e.g. "references to `parse`" or "search: foo".
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LocationList {
    pub title: String,
    pub items: Vec<Location>,
    /// Index into `items` of the current entry.
    pub selected: usize,
}
