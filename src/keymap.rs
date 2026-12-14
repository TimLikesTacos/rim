//! Key -> Action translation. Vim-style modal keys, hardcoded, no remapping.
//!
//! Normal mode grammar: `[count] [operator] motion`, plus single-key commands.
//! e.g. `3j`, `dw`, `2dd`, `c$`, `5G`, `gg`, `]d`.
//!
//! Space is the leader key: Space then a letter (see [`LEADER_KEYS`]); a
//! popup lists them. Ctrl-arrows move between splits, tree and problems.
//!
//! File tree: Ctrl-b opens/focuses/closes it, Ctrl-l / Esc go back to the
//! text (Ctrl-h is avoided: terminals send it as Backspace). In the tree: j/k move, l/Enter open, h collapse, a new, r rename,
//! c copy, d delete (each fills in a `:` command to confirm), R refresh, q close.
//!
//! Hover docs (`K`): `K` again focuses them; then j/k, Ctrl-d/u, g/G
//! scroll and Esc/q/K close (see [`Keymap::popup_key`]).

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rim_core::{Action, Direction, Mode, Motion, Popup, PopupKind, SplitDir};

pub enum Outcome {
    /// Nothing to do (yet): unknown key, or a partial sequence like `d` or `g`.
    None,
    Actions(Vec<Action>),
    /// Enter pressed in `:` mode: run this command line.
    Submit(String),
    /// A key for the terminal panel's program.
    TerminalKey(KeyEvent),
}

/// Spaces inserted for Tab. Rust style is 4 spaces, so it's hardcoded.
const INDENT: &str = "    ";

#[derive(Default)]
pub struct Keymap {
    count: Option<usize>,
    /// Pending operator: `d`, `c` or `y`.
    operator: Option<char>,
    /// Pending prefix key: `g`, `]` or `[`.
    prefix: Option<char>,
    /// Space was pressed; the next key picks from [`LEADER_KEYS`].
    leader: bool,
    /// Resize mode (Space z): arrows resize until any other key.
    resizing: bool,
}

/// Space + key. Shown in the leader popup in this order.
pub const LEADER_KEYS: &[(char, &str)] = &[
    ('v', "split vertical"),
    ('h', "split horizontal"),
    ('x', "close split"),
    ('z', "resize (arrows)"),
    ('f', "find file"),
    ('e', "file tree"),
    ('p', "problems"),
    ('d', "problem details (full error)"),
    ('i', "type hints on/off"),
    ('r', "rename symbol"),
    ('/', "search project"),
    ('a', "code actions"),
    ('c', "Claude panel (Alt-c)"),
    ('`', "terminal panel (Alt-h)"),
    ('t', "run tests"),
    ('w', "watch on/off"),
    ('s', "save all"),
    ('n', "note on this line"),
    ('?', "all keys and commands"),
];

/// Prefix key + key, shown when a prefix is typed and then nothing for a
/// moment (see [`Keymap::prefix_pending`]). Keep in step with the prefix
/// match in [`Keymap::handle`].
pub const PREFIX_KEYS: &[(char, &[(&str, &str)])] = &[
    (
        'g',
        &[
            ("g", "first line ({n}gg: line n)"),
            ("d", "go to definition"),
            ("r", "find references"),
        ],
    ),
    (
        'z',
        &[
            ("a", "fold / unfold the block"),
            ("c", "fold the block"),
            ("o", "unfold the block"),
            ("M", "fold every block"),
            ("R", "unfold everything"),
            ("=", "spelling suggestions"),
            ("g", "add the word to your words"),
        ],
    ),
    (
        ']',
        &[
            ("d", "next diagnostic in this file"),
            ("e", "next error or failing test"),
            ("q", "next search result / reference"),
            ("s", "next misspelled word"),
            ("n", "next note"),
        ],
    ),
    (
        '[',
        &[
            ("d", "previous diagnostic in this file"),
            ("e", "previous error or failing test"),
            ("q", "previous search result / reference"),
            ("s", "previous misspelled word"),
            ("n", "previous note"),
        ],
    ),
];

impl Keymap {
    /// Waiting for the key after Space?
    pub fn leader_pending(&self) -> bool {
        self.leader
    }

    /// A prefix key (`g`, `z`, `]`, `[`) typed and waiting for its second
    /// key, with no operator pending. The app shows [`PREFIX_KEYS`] for it
    /// if nothing else is typed for a moment.
    pub fn prefix_pending(&self) -> Option<char> {
        self.prefix
            .filter(|c| self.operator.is_none() && PREFIX_KEYS.iter().any(|(p, _)| p == c))
    }

