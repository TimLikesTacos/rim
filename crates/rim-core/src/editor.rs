use crate::action::{Action, Motion};
use crate::buffer::{Buffer, Position};
use crate::config::Config;
use crate::diagnostic::{Diagnostic, DiagnosticSource};
use crate::mode::Mode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageKind {
    Info,
    Error,
}

/// One-line message shown in the bottom bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub text: String,
    pub kind: MessageKind,
}

/// All editor state. Single buffer for now; splits/tabs come later.
#[derive(Debug)]
pub struct Editor {
    pub buffer: Buffer,
    pub cursor: Position,
    /// Column the cursor "wants" when moving vertically through short lines.
    pub desired_col: usize,
    pub mode: Mode,
    /// Text typed after `:` (without the colon).
    pub command_line: String,
    pub message: Option<Message>,
    /// Latest diagnostics from cargo check / clippy (all files).
    pub diagnostics: Vec<Diagnostic>,
    /// Checks currently running in the background (for the status line).
    pub checks_running: Vec<DiagnosticSource>,
    pub config: Config,
    /// First visible line.
    pub scroll: usize,
    /// Text area height, set by the UI each frame.
    pub view_height: usize,
    should_quit: bool,
}

impl Editor {
    pub fn new(buffer: Buffer, config: Config) -> Self {
        Self {
            buffer,
            cursor: Position::default(),
            desired_col: 0,
            mode: Mode::Normal,
            command_line: String::new(),
            message: None,
            diagnostics: Vec::new(),
            checks_running: Vec::new(),
            config,
            scroll: 0,
            view_height: 1,
            should_quit: false,
        }
    }

    pub fn should_quit(&self) -> bool {
        self.should_quit
    }

    pub fn info(&mut self, text: impl Into<String>) {
        self.message = Some(Message {
            text: text.into(),
            kind: MessageKind::Info,
        });
    }

    pub fn error(&mut self, text: impl Into<String>) {
        self.message = Some(Message {
            text: text.into(),
            kind: MessageKind::Error,
        });
    }

    /// Diagnostics for the currently open file.
    pub fn buffer_diagnostics(&self) -> impl Iterator<Item = &Diagnostic> {
        let path = self.buffer.path();
        self.diagnostics
            .iter()
            .filter(move |d| Some(d.path.as_path()) == path)
    }

    pub fn apply(&mut self, action: Action) {
        match action {
            Action::Move(m) => self.move_cursor(m),
            Action::SetMode(m) => self.set_mode(m),

            Action::InsertChar(c) => {
                let mut s = [0u8; 4];
                self.buffer.insert(self.cursor, c.encode_utf8(&mut s));
                self.cursor.col += 1;
                self.desired_col = self.cursor.col;
            }
            Action::InsertNewline => {
                self.buffer.insert(self.cursor, "\n");
                self.cursor = Position::new(self.cursor.line + 1, 0);
                self.desired_col = 0;
            }
            Action::OpenLineBelow => {
                let end = Position::new(self.cursor.line, self.buffer.line_len(self.cursor.line));
                self.buffer.insert(end, "\n");
                self.cursor = Position::new(self.cursor.line + 1, 0);
                self.set_mode(Mode::Insert);
            }
            Action::OpenLineAbove => {
                self.buffer.insert(Position::new(self.cursor.line, 0), "\n");
                self.cursor.col = 0;
                self.set_mode(Mode::Insert);
            }
            Action::DeleteBackward => {
                let idx = self.buffer.pos_to_char(self.cursor);
                if idx > 0 {
                    let prev = self.buffer.char_to_pos(idx - 1);
                    self.buffer.delete(prev, self.cursor);
                    self.cursor = prev;
                    self.desired_col = prev.col;
                }
            }
            Action::DeleteForward => {
                if self.cursor.col < self.buffer.line_len(self.cursor.line) {
                    let next = Position::new(self.cursor.line, self.cursor.col + 1);
                    self.buffer.delete(self.cursor, next);
                    self.clamp_cursor();
                }
            }
            Action::DeleteLine => {
                self.buffer.delete_line(self.cursor.line);
                self.clamp_cursor();
            }
            Action::Undo | Action::Redo => self.error("undo/redo not implemented yet"),

            Action::CommandInput(c) => self.command_line.push(c),
            Action::CommandBackspace => {
                if self.command_line.pop().is_none() {
                    self.set_mode(Mode::Normal);
                }
            }
            Action::CommandCancel => self.set_mode(Mode::Normal),

            Action::Save => self.save(None),
            Action::SaveAs(p) => self.save(Some(p)),
            Action::Quit { force } => {
                if !force && self.buffer.is_dirty() {
                    self.error("unsaved changes (use :q! to discard, :wq to save)");
                } else {
                    self.should_quit = true;
                }
            }
        }
        self.scroll_to_cursor();
    }

    fn set_mode(&mut self, mode: Mode) {
        // Leaving insert mode steps back one char, like vim.
        if self.mode == Mode::Insert && mode == Mode::Normal && self.cursor.col > 0 {
            self.cursor.col -= 1;
        }
        if mode == Mode::Command {
            self.command_line.clear();
        }
        self.mode = mode;
        self.clamp_cursor();
        self.desired_col = self.cursor.col;
    }

    fn save(&mut self, path: Option<std::path::PathBuf>) {
        let res = match &path {
            Some(p) => self.buffer.save_as(p),
            None => self.buffer.save(),
        };
        match res {
            Ok(()) => {
                let name = self
                    .buffer
                    .path()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                self.info(format!(
                    "\"{name}\" written, {} lines",
                    self.buffer.line_count()
                ));
            }
            Err(e) => self.error(format!("save failed: {e}")),
        }
    }

