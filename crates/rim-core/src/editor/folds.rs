//! Folding (`za` `zc` `zo` `zM` `zR`) and spelling navigation (`]s` `[s`).
//! The folds themselves live on the buffer (`crate::fold`).

use super::Editor;
use crate::buffer::Position;
use crate::fold::{self, Fold};

impl Editor {
    pub(super) fn fold_toggle(&mut self) {
        if self.buffer.folds().at(self.cursor.line).is_some() {
            self.fold_open();
        } else {
            self.fold_close();
        }
    }

    pub(super) fn fold_close(&mut self) {
        let line = self.cursor.line;
        // On a closed fold's header, `zc` closes the block around it.
        let target = match self.buffer.folds().at(line) {
            Some(open) => fold::all_blocks(self.buffer.text())
                .into_iter()
                .filter(|b| b.header < line && open.close() <= b.close())
                .max_by_key(|b| b.header),
            None => fold::block_at(self.buffer.text(), line),
        };
        match target {
            Some(f) => {
                self.buffer.folds_mut().add(f);
                self.put_cursor_on_header(f);
            }
            None => self.info("no block to fold here"),
        }
    }

    pub(super) fn fold_open(&mut self) {
        if !self.buffer.folds_mut().open_at(self.cursor.line) {
            self.info("no fold here");
        }
    }

    pub(super) fn fold_close_all(&mut self) {
        let blocks = fold::all_blocks(self.buffer.text());
        if blocks.is_empty() {
            return self.info("no blocks to fold");
        }
        for f in blocks {
            self.buffer.folds_mut().add(f);
        }
        let line = self.buffer.folds().skip_up(self.cursor.line);
        if line != self.cursor.line {
            self.cursor = Position::new(line, self.first_non_blank(line));
            self.desired_col = self.cursor.col;
        }
    }

    pub(super) fn fold_open_all(&mut self) {
        self.buffer.folds_mut().clear();
    }

    fn put_cursor_on_header(&mut self, f: Fold) {
        if self.cursor.line != f.header {
            self.cursor = Position::new(f.header, self.first_non_blank(f.header));
            self.clamp_cursor();
            self.desired_col = self.cursor.col;
        }
    }

    /// Open the folds hiding the cursor (after a jump or search landed
    /// inside one), like vim.
    pub(super) fn reveal_cursor(&mut self) {
        if self.buffer.folds().is_hidden(self.cursor.line) {
            self.buffer.folds_mut().reveal(self.cursor.line);
        }
    }

    /// The last line `dd` / `yy` on `line` should take: a closed fold goes
    /// with its header, and so does its closing line when that holds
    /// nothing but closers (`}`, `});`), so the code stays balanced.
    pub(super) fn fold_extent(&self, line: usize) -> usize {
        let Some(f) = self.buffer.folds().shown_fold(line) else {
            return line;
        };
        let close = self.buffer.line_string(f.close());
        let only_closers = close
            .trim()
            .chars()
            .all(|c| matches!(c, '}' | ')' | ']' | ',' | ';'));
        if only_closers { f.close() } else { f.last }
    }

    /// The line `n` visible lines below (`n > 0`) or above `line`.
    pub(super) fn visible_step(&self, line: usize, n: isize) -> usize {
        let folds = self.buffer.folds();
        let last = self.buffer.line_count() - 1;
        let mut l = folds.skip_up(line);
        for _ in 0..n.unsigned_abs() {
            let next = if n > 0 {
                Some(folds.next_visible(l)).filter(|&x| x <= last)
            } else {
                folds.prev_visible(l)
            };
            match next {
                Some(x) => l = x,
                None => break,
            }
        }
        l
    }

    /// `]s` / `[s`: jump to the next / previous misspelled word, wrapping.
    pub(super) fn goto_misspelling(&mut self, forward: bool) {
        if !self.spell_check {
            return self.info("spell checking is off (:spell)");
        }
        let words: Vec<Position> = self
            .misspellings
            .get(&self.doc_id)
            .map(|v| {
                v.iter()
                    .map(|m| Position::new(m.line, m.start_col))
                    .collect()
            })
            .unwrap_or_default();
        if words.is_empty() {
            return self.info("no misspelled words");
        }
        let cur = self.cursor;
        let target = if forward {
            words.iter().find(|p| **p > cur).or(words.first())
        } else {
            words.iter().rev().find(|p| **p < cur).or(words.last())
        };
        let pos = *target.expect("non-empty");
        self.cursor = self.reachable(pos);
        self.desired_col = self.cursor.col;
        let word: String = self
            .buffer
            .line_string(pos.line)
            .chars()
            .skip(pos.col)
            .take_while(|c| c.is_alphabetic() || *c == '\'')
            .collect();
        self.info(format!("misspelled: {word}  (z= suggestions, zg add)"));
    }

    /// The misspelled word under the cursor, as (start, end, word).
    pub fn misspelling_at_cursor(&self) -> Option<(Position, Position, String)> {
        let c = self.cursor;
        let m = self
            .misspellings
            .get(&self.doc_id)?
            .iter()
            .find(|m| m.line == c.line && m.start_col <= c.col && c.col < m.end_col)?;
        let word = self
            .buffer
            .line_string(m.line)
            .chars()
            .skip(m.start_col)
            .take(m.end_col - m.start_col)
            .collect();
        Some((
            Position::new(m.line, m.start_col),
            Position::new(m.line, m.end_col),
            word,
        ))
    }

    pub(super) fn replace_text(&mut self, start: Position, end: Position, text: &str) {
        self.buffer.delete(start, end);
        self.buffer.insert(start, text);
        self.cursor = start;
        self.clamp_cursor();
        self.desired_col = self.cursor.col;
    }
}
