use crate::mode::Mode;

/// A cursor movement. Motions are also the targets of operators
/// (`Delete`, `Change`, `Yank`).
///
/// With an operator, `Up`/`Down`/`PageUp`/`PageDown`/`FileStart`/`FileEnd`/
/// `GotoLine` are linewise, `LineEnd` and `WordEnd` include the target char,
/// and the rest are exclusive (like vim).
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
    /// End of the current/next word (`e`).
    WordEnd,
    /// Go to a zero-based line, cursor on its first non-blank (`5G` = `GotoLine(4)`).
    GotoLine(usize),
}

/// Everything the editor state can be asked to do. The keymap (in the `rim`
/// binary) turns keys into `Action`s; `Editor::apply` executes them.
///
/// Every `apply` call is at most one undo step, except that a whole insert
/// session (entering insert mode until leaving it) is merged into one.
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
    /// `x` in normal mode (fills the register), `Del` in insert mode.
    DeleteForward,
    /// `dd`. Fills the register (linewise).
    DeleteLine,
    Undo,
    Redo,

    // --- operators and the (single, unnamed) register ---
    /// `d{motion}`.
    Delete(Motion),
    /// `c{motion}`: delete, then insert mode. `cw` acts like `ce`, as in vim.
    Change(Motion),
    /// `y{motion}`.
    Yank(Motion),
    /// `yy`.
    YankLine,
    /// `cc` / `S`: replace the line's text, keeping its indent.
    ChangeLine,
    /// `p`: after the cursor (charwise) or below the line (linewise).
    PasteAfter,
    /// `P`: before the cursor (charwise) or above the line (linewise).
    PasteBefore,
    /// Text pasted from the terminal (system clipboard): inserted at the
    /// cursor as is, no auto-indent. One undo step.
    PasteText(String),

    // --- visual mode (enter with `SetMode(Mode::Visual | Mode::VisualLine)`) ---
    /// `d` / `x` in visual mode.
    VisualDelete,
    /// `y` in visual mode.
    VisualYank,
    /// `c` / `s` in visual mode.
    VisualChange,

    /// Run an action `n` times as one undo step (`3j`, `5dd`, `2dw`).
    /// For operators the count applies to the motion / number of lines, so
    /// the register gets everything (`5dd` then `p` pastes all 5 lines).
    Repeat(usize, Box<Action>),

    // --- search ---
    /// `/pattern<Enter>`: plain substring search forward, wrapping. An empty
    /// pattern reuses the last one.
    Search(String),
    /// `n`
    SearchNext,
    /// `N`
    SearchPrev,

    // --- diagnostics ---
    /// Jump to the next diagnostic in this file (wrapping) and show its message.
    NextDiagnostic,
    PrevDiagnostic,
    /// Next / previous compiler error or failing test, across all files.
    NextError,
    PrevError,
    /// Resize mode was entered (Space z): show how it works.
    ResizeStart,
    /// Resize the focused split, or the tree / problems panel when focused:
    /// Right/Up grow, Left/Down shrink (by one cell).
    Resize(crate::layout::Direction),
    /// `r{char}`: replace the char under the cursor (with a count, that
    /// many chars).
    ReplaceChar(char),

    // --- command line (`:`) ---
    CommandInput(char),
    CommandBackspace,
    CommandCancel,

    // --- files / lifecycle ---
    Save,
    SaveAs(std::path::PathBuf),
    /// Close the split, or quit rim if it's the last one.
    Quit {
        force: bool,
    },
    /// Quit rim, whatever the splits.
    QuitAll {
        force: bool,
    },
    /// Save every modified open file (`:wa`).
    SaveAll,
    /// Open a file, or switch to it if it's already open (`:e path`).
    OpenFile(std::path::PathBuf),
    /// Switch to the previously active file (Ctrl-^).
    AlternateFile,

    // --- file tree sidebar ---
    /// Closed: open and focus. Open: focus. Focused: close.
    ToggleTree,
    /// Show the tree (if hidden) and focus it.
    FocusTree,
    TreeMove(isize),
    TreeFirst,
    TreeLast,
    /// Open the selected file, or expand/collapse the selected directory.
    TreeOpen,
    /// Collapse the selected directory, or jump to its parent.
    TreeCollapse,
    /// Re-read the directory from disk.
    TreeRefresh,
    /// Start a file operation on the selected entry: the command line is
    /// filled in (`:new dir/`, `:mv a b`, `:cp a b`, `:rm a`) to finish
    /// and confirm with Enter.
    TreeFileOp(TreeFileOp),

    // --- fuzzy file search (in the sidebar) ---
    FindStart,
    FindInput(char),
    /// Delete a char; on an empty query, cancel.
    FindBackspace,
    FindMove(isize),
    /// Open the selected result.
    FindOpen,
    FindCancel,

    // --- completion (insert mode, while the list is open) ---
    /// Tab: insert the selected suggestion.
    CompletionAccept,
    /// Ctrl-n / Ctrl-p, arrows: move the selection (wraps).
    CompletionMove(isize),
    /// Esc: close the list, stay in insert mode.
    CompletionClose,
    /// Late edits of a picked suggestion (its auto-import), from the server.
    CompletionEdits(Vec<crate::textedit::TextEdit>),

    /// Show / hide inferred types inline (`:inlays`, Space i).
    ToggleInlayHints,

    // --- problems panel ---
    /// The full text of a problem (`Space d`: on the cursor line; `K` in
    /// the problems panel: the selected one), in a scrollable box.
    ShowProblemDetail,
    /// Closed: open and focus. Open: focus. Focused: close.
    ToggleProblems,
    ProblemsMove(isize),
    ProblemsFirst,
    ProblemsLast,
    /// Jump to the selected problem's file and position.
    ProblemsOpen,
    /// Select a row by index (mouse clicks).
    ProblemsSelect(usize),
    TreeSelect(usize),
    FindSelect(usize),

    // --- splits ---
    /// Split the active view; the new one shows the same file and gets focus.
    Split(crate::layout::SplitDir),
    /// Close the active view (the file stays open).
    CloseView,
    FocusView(usize),
    /// Ctrl-arrows: the neighbouring view (or tree / problems panel).
    FocusDirection(crate::layout::Direction),
    /// Scroll the active view (mouse wheel), keeping the cursor visible.
    ScrollView(isize),
    /// Put the cursor somewhere (mouse click).
    SetCursor(crate::buffer::Position),
    /// Open the `:` line with some text already typed.
    CommandPrefill(String),
    /// Apply edits to files (open or not): a rust-analyzer rename.
    /// Files are changed in memory; save with `:wa`.
    ApplyEdits(Vec<crate::textedit::FileEdit>),
    /// Make this the active location list (search results, references).
    ShowLocations(crate::location::LocationList),

    // --- search / locations (and rustfmt) ---
    /// `]q`: jump to the next location of the active list (wrapping); the
    /// first press goes to the selected one if the cursor isn't on it.
    LocationNext,
    /// `[q`: like `LocationNext`, backwards.
    LocationPrev,
    /// Esc in the bottom panel: drop the active location list (the panel
    /// shows problems again). With no list, back to the text.
    CloseLocations,
    /// Replace an open file's text with its formatted version (rustfmt
    /// output: whole-file content, final line ending included). Only the
    /// changed lines are touched; one undo step; a no-op if unchanged.
    Formatted {
        path: std::path::PathBuf,
        text: String,
    },

    // --- Popup (hover docs focused with a second `K`) ---
    /// Send keys to the popup so they scroll it.
    PopupFocus,
    /// Scroll by display rows (negative = up).
    PopupScroll(isize),
    /// Scroll by half the popup's height (Ctrl-d = 1, Ctrl-u = -1).
    PopupHalfPage(isize),
    PopupTop,
    PopupBottom,
    PopupClose,

    // --- Command line: substitution ---
    /// `:s/old/new/` over a range of lines (one undo step).
    Substitute(crate::substitute::Substitute),
    /// `:` in visual mode: leave it and open the command line with the
    /// selected lines as the range (`12,20`).
    VisualCommandLine,

    // --- LSP navigation ---
    /// Open a file (if needed) and put the cursor somewhere: go to
    /// definition. Recorded in the jump list.
    GotoLocation(std::path::PathBuf, crate::buffer::Position),
    /// Ctrl-o: back to where the last jump started.
    JumpBack,
    /// Tab / Ctrl-i: forward again after `JumpBack`.
    JumpForward,

    // --- folding brace blocks (see `crate::fold`) ---
    /// `za`: open the fold on the cursor line, or close the block around it.
    FoldToggle,
    /// `zc`: close the block the cursor is in (or opens on its line).
    FoldClose,
    /// `zo`: open the fold on the cursor line.
    FoldOpen,
    /// `zM`: close every block.
    FoldCloseAll,
    /// `zR`: open every fold.
    FoldOpenAll,

    // --- spelling (misspellings are found by the app) ---
    /// `]s` / `[s`: the next / previous misspelled word in this file.
    NextMisspelling,
    PrevMisspelling,
    /// Replace `start..end` of the active file with `text` (picking a
    /// spelling suggestion). One undo step.
    ReplaceText {
        start: crate::buffer::Position,
        end: crate::buffer::Position,
        text: String,
    },

    // --- notes on lines (see `note.rs`) ---
    /// `Space n`: `:note ` with the cursor line's note to edit.
    EditNote,
    /// `:note <text>`: put a note on the cursor line; empty removes it.
    SetNote(String),
    /// `]n` / `[n`: the next / previous note in this file.
    NextNote,
    PrevNote,
    /// `:notes`: every note in the project, as a location list.
    ListNotes,
}

/// File operations started from the tree (see [`Action::TreeFileOp`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeFileOp {
    /// `a`: a new file (or directory, ending in `/`) next to the selection.
    Add,
    /// `r`: rename / move.
    Rename,
    /// `c`: copy.
    Copy,
    /// `d`: delete (to the trash).
    Delete,
}