    /// Max column the cursor may sit on in the current mode.
    fn max_col(&self, line: usize) -> usize {
        let len = self.buffer.line_len(line);
        if self.mode == Mode::Insert {
            len
        } else {
            len.saturating_sub(1)
        }
    }

    fn clamp_cursor(&mut self) {
        self.cursor.line = self.cursor.line.min(self.buffer.line_count() - 1);
        self.cursor.col = self.cursor.col.min(self.max_col(self.cursor.line));
    }

    fn move_cursor(&mut self, m: Motion) {
        let c = self.cursor;
        let vertical = |ed: &mut Self, line: usize| {
            ed.cursor.line = line.min(ed.buffer.line_count() - 1);
            ed.cursor.col = ed.desired_col.min(ed.max_col(ed.cursor.line));
        };
        match m {
            Motion::Left => self.cursor.col = c.col.saturating_sub(1),
            Motion::Right => self.cursor.col = (c.col + 1).min(self.max_col(c.line)),
            Motion::Up => return vertical(self, c.line.saturating_sub(1)),
            Motion::Down => return vertical(self, c.line + 1),
            Motion::PageUp => {
                return vertical(self, c.line.saturating_sub(self.view_height.max(1)));
            }
            Motion::PageDown => return vertical(self, c.line + self.view_height.max(1)),
            Motion::LineStart => self.cursor.col = 0,
            Motion::LineFirstNonBlank => {
                let s = self.buffer.line_string(c.line);
                self.cursor.col = s.chars().take_while(|ch| ch.is_whitespace()).count();
                self.clamp_cursor();
            }
            Motion::LineEnd => {
                self.cursor.col = self.max_col(c.line);
                self.desired_col = usize::MAX;
                return;
            }
            Motion::FileStart => self.cursor = Position::new(0, 0),
            Motion::FileEnd => self.cursor = Position::new(self.buffer.line_count() - 1, 0),
            Motion::WordForward => self.cursor = self.word_forward(c),
            Motion::WordBackward => self.cursor = self.word_backward(c),
        }
        self.clamp_cursor();
        self.desired_col = self.cursor.col;
    }

    fn word_forward(&self, pos: Position) -> Position {
        let text = self.buffer.text();
        let len = text.len_chars();
        let mut i = self.buffer.pos_to_char(pos);
        if i >= len {
            return pos;
        }
        let start = class(text.char(i));
        while i < len && class(text.char(i)) == start && start != CharClass::Space {
            i += 1;
        }
        while i < len && class(text.char(i)) == CharClass::Space {
            i += 1;
        }
        self.buffer.char_to_pos(i)
    }

    fn word_backward(&self, pos: Position) -> Position {
        let text = self.buffer.text();
        let mut i = self.buffer.pos_to_char(pos);
        while i > 0 && class(text.char(i - 1)) == CharClass::Space {
            i -= 1;
        }
        if i == 0 {
            return Position::new(0, 0);
        }
        let k = class(text.char(i - 1));
        while i > 0 && class(text.char(i - 1)) == k {
            i -= 1;
        }
        self.buffer.char_to_pos(i)
    }

    /// Keep the cursor inside the visible window.
    pub fn scroll_to_cursor(&mut self) {
        let h = self.view_height.max(1);
        if self.cursor.line < self.scroll {
            self.scroll = self.cursor.line;
        } else if self.cursor.line >= self.scroll + h {
            self.scroll = self.cursor.line + 1 - h;
        }
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum CharClass {
    Space,
    Word,
    Punct,
}

fn class(c: char) -> CharClass {
    if c.is_whitespace() {
        CharClass::Space
    } else if c.is_alphanumeric() || c == '_' {
        CharClass::Word
    } else {
        CharClass::Punct
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ed(s: &str) -> Editor {
        Editor::new(Buffer::from_text(s), Config::default())
    }

    #[test]
    fn insert_typing() {
        let mut e = ed("");
        e.apply(Action::SetMode(Mode::Insert));
        for c in "fn main".chars() {
            e.apply(Action::InsertChar(c));
        }
        e.apply(Action::InsertNewline);
        e.apply(Action::InsertChar('x'));
        assert_eq!(e.buffer.text().to_string(), "fn main\nx");
        assert_eq!(e.cursor, Position::new(1, 1));
        e.apply(Action::SetMode(Mode::Normal));
        assert_eq!(e.cursor, Position::new(1, 0));
    }

    #[test]
    fn word_motions() {
        let mut e = ed("let foo = bar.baz();");
        e.apply(Action::Move(Motion::WordForward));
        assert_eq!(e.cursor.col, 4);
        e.apply(Action::Move(Motion::WordForward));
        assert_eq!(e.cursor.col, 8);
        e.apply(Action::Move(Motion::WordBackward));
        assert_eq!(e.cursor.col, 4);
    }

    #[test]
    fn quit_guards_dirty() {
        let mut e = ed("x");
        e.apply(Action::DeleteForward);
        e.apply(Action::Quit { force: false });
        assert!(!e.should_quit());
        e.apply(Action::Quit { force: true });
        assert!(e.should_quit());
    }

    #[test]
    fn vertical_keeps_desired_col() {
        let mut e = ed("long line here\nab\nanother long line");
        e.apply(Action::Move(Motion::LineEnd));
        e.apply(Action::Move(Motion::Down));
        assert_eq!(e.cursor, Position::new(1, 1));
        e.apply(Action::Move(Motion::Down));
        assert_eq!(e.cursor, Position::new(2, 16));
    }
}
