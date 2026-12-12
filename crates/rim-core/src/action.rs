use crate::mode::Mode;

/// A cursor movement. Motions are reused by operators (e.g. `d` + motion) later.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
    LineStart,
    /// First non-blank character of the line (`^`).
    LineFirstNonBlank,
    LineEnd,
    WordForward,
    WordBackward,
    FileStart,
    FileEnd,
    PageUp,
    PageDown,
}

/// Everything the editor state can be asked to do. The keymap (in the `rim`
/// binary) turns keys into `Action`s; `Editor::apply` executes them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Move(Motion),
    SetMode(Mode),

    // --- text editing ---
    InsertChar(char),
    InsertNewline,
    /// `o` / `O`: open a new line below/above and enter insert mode.
    OpenLineBelow,
    OpenLineAbove,
    DeleteBackward,
    DeleteForward,
    DeleteLine,
    Undo,
    Redo,

    // --- command line (`:`) ---
    CommandInput(char),
    CommandBackspace,
    CommandCancel,

    // --- files / lifecycle ---
    Save,
    SaveAs(std::path::PathBuf),
    Quit {
        force: bool,
    },
}