    /// Keys for an open popup, looked at before everything else. `Some`
    /// takes the key: `K` on hover docs focuses them, and a focused popup
    /// scrolls (j/k, arrows, Ctrl-d/u, g/G), closes (Esc/q/K) and ignores
    /// other keys. `None` lets the key through (it closes an unfocused popup).
    pub fn popup_key(&self, popup: &Popup, mode: Mode, key: KeyEvent) -> Option<Vec<Action>> {
        use Action::*;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if !popup.focused {
            let idle = self.count.is_none()
                && self.operator.is_none()
                && self.prefix.is_none()
                && !self.leader
                && !self.resizing;
            let focus = popup.kind == PopupKind::Hover
                && mode == Mode::Normal
                && idle
                && !ctrl
                && key.code == KeyCode::Char('K');
            return focus.then(|| vec![PopupFocus]);
        }
        let action = match key.code {
            KeyCode::Char('d') if ctrl => PopupHalfPage(1),
            KeyCode::Char('u') if ctrl => PopupHalfPage(-1),
            _ if ctrl => return Some(vec![]),
            KeyCode::Char('j') | KeyCode::Down => PopupScroll(1),
            KeyCode::Char('k') | KeyCode::Up => PopupScroll(-1),
            KeyCode::PageDown | KeyCode::Char(' ') => PopupHalfPage(2),
            KeyCode::PageUp => PopupHalfPage(-2),
            KeyCode::Char('g') | KeyCode::Home => PopupTop,
            KeyCode::Char('G') | KeyCode::End => PopupBottom,
            KeyCode::Esc | KeyCode::Char('q' | 'K') => PopupClose,
            _ => return Some(vec![]),
        };
        Some(vec![action])
    }

