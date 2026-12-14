//! Completion: the list of suggestions shown while typing in insert mode.
//! The language server sends candidates once; they're filtered here as you
//! keep typing (fuzzy, prefix matches first), so it feels instant.

use crate::buffer::Position;
use crate::textedit::TextEdit;

/// One suggestion.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CompletionItem {
    /// Shown in the list.
    pub label: String,
    /// Short kind: `fn`, `method`, `field`, `struct`, `mod`, ...
    pub kind: &'static str,
    /// Type or signature, shown dimmed after the label.
    pub detail: Option<String>,
    /// Matched against what's typed.
    pub filter: String,
    /// The server's order among equally good matches.
    pub sort: String,
    /// The text that replaces the typed word.
    pub insert: String,
    /// Other edits, e.g. a `use` line for an auto-import (positions as when
    /// the list was asked for).
    pub extra_edits: Vec<TextEdit>,
    /// Opaque, for the server: set when the item's other edits (an
    /// auto-import) must be asked for once it's picked.
    pub resolve: Option<String>,
}

/// The open completion list.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Completion {
    /// Where the word being completed starts (same line as the cursor).
    pub start: Position,
    pub items: Vec<CompletionItem>,
    /// The server has more than it sent: ask again as typing goes on.
    pub incomplete: bool,
    /// Indices into `items` matching what's typed, best first.
    pub shown: Vec<usize>,
    /// Index into `shown`.
    pub selected: usize,
}

impl Completion {
    pub fn new(start: Position, items: Vec<CompletionItem>, incomplete: bool) -> Self {
        Self {
            start,
            items,
            incomplete,
            shown: Vec::new(),
            selected: 0,
        }
    }

    /// Re-filter for `typed` (the text from `start` to the cursor). The
    /// selection stays on the same item if it still matches.
    pub fn filter(&mut self, typed: &str) {
        let keep = self.selected_item().map(|i| i.label.clone());
        let mut scored: Vec<(u8, &str, usize, usize)> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| {
                let rank = rank(&item.filter, typed)?;
                Some((rank, item.sort.as_str(), item.label.len(), i))
            })
            .collect();
        scored.sort();
        self.shown = scored.into_iter().map(|(.., i)| i).collect();
        self.selected = keep
            .and_then(|l| self.shown.iter().position(|&i| self.items[i].label == l))
            .unwrap_or(0);
    }

    pub fn selected_item(&self) -> Option<&CompletionItem> {
        self.shown.get(self.selected).map(|&i| &self.items[i])
    }

    /// Move the selection, wrapping around.
    pub fn move_by(&mut self, delta: isize) {
        let n = self.shown.len();
        if n > 0 {
            self.selected = (self.selected as isize + delta).rem_euclid(n as isize) as usize;
        }
    }
}

/// How well `candidate` matches `typed` (lower is better), or `None`:
/// exact-case prefix, any-case prefix, then the typed chars in order
/// anywhere (any case).
fn rank(candidate: &str, typed: &str) -> Option<u8> {
    if candidate.starts_with(typed) {
        return Some(0);
    }
    let lower = candidate.to_lowercase();
    let typed_lower = typed.to_lowercase();
    if lower.starts_with(&typed_lower) {
        return Some(1);
    }
    let mut rest = lower.chars();
    typed_lower
        .chars()
        .all(|t| rest.any(|c| c == t))
        .then_some(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(label: &str, sort: &str) -> CompletionItem {
        CompletionItem {
            label: label.into(),
            kind: "fn",
            detail: None,
            filter: label.into(),
            sort: sort.into(),
            insert: label.into(),
            extra_edits: Vec::new(),
            resolve: None,
        }
    }

    fn labels(c: &Completion) -> Vec<&str> {
        c.shown.iter().map(|&i| c.items[i].label.as_str()).collect()
    }

    #[test]
    fn filters_prefix_first_then_fuzzy() {
        let items = vec![
            item("to_string", "2"),
            item("trim", "1"),
            item("Trim", "0"),
            item("as_str", "0"),
        ];
        let mut c = Completion::new(Position::new(0, 0), items, false);
        c.filter("tr");
        assert_eq!(labels(&c), ["trim", "Trim", "as_str", "to_string"]);
        c.move_by(1);
        assert_eq!(c.selected_item().unwrap().label, "Trim");
        // Still matching: the selection stays on it.
        c.filter("tri");
        assert_eq!(c.selected_item().unwrap().label, "Trim");
        c.move_by(-3); // wraps all the way round
        assert_eq!(c.selected_item().unwrap().label, "Trim");
        c.filter("xyz");
        assert!(c.selected_item().is_none());
        c.filter("");
        assert_eq!(c.shown.len(), 4);
    }
}
