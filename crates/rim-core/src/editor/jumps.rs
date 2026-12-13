//! The jump list: Ctrl-o goes back to where a jump started, Tab (Ctrl-i)
//! forward again, like vim.
//!
//! Jumps are actions that move far: go to definition, `gg` / `G` / `:N`,
//! `]e` / `[e`, opening a problem, switching files. [`Editor::apply`] notes
//! the position before such an action and records it if the cursor ended up
//! on another line or in another file.

use std::path::{Path, PathBuf};

use super::Editor;
use crate::action::{Action, Motion};
use crate::buffer::Position;
use crate::mode::Mode;

/// Most jumps remembered; the oldest are dropped.
const MAX_JUMPS: usize = 100;

/// A place the cursor jumped from (or back to).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Jump {
    /// None for the scratch buffer.
    path: Option<PathBuf>,
    pos: Position,
}

impl Jump {
    /// Same file and line: one entry is enough.
    fn same_spot(&self, other: &Jump) -> bool {
        self.path == other.path && self.pos.line == other.pos.line
    }
}

#[derive(Debug, Default)]
pub(super) struct JumpList {
    entries: Vec<Jump>,
    /// The entry Ctrl-o / Tab last went to; `entries.len()` when not
    /// stepping through the list.
    index: usize,
}

impl JumpList {
    /// Remember `from` as the start of a new jump. Stepping back and then
    /// jumping somewhere new forgets the entries after the current one (as a
    /// browser's history does).
    fn push(&mut self, from: Jump) {
        if self.index < self.entries.len() {
            self.entries.truncate(self.index + 1);
        }
        if !self.entries.last().is_some_and(|j| j.same_spot(&from)) {
            self.entries.push(from);
        }
        if self.entries.len() > MAX_JUMPS {
            self.entries.drain(..self.entries.len() - MAX_JUMPS);
        }
        self.index = self.entries.len();
    }
}

impl Editor {
    /// Where the cursor is now.
    fn here(&self) -> Jump {
        Jump {
            path: self.buffer.path().map(Path::to_path_buf),
            pos: self.cursor,
        }
    }

    /// The current position, if `action` is a jump (to be recorded once it
    /// has run, see [`Self::record_jump`]).
    pub(super) fn jump_origin(&self, action: &Action) -> Option<Jump> {
        let is_jump = match action {
            Action::Move(Motion::FileStart | Motion::FileEnd | Motion::GotoLine(_)) => true,
            Action::Repeat(_, inner) => return self.jump_origin(inner),
            Action::NextError
            | Action::PrevError
            | Action::ProblemsOpen
            | Action::OpenFile(_)
            | Action::AlternateFile
            | Action::FindOpen
            | Action::TreeOpen
            | Action::GotoLocation(..)
            | Action::LocationNext
            | Action::LocationPrev => true,
            _ => false,
        };
        is_jump.then(|| self.here())
    }

    /// Record a jump from `from`, if the cursor actually went somewhere else.
    pub(super) fn record_jump(&mut self, from: Jump) {
        if !from.same_spot(&self.here()) {
            self.jumps.push(from);
        }
    }

    /// Ctrl-o.
    pub(super) fn jump_back(&mut self) {
        let here = self.here();
        let list = &mut self.jumps;
        if list.index >= list.entries.len() {
            // Leaving the head: remember it so Tab can come back.
            if !list.entries.last().is_some_and(|j| j.same_spot(&here)) {
                list.entries.push(here);
            }
            list.index = list.entries.len() - 1;
        }
        if list.index == 0 {
            return self.info("at the oldest jump");
        }
        list.index -= 1;
        let to = list.entries[list.index].clone();
        self.go_to_jump(to);
    }

    /// Tab / Ctrl-i.
    pub(super) fn jump_forward(&mut self) {
        let list = &mut self.jumps;
        if list.index + 1 >= list.entries.len() {
            return self.info("at the newest jump");
        }
        list.index += 1;
        let to = list.entries[list.index].clone();
        self.go_to_jump(to);
    }

    fn go_to_jump(&mut self, to: Jump) {
        match to.path {
            Some(path) => self.goto_location(&path, to.pos),
            None if self.buffer.path().is_none() => self.goto_location_here(to.pos),
            None => self.error("can't go back to the scratch buffer"),
        }
    }