    pub fn handle(&mut self, mode: Mode, key: KeyEvent, command_line: &str) -> Outcome {
        // Alt-h / Alt-c: the terminal panel (shell / Claude), from anywhere.
        if key.modifiers == KeyModifiers::ALT && !mode.is_prompt() && mode != Mode::Find {
            match key.code {
                KeyCode::Char('h') => {
                    self.reset();
                    return Outcome::Submit("terminal".into());
                }
                KeyCode::Char('c') => {
                    self.reset();
                    return Outcome::Submit("claude".into());
                }
                _ => {}
            }
        }
        if mode == Mode::Terminal {
            return terminal(key);
        }
        // Ctrl-arrows pick the active split / panel from (almost) anywhere.
        if key.modifiers.contains(KeyModifiers::CONTROL) && !mode.is_prompt() && mode != Mode::Find
        {
            let dir = match key.code {
                KeyCode::Left => Some(Direction::Left),
                KeyCode::Right => Some(Direction::Right),
                KeyCode::Up => Some(Direction::Up),
                KeyCode::Down => Some(Direction::Down),
                _ => None,
            };
            if let Some(d) = dir {
                self.reset();
                return one(Action::FocusDirection(d));
            }
        }
        if std::mem::take(&mut self.leader) {
            return self.leader_key(key);
        }
        if self.resizing {
            let dir = match key.code {
                KeyCode::Left => Direction::Left,
                KeyCode::Right => Direction::Right,
                KeyCode::Up => Direction::Up,
                KeyCode::Down => Direction::Down,
                // Any other key ends resize mode (and is otherwise ignored).
                _ => {
                    self.resizing = false;
                    return Outcome::Actions(vec![]);
                }
            };
            return one(Action::Resize(dir));
        }
        match mode {
            Mode::Normal => self.normal(key, false),
            Mode::Visual | Mode::VisualLine => self.normal(key, true),
            Mode::Insert => insert(key),
            Mode::Tree => self.tree(key),
            Mode::Find => find(key),
            Mode::Problems => self.problems(key),
            Mode::Terminal => terminal(key),
            Mode::Command => prompt(key, command_line, |line| Outcome::Submit(line.to_string())),
            Mode::Search => prompt(key, command_line, |line| {
                Outcome::Actions(vec![
                    Action::SetMode(Mode::Normal),
                    Action::Search(line.to_string()),
                ])
            }),
        }
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn normal(&mut self, key: KeyEvent, visual: bool) -> Outcome {
        use Action::*;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);

        if key.code == KeyCode::Esc {
            self.reset();
            return if visual {
                one(SetMode(Mode::Normal))
            } else {
                Outcome::None
            };
        }

        let c = match key.code {
            KeyCode::Char(c) => c,
            // Terminals send Ctrl-i as Tab.
            KeyCode::Tab if !visual => {
                self.reset();
                return one(JumpForward);
            }
            code => {
                return match nav_key(code) {
                    Some(m) => self.motion(m, visual),
                    None => {
                        self.reset();
                        Outcome::None
                    }
                };
            }
        };

        if ctrl {
            self.reset();
            return match c {
                'r' if !visual => one(Redo),
                'b' => one(ToggleTree),
                'p' => one(FindStart),
                'e' => one(ToggleProblems),
                '^' | '6' => one(AlternateFile),
                'd' => one(Move(Motion::PageDown)),
                'u' => one(Move(Motion::PageUp)),
                'o' if !visual => one(JumpBack),
                'i' if !visual => one(JumpForward),
                _ => Outcome::None,
            };
        }

        // Second key of a prefix sequence.
        if let Some(p) = self.prefix.take() {
            return match (p, c) {
                ('g', 'g') => match self.count.take() {
                    Some(n) => self.motion(Motion::GotoLine(n.saturating_sub(1)), visual),
                    None => self.motion(Motion::FileStart, visual),
                },
                (']', 'd') => self.counted(NextDiagnostic),
                ('[', 'd') => self.counted(PrevDiagnostic),
                ('g', 'd') if !visual && self.operator.is_none() => {
                    self.reset();
                    Outcome::Submit("definition".into())
                }
                ('g', 'r') if !visual && self.operator.is_none() => {
                    self.reset();
                    Outcome::Submit("references".into())
                }
                (']', 'e') => self.counted(NextError),
                ('[', 'e') => self.counted(PrevError),
                (']', 'q') => self.counted(LocationNext),
                ('[', 'q') => self.counted(LocationPrev),
                (']', 's') => self.counted(NextMisspelling),
                ('[', 's') => self.counted(PrevMisspelling),
                (']', 'n') => self.counted(NextNote),
                ('[', 'n') => self.counted(PrevNote),
                // Folds and spelling, like vim.
                ('z', c) if !visual && self.operator.is_none() => {
                    self.reset();
                    match c {
                        'a' => one(FoldToggle),
                        'c' => one(FoldClose),
                        'o' => one(FoldOpen),
                        'M' => one(FoldCloseAll),
                        'R' => one(FoldOpenAll),
                        '=' => Outcome::Submit("spell fix".into()),
                        'g' => Outcome::Submit("spell add".into()),
                        _ => Outcome::None,
                    }
                }
                ('r', c) => self.counted(ReplaceChar(c)),
                _ => {
                    self.reset();
                    Outcome::None
                }
            };
        }

        // Counts: `0` is a motion unless a count is already being typed.
        if let Some(d) = c.to_digit(10).filter(|&d| d != 0 || self.count.is_some()) {
            self.count = Some(
                self.count
                    .unwrap_or(0)
                    .saturating_mul(10)
                    .saturating_add(d as usize),
            );
            return Outcome::None;
        }

        if let Some(m) = char_motion(c) {
            return self.motion(m, visual);
        }
        if c == 'G' {
            let m = match self.count.take() {
                Some(n) => Motion::GotoLine(n.saturating_sub(1)),
                None => Motion::FileEnd,
            };
            return self.motion(m, visual);
        }
        if matches!(c, 'g' | ']' | '[') || (c == 'z' && !visual && self.operator.is_none()) {
            self.prefix = Some(c);
            return Outcome::None;
        }

        if visual {
            return self.visual_command(c);
        }
        if c == 'r' && self.operator.is_none() {
            self.prefix = Some('r'); // keeps the count for `3rx`
            return Outcome::None;
        }
        if c == ' ' && self.operator.is_none() && self.count.is_none() {
            self.reset();
            self.leader = true;
            return Outcome::None;
        }

        // Operators: `d`, `c`, `y`, and doubled for whole lines (`dd`, `cc`, `yy`).
        if matches!(c, 'd' | 'c' | 'y') {
            return match self.operator.take() {
                Some(op) if op == c => self.counted(match c {
                    'd' => DeleteLine,
                    'c' => ChangeLine,
                    _ => YankLine,
                }),
                Some(_) => {
                    self.reset();
                    Outcome::None
                }
                None => {
                    self.operator = Some(c);
                    Outcome::None
                }
            };
        }
        if self.operator.is_some() {
            // Operator followed by something that isn't a motion: cancel.
            self.reset();
            return Outcome::None;
        }

        let acts = match c {
            'i' => vec![SetMode(Mode::Insert)],
            'a' => vec![SetMode(Mode::Insert), Move(Motion::Right)],
            'I' => vec![Move(Motion::LineFirstNonBlank), SetMode(Mode::Insert)],
            'A' => vec![SetMode(Mode::Insert), Move(Motion::LineEnd)],
            'o' => vec![OpenLineBelow],
            'O' => vec![OpenLineAbove],
            'x' => return self.counted(DeleteForward),
            's' => return self.counted(Change(Motion::Right)),
            'S' => return self.counted(ChangeLine),
            'D' => vec![Delete(Motion::LineEnd)],
            'C' => vec![Change(Motion::LineEnd)],
            'Y' => return self.counted(YankLine),
            'p' => return self.counted(PasteAfter),
            'P' => return self.counted(PasteBefore),
            'u' => return self.counted(Undo),
            'n' => return self.counted(SearchNext),
            'N' => return self.counted(SearchPrev),
            'K' => return Outcome::Submit("hover".into()),
            'v' => vec![SetMode(Mode::Visual)],
            'V' => vec![SetMode(Mode::VisualLine)],
            ':' => vec![SetMode(Mode::Command)],
            '/' => vec![SetMode(Mode::Search)],
            _ => vec![],
        };
        self.reset();
        if acts.is_empty() {
            Outcome::None
        } else {
            Outcome::Actions(acts)
        }
    }

