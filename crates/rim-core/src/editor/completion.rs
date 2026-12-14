//! The completion list while typing: kept in step with the text, and
//! accepted with Tab.

use super::Editor;
use crate::buffer::Position;
use crate::completion::{Completion, CompletionItem};
use crate::mode::Mode;
use crate::textedit::TextEdit;

impl Editor {
    /// The identifier being typed: where it starts on the cursor line, and
    /// the text up to the cursor.
    pub fn word_before_cursor(&self) -> (Position, String) {
        let line: Vec<char> = self.buffer.line_string(self.cursor.line).chars().collect();
        let col = self.cursor.col.min(line.len());
        let start = line[..col]
            .iter()
            .rposition(|c| !(c.is_alphanumeric() || *c == '_'))
            .map_or(0, |i| i + 1);
        (
            Position::new(self.cursor.line, start),
            line[start..col].iter().collect(),
        )
    }

    /// Candidates arrived (for a word starting at `start`): show those
    /// matching what's typed now, unless typing has moved on elsewhere.
    pub fn show_completions(
        &mut self,
        start: Position,
        items: Vec<CompletionItem>,
        incomplete: bool,
    ) {
        if self.mode != Mode::Insert
            || start.line != self.cursor.line
            || start.col > self.cursor.col
        {
            return;
        }
        self.completion = Some(Completion::new(start, items, incomplete));
        self.refilter_completion();
    }

    /// After an edit or a move: filter for what's typed now, or close the
    /// list if the cursor left the word.
    pub(super) fn refilter_completion(&mut self) {
        let Some(c) = &self.completion else {
            return;
        };
        let start = c.start;
        let (word_start, _) = self.word_before_cursor();
        let gone = self.mode != Mode::Insert
            || self.cursor.line != start.line
            || self.cursor.col < start.col
            // Typed past the word (a space, `(`, ...).
            || word_start.col > start.col;
        if gone {
            self.completion = None;
            return;
        }
        let line = self.buffer.line_string(start.line);
        let typed: String = line
            .chars()
            .skip(start.col)
            .take(self.cursor.col - start.col)
            .collect();
        let c = self.completion.as_mut().expect("checked above");
        c.filter(&typed);
        if c.shown.is_empty() && !c.incomplete {
            self.completion = None;
        }
    }

    /// Tab: replace the typed word with the selected item (and apply its
    /// other edits, like an auto-import).
    pub(super) fn accept_completion(&mut self) {
        let Some(c) = self.completion.take() else {
            return;
        };
        self.completion_quiet = Some(self.buffer.version());
        let Some(item) = c.selected_item().cloned() else {
            return;
        };
        let main = TextEdit {
            start: c.start,
            end: self.cursor,
            new_text: item.insert.clone(),
        };
        // Where the cursor ends up, as a char offset: after the inserted
        // text, shifted by whatever the other edits add in front of it.
        let start_idx = self.buffer.pos_to_char(c.start);
        let shift: isize = item
            .extra_edits
            .iter()
            .filter(|e| e.start < c.start)
            .map(|e| {
                let removed = self.buffer.pos_to_char(e.end) as isize
                    - self.buffer.pos_to_char(e.start) as isize;
                e.new_text.chars().count() as isize - removed
            })
            .sum();
        let has_extra = !item.extra_edits.is_empty();
        let mut edits = item.extra_edits;
        // Edits overlapping the typed word would clash with it.
        edits.retain(|e| e.end <= c.start || e.start >= self.cursor);
        edits.push(main);
        crate::textedit::apply(&mut self.buffer, &edits);
        let end = start_idx.saturating_add_signed(shift) + item.insert.chars().count();
        self.cursor = self.buffer.char_to_pos(end);
        self.desired_col = self.cursor.col;
        self.completion_quiet = Some(self.buffer.version());
        if !has_extra {
            self.completion_resolve = item.resolve;
        }
    }

    /// Edits that came with a picked suggestion after the fact (its
    /// auto-import): apply them, keeping the cursor on the same text.
    pub(super) fn apply_completion_edits(&mut self, edits: &[TextEdit]) {
        let cursor = self.buffer.pos_to_char(self.cursor);
        let shift: isize = edits
            .iter()
            .filter(|e| e.end <= self.cursor)
            .map(|e| {
                let removed = self.buffer.pos_to_char(e.end) as isize
                    - self.buffer.pos_to_char(e.start) as isize;
                e.new_text.chars().count() as isize - removed
            })
            .sum();
        crate::textedit::apply(&mut self.buffer, edits);
        self.cursor = self.buffer.char_to_pos(cursor.saturating_add_signed(shift));
        self.desired_col = self.cursor.col;
        self.completion_quiet = Some(self.buffer.version());
    }

    /// Esc (first press): close the list, stay in insert mode. It stays
    /// closed until the text changes.
    pub(super) fn close_completion(&mut self) {
        self.completion = None;
        self.completion_quiet = Some(self.buffer.version());
    }
}