    /// Open `path` (if it isn't the active file) and put the cursor at `pos`.
    pub(super) fn goto_location(&mut self, path: &Path, pos: Position) {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        if self.buffer.path() != Some(path.as_path()) {
            self.open_file(&path);
            if self.buffer.path() != Some(path.as_path()) {
                return; // open_file said why
            }
        }
        self.goto_location_here(pos);
    }

    fn goto_location_here(&mut self, pos: Position) {
        if self.mode != Mode::Normal {
            self.set_mode(Mode::Normal);
        }
        self.cursor = self.reachable(pos);
        self.desired_col = self.cursor.col;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::Buffer;
    use crate::config::Config;

    fn ed(s: &str) -> Editor {
        Editor::new(Buffer::from_text(s), Config::default())
    }

    fn lines(n: usize) -> String {
        (0..n).map(|i| format!("line {i}\n")).collect()
    }

    #[test]
    fn back_and_forward_in_one_file() {
        let mut e = ed(&lines(50));
        e.apply(Action::Move(Motion::Down)); // not a jump
        e.apply(Action::Move(Motion::FileEnd));
        e.apply(Action::Move(Motion::GotoLine(20)));
        assert_eq!(e.cursor.line, 20);

        e.apply(Action::JumpBack);
        assert_eq!(e.cursor.line, 49); // FileEnd
        e.apply(Action::JumpBack);
        assert_eq!(e.cursor, Position::new(1, 0));
        e.apply(Action::JumpBack); // nothing older
        assert_eq!(e.cursor, Position::new(1, 0));

        e.apply(Action::JumpForward);
        assert_eq!(e.cursor.line, 49);
        e.apply(Action::JumpForward);
        assert_eq!(e.cursor.line, 20);
        e.apply(Action::JumpForward); // nothing newer
        assert_eq!(e.cursor.line, 20);
    }

    #[test]
    fn new_jump_after_going_back_drops_newer_entries() {
        let mut e = ed(&lines(50));
        e.apply(Action::Move(Motion::GotoLine(10)));
        e.apply(Action::Move(Motion::GotoLine(20)));
        e.apply(Action::JumpBack); // at 10
        assert_eq!(e.cursor.line, 10);
        e.apply(Action::Repeat(
            30,
            Box::new(Action::Move(Motion::GotoLine(29))),
        ));
        assert_eq!(e.cursor.line, 29);
        e.apply(Action::JumpForward); // 20 is forgotten
        assert_eq!(e.cursor.line, 29);
        e.apply(Action::JumpBack);
        assert_eq!(e.cursor.line, 10);
        e.apply(Action::JumpBack);
        assert_eq!(e.cursor.line, 0);
    }

    #[test]
    fn no_entry_when_nothing_moved() {
        let mut e = ed(&lines(5));
        e.apply(Action::Move(Motion::FileStart)); // already there
        assert!(e.jumps.entries.is_empty());
        e.apply(Action::JumpBack);
        assert_eq!(e.cursor, Position::new(0, 0));
    }

    #[test]
    fn capped() {
        let mut e = ed(&lines(300));
        for i in 0..250 {
            e.apply(Action::Move(Motion::GotoLine(i + 1)));
        }
        assert_eq!(e.jumps.entries.len(), MAX_JUMPS);
        assert_eq!(e.jumps.entries[0].pos.line, 150);
    }

    #[test]
    fn across_files() {
        let dir = std::env::temp_dir().join(format!("rim-jumps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.rs"), dir.join("b.rs"));
        std::fs::write(&a, lines(30)).unwrap();
        std::fs::write(&b, lines(30)).unwrap();

        let mut e = Editor::new(Buffer::open(&a).unwrap(), Config::default());
        e.apply(Action::Move(Motion::GotoLine(5)));
        e.apply(Action::GotoLocation(b.clone(), Position::new(12, 3)));
        assert_eq!(e.buffer.path(), Some(b.as_path()));
        assert_eq!(e.cursor, Position::new(12, 3));

        e.apply(Action::JumpBack);
        assert_eq!(e.buffer.path(), Some(a.as_path()));
        assert_eq!(e.cursor.line, 5);
        e.apply(Action::JumpForward);
        assert_eq!(e.buffer.path(), Some(b.as_path()));
        assert_eq!(e.cursor, Position::new(12, 3));

        // Switching files is a jump too.
        e.apply(Action::OpenFile(a.clone()));
        e.apply(Action::JumpBack);
        assert_eq!(e.buffer.path(), Some(b.as_path()));
        assert_eq!(e.cursor, Position::new(12, 3));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