    fn tree(&mut self, key: KeyEvent) -> Outcome {
        use Action::*;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let prefix = self.prefix.take();
        let action = match key.code {
            KeyCode::Char('b') if ctrl => ToggleTree,
            KeyCode::Char('p') if ctrl => FindStart,
            KeyCode::Char('l') if ctrl => SetMode(Mode::Normal),
            KeyCode::Char('d') if ctrl => TreeMove(10),
            KeyCode::Char('u') if ctrl => TreeMove(-10),
            _ if ctrl => return Outcome::None,
            KeyCode::Esc => SetMode(Mode::Normal),
            KeyCode::Char('j') | KeyCode::Down => TreeMove(1),
            KeyCode::Char('k') | KeyCode::Up => TreeMove(-1),
            KeyCode::PageDown => TreeMove(10),
            KeyCode::PageUp => TreeMove(-10),
            KeyCode::Char('l') | KeyCode::Right | KeyCode::Enter => TreeOpen,
            KeyCode::Char('h') | KeyCode::Left => TreeCollapse,
            KeyCode::Char('G') => TreeLast,
            KeyCode::Char('g') if prefix == Some('g') => TreeFirst,
            KeyCode::Char('g') => {
                self.prefix = Some('g');
                return Outcome::None;
            }
            KeyCode::Char('R') => TreeRefresh,
            KeyCode::Char('a') => TreeFileOp(rim_core::TreeFileOp::Add),
            KeyCode::Char('r') => TreeFileOp(rim_core::TreeFileOp::Rename),
            KeyCode::Char('c') => TreeFileOp(rim_core::TreeFileOp::Copy),
            KeyCode::Char('d') => TreeFileOp(rim_core::TreeFileOp::Delete),
            KeyCode::Char('/') => FindStart,
            KeyCode::Char('q') => ToggleTree,
            KeyCode::Char(':') => SetMode(Mode::Command),
            _ => return Outcome::None,
        };
        one(action)
    }

    /// Problems panel: j/k move, Enter/l jump, q close, Esc/Ctrl-l back.
    /// While it shows a location list, q / Esc close the list first.
    fn problems(&mut self, key: KeyEvent) -> Outcome {
        use Action::*;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let prefix = self.prefix.take();
        one(match key.code {
            KeyCode::Char('e') if ctrl => ToggleProblems,
            KeyCode::Char('b') if ctrl => ToggleTree,
            KeyCode::Char('p') if ctrl => FindStart,
            KeyCode::Char('l') if ctrl => SetMode(Mode::Normal),
            KeyCode::Char('d') if ctrl => ProblemsMove(5),
            KeyCode::Char('u') if ctrl => ProblemsMove(-5),
            _ if ctrl => return Outcome::None,
            KeyCode::Esc => CloseLocations,
            KeyCode::Char('j') | KeyCode::Down => ProblemsMove(1),
            KeyCode::Char('k') | KeyCode::Up => ProblemsMove(-1),
            KeyCode::Char('l') | KeyCode::Enter => ProblemsOpen,
            KeyCode::Char('K') => ShowProblemDetail,
            KeyCode::Char('G') => ProblemsLast,
            KeyCode::Char('g') if prefix == Some('g') => ProblemsFirst,
            KeyCode::Char('g') => {
                self.prefix = Some('g');
                return Outcome::None;
            }
            KeyCode::Char('q') => ToggleProblems,
            KeyCode::Char(':') => SetMode(Mode::Command),
            _ => return Outcome::None,
        })
    }

    fn leader_key(&mut self, key: KeyEvent) -> Outcome {
        use Action::*;
        self.reset();
        let KeyCode::Char(c) = key.code else {
            return Outcome::None;
        };
        match c {
            'v' => one(Split(SplitDir::Vertical)),
            'h' => one(Split(SplitDir::Horizontal)),
            'x' => one(CloseView),
            'z' => {
                self.resizing = true;
                one(ResizeStart)
            }
            'f' => one(FindStart),
            'e' => one(ToggleTree),
            'p' => one(ToggleProblems),
            'd' => one(ShowProblemDetail),
            'i' => one(ToggleInlayHints),
            'r' => Outcome::Submit("rename".into()),
            '/' => one(CommandPrefill("search ".into())),
            'a' => Outcome::Submit("actions".into()),
            'c' => Outcome::Submit("claude".into()),
            '`' => Outcome::Submit("terminal".into()),
            't' => Outcome::Submit("test".into()),
            'w' => Outcome::Submit("watch".into()),
            's' => Outcome::Submit("wa".into()),
            'n' => one(EditNote),
            '?' => Outcome::Submit("keys".into()),
            _ => Outcome::None,
        }
    }

