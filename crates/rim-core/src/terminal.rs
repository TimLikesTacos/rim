//! The terminal panel at the bottom (Alt-h: a shell, Alt-c: Claude).
//!
//! The processes and their terminal emulation live in the app (`rim-rust`);
//! the editor only keeps what the panel shows: which session, its size and
//! a snapshot of its screen as plain cells, which the UI draws.

/// What runs in a terminal session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TerminalKind {
    /// The user's `$SHELL`.
    #[default]
    Shell,
    /// The `claude` CLI.
    Claude,
}

impl TerminalKind {
    pub const ALL: [Self; 2] = [Self::Shell, Self::Claude];

    pub fn label(self) -> &'static str {
        match self {
            Self::Shell => "shell",
            Self::Claude => "claude",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TermColor {
    #[default]
    Default,
    /// One of the 256 indexed colours.
    Indexed(u8),
    Rgb(u8, u8, u8),
}

/// One screen cell.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct TermCell {
    /// The grapheme drawn here; empty for a blank cell.
    pub text: String,
    pub fg: TermColor,
    pub bg: TermColor,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
    /// The right half of a wide char (drawn by the cell before it).
    pub continuation: bool,
}

/// What a terminal session shows right now.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct TermScreen {
    pub rows: Vec<Vec<TermCell>>,
    /// (row, col), if the program shows its cursor.
    pub cursor: Option<(u16, u16)>,
    /// Rows scrolled back into history (0 = live).
    pub scrollback: usize,
}

/// The bottom terminal panel's view state.
#[derive(Debug, Clone, Default)]
pub struct TerminalPanel {
    pub visible: bool,
    /// The session shown.
    pub kind: TerminalKind,
    /// Sessions running (for the panel's tabs).
    pub running: Vec<TerminalKind>,
    pub screen: TermScreen,
    /// Height chosen by resizing (header included); None for the default.
    pub size: Option<u16>,
    /// Rows of terminal (header excluded), set by the UI each frame.
    pub rows: usize,
}
