//! Key -> Action translation. Vim-style modal keys, no remapping.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rim_core::{Action, Mode, Motion};

pub enum Outcome {
    /// Nothing to do (yet): unknown key, or first half of a sequence like `g`.
    None,
    Actions(Vec<Action>),
    /// Enter pressed in command mode: run this command line.
    Submit(String),
}

#[derive(Default)]
pub struct Keymap {
    /// First key of a two-key sequence (`gg`, `dd`).
    pending: Option<char>,
}

impl Keymap {
    pub fn handle(&mut self, mode: Mode, key: KeyEvent, command_line: &str) -> Outcome {
        match mode {
            Mode::Normal | Mode::Visual => self.normal(key),
            Mode::Insert => insert(key),
            Mode::Command => command(key, command_line),
        }
    }

    fn normal(&mut self, key: KeyEvent) -> Outcome {
        use Action::*;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let KeyCode::Char(c) = key.code else {
            self.pending = None;
            return match nav_key(key.code) {
                Some(m) => one(Move(m)),
                None => Outcome::None,
            };
        };

        if let Some(p) = self.pending.take() {
            return match (p, c) {
                ('g', 'g') => one(Move(Motion::FileStart)),
                ('d', 'd') => one(DeleteLine),
                _ => Outcome::None,
            };
        }

        if ctrl {
            return match c {
                'r' => one(Redo),
                'd' => one(Move(Motion::PageDown)),
                'u' => one(Move(Motion::PageUp)),
                _ => Outcome::None,
            };
        }

        let acts = match c {
            'h' => vec![Move(Motion::Left)],
            'j' => vec![Move(Motion::Down)],
            'k' => vec![Move(Motion::Up)],
            'l' => vec![Move(Motion::Right)],
            'w' => vec![Move(Motion::WordForward)],
            'b' => vec![Move(Motion::WordBackward)],
            '0' => vec![Move(Motion::LineStart)],
            '^' => vec![Move(Motion::LineFirstNonBlank)],
            '$' => vec![Move(Motion::LineEnd)],
            'G' => vec![Move(Motion::FileEnd)],
            'i' => vec![SetMode(Mode::Insert)],
            'a' => vec![SetMode(Mode::Insert), Move(Motion::Right)],
            'I' => vec![Move(Motion::LineFirstNonBlank), SetMode(Mode::Insert)],
            'A' => vec![SetMode(Mode::Insert), Move(Motion::LineEnd)],
            'o' => vec![OpenLineBelow],
            'O' => vec![OpenLineAbove],
            'x' => vec![DeleteForward],
            'u' => vec![Undo],
            ':' => vec![SetMode(Mode::Command)],
            'g' | 'd' => {
                self.pending = Some(c);
                return Outcome::None;
            }
            _ => return Outcome::None,
        };
        Outcome::Actions(acts)
    }
}

fn insert(key: KeyEvent) -> Outcome {
    use Action::*;
    match key.code {
        KeyCode::Esc => one(SetMode(Mode::Normal)),
        KeyCode::Enter => one(InsertNewline),
        KeyCode::Backspace => one(DeleteBackward),
        KeyCode::Delete => one(DeleteForward),
        KeyCode::Tab => one(InsertChar('\t')),
        KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => one(InsertChar(c)),
        code => match nav_key(code) {
            Some(m) => one(Move(m)),
            None => Outcome::None,
        },
    }
}

fn command(key: KeyEvent, line: &str) -> Outcome {
    match key.code {
        KeyCode::Esc => one(Action::CommandCancel),
        KeyCode::Backspace => one(Action::CommandBackspace),
        KeyCode::Enter => Outcome::Submit(line.to_string()),
        KeyCode::Char(c) => one(Action::CommandInput(c)),
        _ => Outcome::None,
    }
}

fn nav_key(code: KeyCode) -> Option<Motion> {
    Some(match code {
        KeyCode::Left => Motion::Left,
        KeyCode::Right => Motion::Right,
        KeyCode::Up => Motion::Up,
        KeyCode::Down => Motion::Down,
        KeyCode::Home => Motion::LineStart,
        KeyCode::End => Motion::LineEnd,
        KeyCode::PageUp => Motion::PageUp,
        KeyCode::PageDown => Motion::PageDown,
        _ => return None,
    })
}

fn one(a: Action) -> Outcome {
    Outcome::Actions(vec![a])
}