    fn visual_command(&mut self, c: char) -> Outcome {
        use Action::*;
        self.reset();
        match c {
            'd' | 'x' => one(VisualDelete),
            'y' => one(VisualYank),
            'c' | 's' => one(VisualChange),
            'v' => one(SetMode(Mode::Visual)),
            'V' => one(SetMode(Mode::VisualLine)),
            ':' => one(VisualCommandLine),
            _ => Outcome::None,
        }
    }

    /// A motion: plain move, or the target of a pending operator.
    fn motion(&mut self, m: Motion, visual: bool) -> Outcome {
        let action = match self.operator.take() {
            Some('d') if !visual => Action::Delete(m),
            Some('c') if !visual => Action::Change(m),
            Some('y') if !visual => Action::Yank(m),
            _ => Action::Move(m),
        };
        self.counted(action)
    }

    /// Wrap in `Repeat` if a count was typed, and clear pending state.
    fn counted(&mut self, action: Action) -> Outcome {
        let n = self.count.unwrap_or(1);
        self.reset();
        one(if n > 1 {
            Action::Repeat(n, Box::new(action))
        } else {
            action
        })
    }
}

fn char_motion(c: char) -> Option<Motion> {
    Some(match c {
        'h' => Motion::Left,
        'j' => Motion::Down,
        'k' => Motion::Up,
        'l' => Motion::Right,
        'w' => Motion::WordForward,
        'b' => Motion::WordBackward,
        'e' => Motion::WordEnd,
        '0' => Motion::LineStart,
        '^' => Motion::LineFirstNonBlank,
        '$' => Motion::LineEnd,
        _ => return None,
    })
}

/// Fuzzy file search: typing edits the query; arrows / Ctrl-n/p / Ctrl-j/k
/// pick a result.
fn find(key: KeyEvent) -> Outcome {
    use Action::*;
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    one(match key.code {
        KeyCode::Esc => FindCancel,
        KeyCode::Enter => FindOpen,
        KeyCode::Backspace => FindBackspace,
        KeyCode::Down => FindMove(1),
        KeyCode::Up => FindMove(-1),
        KeyCode::PageDown => FindMove(10),
        KeyCode::PageUp => FindMove(-10),
        KeyCode::Char('n' | 'j') if ctrl => FindMove(1),
        KeyCode::Char('p' | 'k') if ctrl => FindMove(-1),
        KeyCode::Char('c') if ctrl => FindCancel,
        KeyCode::Char(c) if !ctrl => FindInput(c),
        _ => return Outcome::None,
    })
}

fn insert(key: KeyEvent) -> Outcome {
    use Action::*;
    match key.code {
        KeyCode::Esc => one(SetMode(Mode::Normal)),
        KeyCode::Enter => one(InsertNewline),
        KeyCode::Backspace => one(DeleteBackward),
        KeyCode::Delete => one(DeleteForward),
        KeyCode::Tab => Outcome::Actions(INDENT.chars().map(InsertChar).collect()),
        KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => one(InsertChar(c)),
        code => match nav_key(code) {
            Some(m) => one(Move(m)),
            None => Outcome::None,
        },
    }
}

/// The bottom-line prompt for `:` and `/`.
fn prompt(key: KeyEvent, line: &str, submit: impl FnOnce(&str) -> Outcome) -> Outcome {
    match key.code {
        KeyCode::Esc => one(Action::CommandCancel),
        KeyCode::Backspace => one(Action::CommandBackspace),
        KeyCode::Enter => submit(line),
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

/// Terminal panel: everything goes to the program except Ctrl-Up (back to
/// the editor) and Alt-Up / Alt-Down (panel height).
fn terminal(key: KeyEvent) -> Outcome {
    match (key.code, key.modifiers) {
        (KeyCode::Up, KeyModifiers::CONTROL) => one(Action::FocusDirection(Direction::Up)),
        (KeyCode::Up, KeyModifiers::ALT) => one(Action::Resize(Direction::Up)),
        (KeyCode::Down, KeyModifiers::ALT) => one(Action::Resize(Direction::Down)),
        _ => Outcome::TerminalKey(key),
    }
}

fn one(a: Action) -> Outcome {
    Outcome::Actions(vec![a])
}

#[cfg(test)]
mod tests {
    use super::*;
    use Action::*;

    /// Feed a key sequence in one mode; return the actions of the last key.
    fn keys(mode: Mode, s: &str) -> Vec<Action> {
        let mut km = Keymap::default();
        let mut last = vec![];
        for c in s.chars() {
            let key = KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
            last = match km.handle(mode, key, "") {
                Outcome::Actions(a) => a,
                _ => vec![],
            };
        }
        last
    }

    fn n(s: &str) -> Vec<Action> {
        keys(Mode::Normal, s)
    }

    #[test]
    fn counts_and_motions() {
        assert_eq!(n("j"), vec![Move(Motion::Down)]);
        assert_eq!(n("3j"), vec![Repeat(3, Box::new(Move(Motion::Down)))]);
        assert_eq!(n("10l"), vec![Repeat(10, Box::new(Move(Motion::Right)))]);
        assert_eq!(n("0"), vec![Move(Motion::LineStart)]);
        assert_eq!(n("5G"), vec![Move(Motion::GotoLine(4))]);
        assert_eq!(n("G"), vec![Move(Motion::FileEnd)]);
        assert_eq!(n("gg"), vec![Move(Motion::FileStart)]);
        assert_eq!(n("7gg"), vec![Move(Motion::GotoLine(6))]);
    }

    #[test]
    fn operators() {
        assert_eq!(n("dw"), vec![Delete(Motion::WordForward)]);
        assert_eq!(n("c$"), vec![Change(Motion::LineEnd)]);
        assert_eq!(n("ye"), vec![Yank(Motion::WordEnd)]);
        assert_eq!(n("dd"), vec![DeleteLine]);
        assert_eq!(n("3dd"), vec![Repeat(3, Box::new(DeleteLine))]);
        assert_eq!(
            n("2dw"),
            vec![Repeat(2, Box::new(Delete(Motion::WordForward)))]
        );
        assert_eq!(n("dgg"), vec![Delete(Motion::FileStart)]);
        assert_eq!(n("dG"), vec![Delete(Motion::FileEnd)]);
        assert_eq!(n("yy"), vec![YankLine]);
        assert_eq!(n("dy"), vec![]);
        assert_eq!(n("dyj"), vec![Move(Motion::Down)]);
    }

    #[test]
    fn misc() {
        assert_eq!(n("]d"), vec![NextDiagnostic]);
        assert_eq!(n("[d"), vec![PrevDiagnostic]);
        assert_eq!(n("]e"), vec![NextError]);
        assert_eq!(n("]q"), vec![LocationNext]);
        assert_eq!(n("2[q"), vec![Repeat(2, Box::new(LocationPrev))]);
        assert_eq!(n(" /"), vec![CommandPrefill("search ".into())]);
        assert_eq!(n("rx"), vec![ReplaceChar('x')]);
        assert_eq!(n("3r "), vec![Repeat(3, Box::new(ReplaceChar(' ')))]);
        assert_eq!(n("r1"), vec![ReplaceChar('1')]);
        assert_eq!(n("/"), vec![SetMode(Mode::Search)]);
        assert_eq!(n("p"), vec![PasteAfter]);
        assert_eq!(n("]s"), vec![NextMisspelling]);
        assert_eq!(n("[s"), vec![PrevMisspelling]);
    }

    #[test]
    fn fold_keys() {
        assert_eq!(n("za"), vec![FoldToggle]);
        assert_eq!(n("zc"), vec![FoldClose]);
        assert_eq!(n("zo"), vec![FoldOpen]);
        assert_eq!(n("zM"), vec![FoldCloseAll]);
        assert_eq!(n("zR"), vec![FoldOpenAll]);
        assert_eq!(n("zx"), vec![]);
        // `z` doesn't swallow the key after it for operators.
        assert_eq!(n("dzj"), vec![Move(Motion::Down)]);
        let mut km = Keymap::default();
        let key = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        km.handle(Mode::Normal, key('z'), "");
        assert!(matches!(
            km.handle(Mode::Normal, key('='), ""),
            Outcome::Submit(s) if s == "spell fix"
        ));
        km.handle(Mode::Normal, key('z'), "");
        assert!(matches!(
            km.handle(Mode::Normal, key('g'), ""),
            Outcome::Submit(s) if s == "spell add"
        ));
    }

    #[test]
    fn lsp_navigation_keys() {
        let mut km = Keymap::default();
        let key = |c, m| KeyEvent::new(c, m);
        for (code, mods, want) in [
            (KeyCode::Char('o'), KeyModifiers::CONTROL, JumpBack),
            (KeyCode::Char('i'), KeyModifiers::CONTROL, JumpForward),
            (KeyCode::Tab, KeyModifiers::NONE, JumpForward),
        ] {
            let Outcome::Actions(a) = km.handle(Mode::Normal, key(code, mods), "") else {
                panic!()
            };
            assert_eq!(a, vec![want]);
        }
        let submit = |s: &str| {
            let mut km = Keymap::default();
            let mut out = Outcome::None;
            for c in s.chars() {
                out = km.handle(Mode::Normal, key(KeyCode::Char(c), KeyModifiers::NONE), "");
            }
            match out {
                Outcome::Submit(cmd) => cmd,
                _ => String::new(),
            }
        };
        assert_eq!(submit("gd"), "definition");
        assert_eq!(submit("gr"), "references");
        assert_eq!(submit(" a"), "actions");
        assert_eq!(submit("dgd"), "");
    }

    #[test]
    fn visual() {
        assert_eq!(keys(Mode::Visual, "d"), vec![VisualDelete]);
        assert_eq!(keys(Mode::VisualLine, "y"), vec![VisualYank]);
        assert_eq!(
            keys(Mode::Visual, "3j"),
            vec![Repeat(3, Box::new(Move(Motion::Down)))]
        );
        assert_eq!(keys(Mode::Visual, "V"), vec![SetMode(Mode::VisualLine)]);
    }

    #[test]
    fn tree_keys() {
        assert_eq!(keys(Mode::Tree, "j"), vec![TreeMove(1)]);
        assert_eq!(keys(Mode::Tree, "gg"), vec![TreeFirst]);
        assert_eq!(keys(Mode::Tree, "l"), vec![TreeOpen]);
        assert_eq!(keys(Mode::Tree, "h"), vec![TreeCollapse]);
        assert_eq!(keys(Mode::Tree, "q"), vec![ToggleTree]);
        assert_eq!(keys(Mode::Tree, "R"), vec![TreeRefresh]);
        assert_eq!(keys(Mode::Problems, "K"), vec![ShowProblemDetail]);
        assert_eq!(
            keys(Mode::Tree, "r"),
            vec![TreeFileOp(rim_core::TreeFileOp::Rename)]
        );
        assert_eq!(
            keys(Mode::Tree, "d"),
            vec![TreeFileOp(rim_core::TreeFileOp::Delete)]
        );
        assert_eq!(keys(Mode::Tree, "/"), vec![FindStart]);
        assert_eq!(keys(Mode::Find, "j"), vec![FindInput('j')]);
        assert_eq!(keys(Mode::Problems, "j"), vec![ProblemsMove(1)]);
        assert_eq!(keys(Mode::Problems, "gg"), vec![ProblemsFirst]);
        assert_eq!(keys(Mode::Problems, "\n"), vec![]);
        let mut km = Keymap::default();
        let ctrl_b = KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL);
        let Outcome::Actions(a) = km.handle(Mode::Normal, ctrl_b, "") else {
            panic!()
        };
        assert_eq!(a, vec![ToggleTree]);
    }

    #[test]
    fn prefix_hints_list_real_keys() {
        // Every hint is a working key: an action or a command, never nothing.
        for (prefix, items) in PREFIX_KEYS {
            for (k, _) in *items {
                let mut km = Keymap::default();
                let key = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
                km.handle(Mode::Normal, key(*prefix), "");
                assert_eq!(km.prefix_pending(), Some(*prefix));
                let c = k.chars().next().unwrap();
                let done = match km.handle(Mode::Normal, key(c), "") {
                    Outcome::Actions(a) => !a.is_empty(),
                    Outcome::Submit(_) => true,
                    _ => false,
                };
                assert!(done, "{prefix}{k} does nothing");
                assert_eq!(km.prefix_pending(), None);
            }
        }
        // Not after an operator (`dg` waits for `g`, but `dgd` isn't a thing),
        // and not for `r` (replace takes any char).
        let mut km = Keymap::default();
        km.handle(
            Mode::Normal,
            KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE),
            "",
        );
        km.handle(
            Mode::Normal,
            KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE),
            "",
        );
        assert_eq!(km.prefix_pending(), None);
        let mut km = Keymap::default();
        km.handle(
            Mode::Normal,
            KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
            "",
        );
        assert_eq!(km.prefix_pending(), None);
    }

    #[test]
    fn leader_and_ctrl_arrows() {
        let mut km = Keymap::default();
        let space = KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE);
        assert!(matches!(km.handle(Mode::Normal, space, ""), Outcome::None));
        assert!(km.leader_pending());
        let v = KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE);
        let Outcome::Actions(a) = km.handle(Mode::Normal, v, "") else {
            panic!()
        };
        assert_eq!(a, vec![Split(SplitDir::Vertical)]);
        assert!(!km.leader_pending());
        assert_eq!(n(" x"), vec![CloseView]);
        assert_eq!(n(" q"), vec![]);
        assert_eq!(n("r"), vec![]); // waits for the replacement char
        let mut km2 = Keymap::default();
        let key = |c| KeyEvent::new(c, KeyModifiers::NONE);
        for c in [KeyCode::Char(' '), KeyCode::Char('z')] {
            km2.handle(Mode::Normal, key(c), "");
        }
        for (code, d) in [
            (KeyCode::Right, Direction::Right),
            (KeyCode::Down, Direction::Down),
        ] {
            let Outcome::Actions(a) = km2.handle(Mode::Normal, key(code), "") else {
                panic!()
            };
            assert_eq!(a, vec![Resize(d)]);
        }
        let Outcome::Actions(a) = km2.handle(Mode::Normal, key(KeyCode::Esc), "") else {
            panic!()
        };
        assert!(a.is_empty());
        let Outcome::Actions(a) = km2.handle(Mode::Normal, key(KeyCode::Right), "") else {
            panic!()
        };
        assert_eq!(a, vec![Move(Motion::Right)]); // back to normal keys

        let ctrl_left = KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL);
        for mode in [Mode::Normal, Mode::Insert, Mode::Tree, Mode::Problems] {
            let Outcome::Actions(a) = km.handle(mode, ctrl_left, "") else {
                panic!()
            };
            assert_eq!(a, vec![FocusDirection(Direction::Left)]);
        }
    }

    #[test]
    fn terminal_keys() {
        let mut km = Keymap::default();
        let alt = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT);
        for mode in [Mode::Normal, Mode::Insert, Mode::Tree, Mode::Terminal] {
            assert!(matches!(km.handle(mode, alt('h'), ""), Outcome::Submit(s) if s == "terminal"));
            assert!(matches!(km.handle(mode, alt('c'), ""), Outcome::Submit(s) if s == "claude"));
        }
        // In the terminal, keys go to the program (Esc and Ctrl-arrows too)...
        for key in [
            KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL),
            KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE),
        ] {
            assert!(
                matches!(km.handle(Mode::Terminal, key, ""), Outcome::TerminalKey(k) if k == key)
            );
        }
        // ...except Ctrl-Up (back to the text) and Alt-Up/Down (resize).
        let Outcome::Actions(a) = km.handle(
            Mode::Terminal,
            KeyEvent::new(KeyCode::Up, KeyModifiers::CONTROL),
            "",
        ) else {
            panic!()
        };
        assert_eq!(a, vec![FocusDirection(Direction::Up)]);
        let Outcome::Actions(a) = km.handle(
            Mode::Terminal,
            KeyEvent::new(KeyCode::Down, KeyModifiers::ALT),
            "",
        ) else {
            panic!()
        };
        assert_eq!(a, vec![Resize(Direction::Down)]);
    }

    #[test]
    fn search_submit() {
        let mut km = Keymap::default();
        let out = km.handle(
            Mode::Search,
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            "foo",
        );
        let Outcome::Actions(a) = out else { panic!() };
        assert_eq!(a, vec![SetMode(Mode::Normal), Search("foo".into())]);
    }

    #[test]
    fn popup_keys() {
        let km = Keymap::default();
        let key = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        let mut hover = Popup {
            kind: PopupKind::Hover,
            ..Default::default()
        };
        let menu = Popup::default();
        // Unfocused: only K (in normal mode, nothing pending) is taken.
        assert_eq!(
            km.popup_key(&hover, Mode::Normal, key('K')),
            Some(vec![PopupFocus])
        );
        assert_eq!(km.popup_key(&hover, Mode::Normal, key('j')), None);
        assert_eq!(km.popup_key(&hover, Mode::Insert, key('K')), None);
        assert_eq!(km.popup_key(&menu, Mode::Normal, key('K')), None);
        let mut pending = Keymap::default();
        pending.handle(Mode::Normal, key('d'), "");
        assert_eq!(pending.popup_key(&hover, Mode::Normal, key('K')), None);

        hover.focused = true;
        let k = |e| km.popup_key(&hover, Mode::Normal, e);
        assert_eq!(k(key('j')), Some(vec![PopupScroll(1)]));
        assert_eq!(
            k(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)),
            Some(vec![PopupScroll(-1)])
        );
        assert_eq!(k(ctrl('d')), Some(vec![PopupHalfPage(1)]));
        assert_eq!(k(ctrl('u')), Some(vec![PopupHalfPage(-1)]));
        assert_eq!(k(key('g')), Some(vec![PopupTop]));
        assert_eq!(k(key('G')), Some(vec![PopupBottom]));
        assert_eq!(k(key('K')), Some(vec![PopupClose]));
        assert_eq!(k(key('q')), Some(vec![PopupClose]));
        assert_eq!(
            k(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            Some(vec![PopupClose])
        );
        // Anything else is swallowed, not passed to the text.
        assert_eq!(k(key('x')), Some(vec![]));
    }
}
