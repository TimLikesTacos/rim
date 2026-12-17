use ropey::Rope;

use crate::action::{Action, Motion};
use crate::buffer::{Buffer, Position};
use crate::config::Config;
use crate::diagnostic::{Diagnostic, DiagnosticSource, Severity, TestSummary};
use crate::layout::{Area, Layout};
use crate::mode::Mode;
use crate::tree::FileTree;

mod completion;
mod detail;
mod files;
mod folds;
mod format;
mod jumps;
mod locations;
mod notes;
mod substitute;
mod views;
use views::RESIZE_HINT;
pub use views::ViewInfo;

/// One indent level. Rust-only editor, so this is hardcoded (rustfmt default).
const INDENT: &str = "    ";
const INDENT_WIDTH: usize = INDENT.len();

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MessageKind {
    Info,
    Error,
}

/// One-line message shown in the bottom bar.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Message {
    pub text: String,
    pub kind: MessageKind,
}

/// The unnamed register filled by deletes and yanks.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Register {
    /// Line endings are always `\n` here; they are converted on paste.
    /// Linewise text ends with `\n`.
    pub text: String,
    /// Whole lines (`dd`, `yy`, `V`) rather than a run of chars.
    pub linewise: bool,
}

/// Buffer state saved for undo/redo. Ropes share structure, so these are cheap.
#[derive(Debug, Clone)]
struct Snapshot {
    text: Rope,
    cursor: Position,
    version: u64,
}

/// Text an operator acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Range {
    /// Half-open char range, start <= end.
    Chars(Position, Position),
    /// Inclusive line range, first <= last.
    Lines(usize, usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Delete,
    Change,
    Yank,
}

/// A floating box over the text. Any key closes it, unless it is focused
/// (`K` on open hover docs), in which case keys scroll it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Popup {
    pub title: String,
    pub lines: Vec<String>,
    pub kind: PopupKind,
    /// First visible display row (after wrapping).
    pub scroll: usize,
    /// Keys go to the popup (scrolling) instead of closing it.
    pub focused: bool,
    /// Display rows of the whole content and rows visible at once, set by
    /// the UI each frame; scrolling is clamped to them.
    pub rows: usize,
    pub height: usize,
}

impl Popup {
    /// Largest useful `scroll`: the last row at the bottom of the box.
    pub fn max_scroll(&self) -> usize {
        self.rows.saturating_sub(self.height)
    }

    /// Scroll by `n` display rows (negative = up), within bounds.
    pub fn scroll_by(&mut self, n: isize) {
        self.scroll = self.scroll.saturating_add_signed(n).min(self.max_scroll());
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum PopupKind {
    /// Key hints (leader menu), bottom-right corner.
    #[default]
    Menu,
    /// Docs for the symbol under the cursor, next to the cursor.
    Hover,
    /// The full text of a problem (rustc's rendered error, a failing
    /// test's output): a big box over the text.
    Detail,
}

/// The problems panel at the bottom. Its contents are
/// [`Editor::problems_list`]; this is just view state.
#[derive(Debug, Default)]
pub struct ProblemsPanel {
    pub visible: bool,
    pub selected: usize,
    /// First visible row.
    pub scroll: usize,
    /// Rows available for problems, set by the UI each frame.
    pub height: usize,
}

impl ProblemsPanel {
    /// Keep selection valid for `len` problems and inside the window.
    pub fn clamp(&mut self, len: usize) {
        self.selected = self.selected.min(len.saturating_sub(1));
        let h = self.height.max(1);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + h {
            self.scroll = self.selected + 1 - h;
        }
        self.scroll = self.scroll.min(len.saturating_sub(h));
    }
}

/// Per-file state for an open file that isn't the active one. The active
/// file's state lives directly on `Editor` (buffer, cursor, ...) and is swapped
/// with one of these when switching files.
#[derive(Debug)]
struct Document {
    /// Stable id; views refer to documents by it.
    id: usize,
    buffer: Buffer,
    cursor: Position,
    desired_col: usize,
    scroll: usize,
    undo_stack: Vec<Snapshot>,
    redo_stack: Vec<Snapshot>,
}

impl Document {
    fn new(buffer: Buffer, id: usize) -> Self {
        Self {
            id,
            buffer,
            cursor: Position::default(),
            desired_col: 0,
            scroll: 0,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }
}

/// All editor state. One visible file at a time; other open files are kept
/// in the background with their cursor and undo history.
#[derive(Debug)]
pub struct Editor {
    pub buffer: Buffer,
    pub cursor: Position,
    /// Column the cursor "wants" when moving vertically through short lines.
    pub desired_col: usize,
    pub mode: Mode,
    /// Text typed after `:` (without the colon).
    pub command_line: String,
    /// Suggestions while typing (insert mode), if open.
    pub completion: Option<crate::completion::Completion>,
    /// Buffer version at which the list was accepted or dismissed: don't
    /// pop it up again until the text changes.
    pub completion_quiet: Option<u64>,
    /// A picked suggestion whose other edits (an auto-import) the server
    /// still has to send: its opaque data, for the app to ask for.
    pub completion_resolve: Option<String>,
    /// Show inferred types inline (`:inlays`, Space i).
    pub inlay_hints: bool,
    /// The mode to go back to when the command line is done: the tree, if
    /// it was opened from there (so file operations keep you in the tree).
    pub command_return: Mode,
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
    /// The unnamed register (`None` until something is deleted or yanked).
    pub register: Option<Register>,
    /// Last search pattern, for `n` / `N`.
    pub last_search: Option<String>,
    /// Where visual mode started; the selection spans anchor..=cursor.
    pub visual_anchor: Position,
    undo_stack: Vec<Snapshot>,
    redo_stack: Vec<Snapshot>,
    /// State before the current not-yet-committed undo step (an insert session).
    pending_undo: Option<Snapshot>,
    should_quit: bool,
    /// Other open files, least recently used first.
    hidden: Vec<Document>,
    /// The file tree sidebar.
    pub tree: FileTree,
    /// Where to return after a fuzzy search: (tree was visible, mode).
    find_return: (bool, Mode),
    /// The problems panel (errors/warnings/test failures across the project).
    pub problems: ProblemsPanel,
    /// Totals from the last `cargo test` run.
    pub test_summary: Option<TestSummary>,
    /// Re-running check/clippy/test whenever project files change.
    pub watching: bool,
    /// Id of the active document (the one in `buffer`).
    pub doc_id: usize,
    next_doc_id: usize,
    /// Saved state per view id (the active view's entry is stale).
    views: Vec<views::ViewSlot>,
    /// How views are split on screen.
    pub layout: Layout,
    pub active_view: usize,
    /// Screen area for all views, set by the UI each frame.
    text_area: Area,
    /// Rows the file tree sidebar has, set by the UI each frame.
    pub sidebar_height: usize,
    /// Floating box (leader menu, hover docs), if one is open.
    pub popup: Option<Popup>,
    /// rust-analyzer is starting or indexing (status line spinner).
    pub lsp_busy: bool,
    /// Current git branch of the project, for the status line.
    pub git_branch: Option<String>,
    /// Sidebar width / problems panel height chosen by resizing (the UI
    /// keeps them within the screen); None for the default size.
    pub tree_width: Option<u16>,
    pub problems_size: Option<u16>,
    /// The active location list (search results, references), if any.
    pub locations: Option<crate::location::LocationList>,
    /// First visible row of the location list in the bottom panel.
    pub locations_scroll: usize,
    /// Where jumps started, for Ctrl-o / Tab.
    jumps: jumps::JumpList,
    /// Misspelled words per document id, found by the app (spell checking
    /// needs a dictionary, which lives outside the core).
    pub misspellings: std::collections::HashMap<usize, Vec<crate::highlight::Misspelling>>,
    /// Spell checking on (`:spell` toggles it).
    pub spell_check: bool,
    /// The terminal panel (shell / Claude) at the bottom.
    pub terminal: crate::terminal::TerminalPanel,
    /// The project's notes file, once loaded (see [`Self::set_note_store`]).
    note_store: Option<crate::note::NoteStore>,
}

impl Editor {
    pub fn new(buffer: Buffer, config: Config) -> Self {
        Self {
            buffer,
            cursor: Position::default(),
            desired_col: 0,
            mode: Mode::Normal,
            command_line: String::new(),
            command_return: Mode::Normal,
            inlay_hints: true,
            completion: None,
            completion_quiet: None,
            completion_resolve: None,
            message: None,
            diagnostics: Vec::new(),
            checks_running: Vec::new(),
            config,
            scroll: 0,
            view_height: 1,
            register: None,
            last_search: None,
            visual_anchor: Position::default(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            pending_undo: None,
            should_quit: false,
            hidden: Vec::new(),
            tree: FileTree::default(),
            find_return: (false, Mode::Normal),
            problems: ProblemsPanel::default(),
            test_summary: None,
            watching: false,
            doc_id: 0,
            next_doc_id: 1,
            views: vec![views::ViewSlot {
                doc_id: 0,
                cursor: Position::default(),
                desired_col: 0,
                scroll: 0,
            }],
            layout: Layout::default(),
            active_view: 0,
            text_area: Area::new(0, 0, 80, 24),
            sidebar_height: 1,
            popup: None,
            lsp_busy: false,
            git_branch: None,
            tree_width: None,
            problems_size: None,
            locations: None,
            locations_scroll: 0,
            jumps: jumps::JumpList::default(),
            misspellings: std::collections::HashMap::new(),
            spell_check: true,
            terminal: crate::terminal::TerminalPanel::default(),
            note_store: None,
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

    /// The visual selection, normalized so start <= end, with an *inclusive*
    /// end. `None` outside visual modes. In `Mode::VisualLine` the start col
    /// is 0 and the end col is the last char of the line; the UI should
    /// highlight whole lines (including empty ones) in that mode.
    pub fn selection(&self) -> Option<(Position, Position)> {
        let (a, b) = ordered(self.visual_anchor, self.cursor);
        match self.mode {
            Mode::Visual => Some((a, b)),
            Mode::VisualLine => Some((
                Position::new(a.line, 0),
                Position::new(b.line, self.buffer.line_len(b.line).saturating_sub(1)),
            )),
            _ => None,
        }
    }

    pub fn apply(&mut self, action: Action) {
        let jump_from = self.jump_origin(&action);
        if is_history(&action) {
            self.commit_pending_undo();
            self.exec(action);
        } else {
            let before = self.pending_undo.take().unwrap_or_else(|| self.snapshot());
            self.exec(action);
            if self.mode == Mode::Insert {
                // Keep collecting until insert mode is left.
                self.pending_undo = Some(before);
            } else {
                self.push_undo(before);
            }
        }
        if let Some(from) = jump_from {
            self.record_jump(from);
        }
        self.refilter_completion();
        self.reveal_cursor();
        self.scroll_to_cursor();
    }

    fn exec(&mut self, action: Action) {
        match action {
            Action::Move(m) => self.move_cursor(m),
            Action::SetMode(m) => self.set_mode(m),

            // Search / locations: while a location list is active, the
            // bottom panel shows it and the panel's keys act on it.
            Action::ProblemsMove(n) if self.locations.is_some() => self.locations_move(n),
            Action::ProblemsFirst if self.locations.is_some() => self.locations_select(0),
            Action::ProblemsLast if self.locations.is_some() => self.locations_select(usize::MAX),
            Action::ProblemsSelect(i) if self.locations.is_some() => self.locations_select(i),
            Action::ProblemsOpen if self.locations.is_some() => self.open_selected_location(),
            // q (or Ctrl-e) in the panel closes the list before the panel.
            Action::ToggleProblems if self.locations.is_some() && self.mode == Mode::Problems => {
                self.close_locations()
            }
            Action::CloseLocations if self.locations.is_some() => self.close_locations(),
            Action::CloseLocations => self.set_mode(Mode::Normal),
            Action::LocationNext => self.location_step(true),
            Action::LocationPrev => self.location_step(false),
            Action::Formatted { path, text } => self.apply_formatted(&path, &text),

            Action::InsertChar(c) => self.insert_char(c),
            Action::InsertNewline => self.insert_newline(),
            Action::OpenLineBelow => {
                let line = self.buffer.line_string(self.cursor.line);
                let mut indent = leading_ws(&line).to_string();
                if opens_block(&line) {
                    indent.push_str(INDENT);
                }
                let end = Position::new(self.cursor.line, line.chars().count());
                let eol = self.buffer.line_ending();
                self.buffer.insert(end, &format!("{eol}{indent}"));
                self.cursor = Position::new(self.cursor.line + 1, indent.chars().count());
                self.set_mode(Mode::Insert);
            }
            Action::OpenLineAbove => {
                let line = self.buffer.line_string(self.cursor.line);
                let mut indent = leading_ws(&line).to_string();
                if line.trim_start().starts_with(['}', ')', ']']) {
                    indent.push_str(INDENT);
                }
                let eol = self.buffer.line_ending();
                self.buffer.insert(
                    Position::new(self.cursor.line, 0),
                    &format!("{indent}{eol}"),
                );
                self.cursor.col = indent.chars().count();
                self.set_mode(Mode::Insert);
            }
            Action::DeleteBackward => self.delete_backward(),
            Action::DeleteForward => {
                let len = self.buffer.line_len(self.cursor.line);
                if self.cursor.col < len {
                    let next = Position::new(self.cursor.line, self.cursor.col + 1);
                    if self.mode == Mode::Insert {
                        self.buffer.delete(self.cursor, next);
                    } else {
                        self.run_op(Op::Delete, Range::Chars(self.cursor, next));
                    }
                    self.clamp_cursor();
                }
            }
            Action::DeleteLine => self.line_op(Op::Delete, 1),
            Action::Undo => self.undo(),
            Action::Redo => self.redo(),

            Action::Delete(m) => self.motion_op(Op::Delete, m, 1),
            Action::Change(m) => self.motion_op(Op::Change, m, 1),
            Action::Yank(m) => self.motion_op(Op::Yank, m, 1),
            Action::YankLine => self.line_op(Op::Yank, 1),
            Action::ChangeLine => self.line_op(Op::Change, 1),
            Action::PasteAfter => self.paste(true),
            Action::PasteBefore => self.paste(false),
            Action::PasteText(text) => self.paste_text(&text),

            Action::VisualDelete => self.visual_op(Op::Delete),
            Action::VisualYank => self.visual_op(Op::Yank),
            Action::VisualChange => self.visual_op(Op::Change),

            Action::Repeat(n, inner) => self.repeat(n.max(1), *inner),

            Action::Search(pat) => {
                let pat = if pat.is_empty() {
                    match self.last_search.clone() {
                        Some(p) => p,
                        None => return self.error("no previous search pattern"),
                    }
                } else {
                    pat
                };
                self.last_search = Some(pat.clone());
                self.find(&pat, true);
            }
            Action::SearchNext | Action::SearchPrev => match self.last_search.clone() {
                Some(p) => self.find(&p, action == Action::SearchNext),
                None => self.error("no previous search pattern"),
            },

            Action::NextError => self.goto_error(true),
            Action::PrevError => self.goto_error(false),
            Action::ReplaceChar(c) => self.replace_chars(c, 1),
            Action::NextDiagnostic => self.goto_diagnostic(true),
            Action::PrevDiagnostic => self.goto_diagnostic(false),

            Action::CommandInput(c) => self.command_line.push(c),
            Action::CommandBackspace => {
                if self.command_line.pop().is_none() {
                    self.set_mode(Mode::Normal);
                }
            }
            Action::CommandCancel => self.set_mode(self.command_return),

            Action::Save => self.save(None),
            Action::SaveAs(p) => self.save(Some(p)),
            // `:q` closes the split; the last one quits rim.
            Action::Quit { force } if self.view_count() > 1 && !force => self.close_view(),
            Action::Quit { force } | Action::QuitAll { force } => {
                if force {
                    self.should_quit = true;
                } else if self.buffer.is_dirty() {
                    self.error("unsaved changes (use :q! to discard, :wq to save)");
                } else if let Some(d) = self.hidden.iter().find(|d| d.buffer.is_dirty()) {
                    let name = display_name(d.buffer.path());
                    self.error(format!(
                        "unsaved changes in {name} (use :wa to save all, :q! to discard)"
                    ));
                } else {
                    self.should_quit = true;
                }
            }
            Action::SaveAll => self.save_all(),
            Action::Split(dir) => self.split_view(dir),
            Action::CloseView => self.close_view(),
            Action::FocusView(v) => self.focus_view(v),
            Action::FocusDirection(d) => self.focus_direction(d),
            Action::ResizeStart => self.info(RESIZE_HINT),
            Action::Resize(d) => self.resize(d),
            Action::ScrollView(n) => self.scroll_view(n),
            Action::SetCursor(pos) => {
                self.cursor = self.buffer.clamp(pos);
                self.clamp_cursor();
                self.desired_col = self.cursor.col;
            }
            Action::TreeSelect(i) => {
                self.tree.selected = i.min(self.tree.entries.len().saturating_sub(1));
            }
            Action::FindSelect(i) => {
                if let Some(f) = &mut self.tree.finder {
                    f.selected = i.min(f.matches.len().saturating_sub(1));
                }
            }
            Action::ProblemsSelect(i) => {
                self.problems.selected = i.min(self.diagnostics.len().saturating_sub(1));
            }
            Action::ApplyEdits(files) => self.apply_file_edits(files),
            Action::ShowLocations(list) => self.show_locations(list),
            Action::ShowProblemDetail => self.show_problem_detail(),
            Action::CompletionAccept => self.accept_completion(),
            Action::CompletionMove(n) => {
                if let Some(c) = &mut self.completion {
                    c.move_by(n);
                }
            }
            Action::CompletionClose => self.close_completion(),
            Action::CompletionEdits(edits) => self.apply_completion_edits(&edits),
            Action::ToggleInlayHints => {
                self.inlay_hints = !self.inlay_hints;
                self.info(if self.inlay_hints {
                    "type hints on"
                } else {
                    "type hints off"
                });
            }
            Action::PopupFocus => {
                if let Some(p) = &mut self.popup {
                    p.focused = true;
                }
            }
            Action::PopupScroll(n) => {
                if let Some(p) = &mut self.popup {
                    p.scroll_by(n);
                }
            }
            Action::PopupHalfPage(n) => {
                if let Some(p) = &mut self.popup {
                    let half = (p.height / 2).max(1) as isize;
                    p.scroll_by(n * half);
                }
            }
            Action::PopupTop => {
                if let Some(p) = &mut self.popup {
                    p.scroll = 0;
                }
            }
            Action::PopupBottom => {
                if let Some(p) = &mut self.popup {
                    p.scroll = p.max_scroll();
                }
            }
            Action::PopupClose => self.popup = None,
            Action::GotoLocation(path, pos) => self.goto_location(&path, pos),
            Action::JumpBack => self.jump_back(),
            Action::JumpForward => self.jump_forward(),
            Action::FoldToggle => self.fold_toggle(),
            Action::FoldClose => self.fold_close(),
            Action::FoldOpen => self.fold_open(),
            Action::FoldCloseAll => self.fold_close_all(),
            Action::FoldOpenAll => self.fold_open_all(),
            Action::NextMisspelling => self.goto_misspelling(true),
            Action::PrevMisspelling => self.goto_misspelling(false),
            Action::ReplaceText { start, end, text } => self.replace_text(start, end, &text),
            Action::EditNote => self.edit_note(),
            Action::SetNote(text) => self.set_note(&text),
            Action::NextNote => self.goto_note(true),
            Action::PrevNote => self.goto_note(false),
            Action::ListNotes => self.list_notes(),
            Action::CommandPrefill(text) => {
                self.set_mode(Mode::Command);
                self.command_line = text;
            }
            Action::Substitute(s) => self.substitute(&s),
            Action::VisualCommandLine => {
                let (a, b) = ordered(self.visual_anchor, self.cursor);
                self.set_mode(Mode::Command);
                self.command_line = format!("{},{}", a.line + 1, b.line + 1);
            }
            Action::OpenFile(p) => self.open_file(&p),
            Action::AlternateFile => match self.hidden.pop() {
                Some(doc) => self.switch_to(doc),
                None => self.error("no other open file"),
            },

            // One key for everything: closed -> open + focus, open but
            // unfocused -> focus, focused -> close.
            Action::ToggleTree => {
                if self.tree.visible && self.mode == Mode::Tree {
                    self.tree.visible = false;
                    self.set_mode(Mode::Normal);
                } else {
                    self.focus_tree();
                }
            }
            Action::FocusTree => self.focus_tree(),
            Action::TreeMove(n) => self.tree.move_by(n),
            Action::TreeFirst => self.tree.select_first(),
            Action::TreeLast => self.tree.select_last(),
            Action::TreeCollapse => self.tree.collapse_or_parent(),
            Action::TreeRefresh => self.tree.refresh(),
            Action::TreeFileOp(op) => self.tree_file_op(op),
            Action::FindStart => {
                if self.mode != Mode::Find {
                    self.find_return = (self.tree.visible, self.mode);
                }
                self.tree.visible = true;
                self.tree.ensure_loaded();
                self.tree.start_find();
                self.set_mode(Mode::Find);
            }
            Action::FindInput(c) => self.tree.find_input(c),
            Action::FindBackspace => {
                if !self.tree.find_backspace() {
                    self.end_find();
                }
            }
            Action::FindMove(n) => self.tree.find_move(n),
            Action::FindCancel => self.end_find(),
            Action::FindOpen => {
                let path = self
                    .tree
                    .finder
                    .as_ref()
                    .and_then(|f| f.selected_match())
                    .map(|m| m.path.clone());
                match path {
                    Some(p) => {
                        self.end_find();
                        self.open_file(&p);
                        self.tree.reveal(&p);
                        self.set_mode(Mode::Normal);
                    }
                    None => self.error("no matching file"),
                }
            }
            Action::ToggleProblems => {
                if self.problems.visible && self.mode == Mode::Problems {
                    self.problems.visible = false;
                    self.set_mode(Mode::Normal);
                } else {
                    self.problems.visible = true;
                    self.set_mode(Mode::Problems);
                }
            }
            Action::ProblemsMove(n) => {
                let max = self.problems_list().len().saturating_sub(1);
                self.problems.selected = self.problems.selected.saturating_add_signed(n).min(max);
            }
            Action::ProblemsFirst => self.problems.selected = 0,
            Action::ProblemsLast => {
                self.problems.selected = self.problems_list().len().saturating_sub(1)
            }
            Action::ProblemsOpen => self.open_problem(),
            Action::TreeOpen => match self.tree.selected_entry().cloned() {
                Some(e) if e.is_dir => self.tree.toggle(self.tree.selected),
                Some(e) => {
                    self.open_file(&e.path);
                    self.set_mode(Mode::Normal);
                }
                None => {}
            },
        }
    }

    fn repeat(&mut self, n: usize, action: Action) {
        match action {
            Action::DeleteLine => self.line_op(Op::Delete, n),
            Action::YankLine => self.line_op(Op::Yank, n),
            Action::ChangeLine => self.line_op(Op::Change, n),
            Action::Delete(m) => self.motion_op(Op::Delete, m, n),
            Action::Change(m) => self.motion_op(Op::Change, m, n),
            Action::Yank(m) => self.motion_op(Op::Yank, m, n),
            Action::DeleteForward if self.mode != Mode::Insert => {
                self.motion_op(Op::Delete, Motion::Right, n);
            }
            Action::ReplaceChar(c) => self.replace_chars(c, n),
            Action::Move(Motion::GotoLine(_)) => self.exec(action),
            other => {
                for _ in 0..n {
                    self.exec(other.clone());
                }
            }
        }
    }

    fn set_mode(&mut self, mode: Mode) {
        if self.mode == Mode::Insert && mode != Mode::Insert {
            self.strip_blank_line();
            // Leaving insert mode steps back one char, like vim.
            if mode == Mode::Normal && self.cursor.col > 0 {
                self.cursor.col -= 1;
            }
        }
        if mode.is_prompt() {
            self.command_line.clear();
        }
        if mode == Mode::Command && self.mode != Mode::Command {
            self.command_return = if self.mode == Mode::Tree {
                Mode::Tree
            } else {
                Mode::Normal
            };
        }
        if mode.is_visual() && !self.mode.is_visual() {
            self.visual_anchor = self.cursor;
        }
        self.mode = mode;
        self.clamp_cursor();
        self.desired_col = self.cursor.col;
    }

    // --------------------------------------------------------------- files

    /// Inlay hints arrived for the open file at `path`, computed for buffer
    /// version `version` (dropped if it has changed since).
    pub fn set_inlays(
        &mut self,
        path: &std::path::Path,
        hints: Vec<crate::InlayHint>,
        version: u64,
    ) {
        if let Some(b) = self.buffers_mut().find(|b| b.path() == Some(path)) {
            b.set_inlays(hints, version);
        }
    }

    /// Every open file's hints may be out of date (the server changed its
    /// mind, e.g. after loading the project): ask again.
    pub fn invalidate_inlays(&mut self) {
        for b in self.buffers_mut() {
            b.invalidate_inlays();
        }
    }

    /// Paths of all open files, active one first.
    pub fn open_paths(&self) -> impl Iterator<Item = &std::path::Path> {
        std::iter::once(&self.buffer)
            .chain(self.hidden.iter().map(|d| &d.buffer))
            .filter_map(Buffer::path)
    }

    /// The identifier (letters, digits, `_`) under or right before the cursor.
    pub fn word_under_cursor(&self) -> Option<String> {
        let line: Vec<char> = self.buffer.line_string(self.cursor.line).chars().collect();
        let is_word = |c: &char| c.is_alphanumeric() || *c == '_';
        let mut col = self.cursor.col.min(line.len());
        if !line.get(col).is_some_and(is_word) && col > 0 && line.get(col - 1).is_some_and(is_word)
        {
            col -= 1;
        }
        if !line.get(col).is_some_and(is_word) {
            return None;
        }
        let start = line[..col]
            .iter()
            .rposition(|c| !is_word(c))
            .map_or(0, |i| i + 1);
        let end = line[col..]
            .iter()
            .position(|c| !is_word(c))
            .map_or(line.len(), |i| col + i);
        Some(line[start..end].iter().collect())
    }

    /// Apply edits across files. Open files change in place (one undo step
    /// each); others are opened in the background. Nothing is saved.
    fn apply_file_edits(&mut self, files: Vec<crate::textedit::FileEdit>) {
        let mut changed = 0;
        let mut count = 0;
        let mut failed = Vec::new();
        for f in files {
            let path = std::path::absolute(&f.path).unwrap_or(f.path);
            count += f.edits.len();
            if self.buffer.path() == Some(path.as_path()) {
                crate::textedit::apply(&mut self.buffer, &f.edits);
            } else if let Some(d) = self
                .hidden
                .iter_mut()
                .find(|d| d.buffer.path() == Some(path.as_path()))
            {
                d.undo_stack.push(Snapshot {
                    text: d.buffer.text().clone(),
                    cursor: d.cursor,
                    version: d.buffer.version(),
                });
                d.redo_stack.clear();
                crate::textedit::apply(&mut d.buffer, &f.edits);
            } else {
                match Buffer::open(&path) {
                    Ok(b) => {
                        let mut doc = Document::new(b, self.next_doc_id);
                        self.next_doc_id += 1;
                        crate::textedit::apply(&mut doc.buffer, &f.edits);
                        self.hidden.push(doc);
                    }
                    Err(e) => {
                        failed.push(format!("{}: {e}", path.display()));
                        continue;
                    }
                }
            }
            changed += 1;
        }
        self.clamp_cursor();
        if failed.is_empty() {
            self.info(format!(
                "{count} edit(s) in {changed} file(s), not saved yet (:wa)"
            ));
        } else {
            self.error(format!("some edits failed: {}", failed.join(", ")));
        }
    }

    /// True if any open file has unsaved changes.
    pub fn any_dirty(&self) -> bool {
        self.buffer.is_dirty() || self.hidden.iter().any(|d| d.buffer.is_dirty())
    }

    fn open_file(&mut self, path: &std::path::Path) {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        if self.buffer.path() == Some(path.as_path()) {
            return;
        }
        if let Some(i) = self
            .hidden
            .iter()
            .position(|d| d.buffer.path() == Some(path.as_path()))
        {
            let doc = self.hidden.remove(i);
            self.switch_to(doc);
            return;
        }
        if path.is_dir() {
            self.error(format!("{} is a directory", path.display()));
            return;
        }
        match Buffer::open(&path) {
            Ok(mut b) => {
                self.attach_notes(&mut b);
                let id = self.next_doc_id;
                self.next_doc_id += 1;
                self.switch_to(Document::new(b, id));
            }
            Err(e) => self.error(format!("can't open {}: {e}", path.display())),
        }
    }

    /// Make `doc` the active file; the current one goes to the background
    /// (unless it's an untouched scratch buffer, which is just dropped).
    fn switch_to(&mut self, doc: Document) {
        self.commit_pending_undo();
        if self.mode != Mode::Tree {
            self.set_mode(Mode::Normal);
        }
        self.swap_in(doc);
        let lines = self.buffer.line_count();
        let dirty = if self.buffer.is_dirty() { " [+]" } else { "" };
        self.info(format!(
            "\"{}\"{dirty} {lines} lines",
            display_name(self.buffer.path())
        ));
    }

    fn save_all(&mut self) {
        let mut failed = Vec::new();
        let mut saved = 0;
        let docs =
            std::iter::once(&mut self.buffer).chain(self.hidden.iter_mut().map(|d| &mut d.buffer));
        for b in docs.filter(|b| b.is_dirty()) {
            match b.save() {
                Ok(()) => saved += 1,
                Err(e) => failed.push(format!("{}: {e}", display_name(b.path()))),
            }
        }
        self.store_all_notes();
        if failed.is_empty() {
            self.info(format!("{saved} file(s) written"));
        } else {
            self.error(format!("save failed: {}", failed.join(", ")));
        }
    }

    /// Every diagnostic in the project, worst first: errors (compiler, then
    /// failing tests), then warnings; by file and position within each group.
    pub fn problems_list(&self) -> Vec<&Diagnostic> {
        let mut v: Vec<&Diagnostic> = self.diagnostics.iter().collect();
        let rank = |d: &Diagnostic| match (d.severity, d.source) {
            (Severity::Error, DiagnosticSource::Compiler) => 0,
            (_, DiagnosticSource::Test) => 1,
            (Severity::Error, _) => 2,
            (Severity::Warning, DiagnosticSource::Compiler) => 3,
            (Severity::Warning, _) => 4,
            _ => 5,
        };
        v.sort_by(|a, b| (rank(a), &a.path, a.start).cmp(&(rank(b), &b.path, b.start)));
        v
    }

    fn open_problem(&mut self) {
        let list = self.problems_list();
        let Some(d) = list.get(self.problems.selected) else {
            self.error("no problems");
            return;
        };
        let (path, pos, msg) = (d.path.clone(), d.start, d.message.clone());
        if !path.is_file() {
            self.error(format!("no source location: {msg}"));
            return;
        }
        self.open_file(&path);
        self.set_mode(Mode::Normal);
        self.cursor = self.buffer.clamp(pos);
        self.clamp_cursor();
        self.desired_col = self.cursor.col;
        self.info(msg.lines().next().unwrap_or_default().to_string());
    }

    /// Leave fuzzy search, restoring the tree's visibility and the mode.
    fn end_find(&mut self) {
        self.tree.finder = None;
        let (visible, mode) = self.find_return;
        self.tree.visible = visible;
        let mode = if mode == Mode::Tree && !visible {
            Mode::Normal
        } else {
            mode
        };
        self.set_mode(if mode == Mode::Find {
            Mode::Normal
        } else {
            mode
        });
    }

    fn focus_tree(&mut self) {
        self.tree.visible = true;
        self.tree.ensure_loaded();
        if let Some(p) = self.buffer.path().map(std::path::Path::to_path_buf) {
            self.tree.reveal(&p);
        }
        self.set_mode(Mode::Tree);
    }

    fn save(&mut self, path: Option<std::path::PathBuf>) {
        let res = match &path {
            Some(p) => self.buffer.save_as(p),
            None => self.buffer.save(),
        };
        match res {
            Ok(()) => {
                self.store_notes();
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

    // ---------------------------------------------------------------- undo

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.buffer.text().clone(),
            cursor: self.cursor,
            version: self.buffer.version(),
        }
    }

    fn push_undo(&mut self, before: Snapshot) {
        if self.buffer.version() != before.version {
            self.undo_stack.push(before);
            self.redo_stack.clear();
        }
    }

    fn commit_pending_undo(&mut self) {
        if let Some(before) = self.pending_undo.take() {
            self.push_undo(before);
        }
    }

    fn undo(&mut self) {
        match self.undo_stack.pop() {
            Some(snap) => {
                self.redo_stack.push(self.snapshot());
                self.restore(snap);
            }
            None => self.info("already at oldest change"),
        }
    }

    fn redo(&mut self) {
        match self.redo_stack.pop() {
            Some(snap) => {
                self.undo_stack.push(self.snapshot());
                self.restore(snap);
            }
            None => self.info("already at newest change"),
        }
    }

    fn restore(&mut self, snap: Snapshot) {
        self.buffer.restore(snap.text);
        self.mode = Mode::Normal;
        self.cursor = snap.cursor;
        self.clamp_cursor();
        self.desired_col = self.cursor.col;
    }

    // ------------------------------------------------------------- editing

    fn insert_char(&mut self, c: char) {
        let next = self.buffer.char_at(self.cursor);
        // Typing the closer that's already there (auto-inserted): step over.
        if closer_of_any(c)
            && next == Some(c)
            && self.buffer.bracket_match(self.cursor, false).is_some()
        {
            self.cursor.col += 1;
            self.desired_col = self.cursor.col;
            return;
        }
        // `}` typed on the blank line above an (auto-inserted) `}`: go past
        // that one instead, dropping the blank line.
        if closer_of_any(c) && self.cursor.line + 1 < self.buffer.line_count() {
            let line = self.buffer.line_string(self.cursor.line);
            let below = self.buffer.line_string(self.cursor.line + 1);
            let indent = leading_ws(&below).chars().count();
            if line.trim().is_empty()
                && self.cursor.col == line.chars().count()
                && below.chars().nth(indent) == Some(c)
            {
                self.buffer.delete_line(self.cursor.line);
                self.cursor.col = indent + 1;
                self.desired_col = self.cursor.col;
                return;
            }
        }
        // An opener gets its closer, unless it would wrap existing code.
        if let Some(close) = closer(c)
            && next.is_none_or(|n| n.is_whitespace() || ")]};,.".contains(n))
        {
            let mut pair = String::from(c);
            pair.push(close);
            self.buffer.insert(self.cursor, &pair);
            self.cursor.col += 1;
            self.desired_col = self.cursor.col;
            return;
        }
        // A closing bracket typed on a blank line dedents one level.
        if matches!(c, '}' | ')' | ']') {
            let line = self.buffer.line_string(self.cursor.line);
            if !line.is_empty() && line.trim().is_empty() && self.cursor.col == line.chars().count()
            {
                let keep = dedented_len(&line);
                self.buffer.delete(
                    Position::new(self.cursor.line, keep),
                    Position::new(self.cursor.line, self.cursor.col),
                );
                self.cursor.col = keep;
            }
        }
        let mut s = [0u8; 4];
        self.buffer.insert(self.cursor, c.encode_utf8(&mut s));
        self.cursor.col += 1;
        self.desired_col = self.cursor.col;
    }

    fn insert_newline(&mut self) {
        let line = self.buffer.line_string(self.cursor.line);
        let before: String = line.chars().take(self.cursor.col).collect();
        let base = leading_ws(&before).to_string();
        let mut indent = base.clone();
        // A line left blank doesn't keep its indent (the new line does).
        self.strip_blank_line();
        let eol = self.buffer.line_ending();
        let mut text = String::from(eol);
        if opens_block(&before) {
            indent.push_str(INDENT);
            text.push_str(&indent);
            // `{|}` -> the closer goes on its own line below the cursor.
            let open = before.trim_end().chars().last();
            let next = line.chars().nth(self.cursor.col);
            if matches!(
                (open, next),
                (Some('{'), Some('}')) | (Some('('), Some(')')) | (Some('['), Some(']'))
            ) {
                text.push_str(eol);
                text.push_str(&base);
            }
        } else {
            text.push_str(&indent);
        }
        self.buffer.insert(self.cursor, &text);
        self.cursor = Position::new(self.cursor.line + 1, indent.chars().count());
        self.desired_col = self.cursor.col;
    }

    fn delete_backward(&mut self) {
        let c = self.cursor;
        if c.col == 0 {
            if c.line == 0 {
                return;
            }
            // Join with the previous line, removing its whole line ending.
            let prev = Position::new(c.line - 1, self.buffer.line_len(c.line - 1));
            self.buffer.delete(prev, c);
            self.cursor = prev;
        } else if self.mode == Mode::Insert
            && let Some(open) = self.buffer.char_at(Position::new(c.line, c.col - 1))
            && closer(open).is_some()
            && self.buffer.char_at(c) == closer(open)
        {
            // `(|)`: an empty pair goes together.
            let start = Position::new(c.line, c.col - 1);
            self.buffer.delete(start, Position::new(c.line, c.col + 1));
            self.cursor = start;
        } else {
            let line = self.buffer.line_string(c.line);
            let before: String = line.chars().take(c.col).collect();
            // In leading spaces, backspace removes back to the previous indent stop.
            let to = if self.mode == Mode::Insert && before.chars().all(|ch| ch == ' ') {
                dedented_len(&before)
            } else {
                c.col - 1
            };
            let start = Position::new(c.line, to);
            self.buffer.delete(start, c);
            self.cursor = start;
        }
        self.desired_col = self.cursor.col;
    }

    /// If the cursor line is whitespace-only, empty it (vim drops unused
    /// auto-indent the same way).
    fn strip_blank_line(&mut self) {
        let l = self.cursor.line;
        let line = self.buffer.line_string(l);
        if !line.is_empty() && line.trim().is_empty() {
            self.buffer
                .delete(Position::new(l, 0), Position::new(l, line.chars().count()));
            self.cursor.col = 0;
        }
    }

    // ----------------------------------------------- operators / registers

    fn motion_op(&mut self, op: Op, m: Motion, count: usize) {
        let range = self.motion_range(op, m, count);
        self.run_op(op, range);
    }

    fn line_op(&mut self, op: Op, count: usize) {
        let first = self.cursor.line;
        // A closed fold counts as one line (taking its hidden lines along).
        let mut last = self.fold_extent(first);
        for _ in 1..count {
            let next = self.buffer.folds().next_visible(last);
            if next >= self.buffer.line_count() {
                break;
            }
            last = self.fold_extent(next);
        }
        self.run_op(op, Range::Lines(first, last));
    }

    fn visual_op(&mut self, op: Op) {
        let Some((a, b)) = self.selection() else {
            return;
        };
        let range = if self.mode == Mode::VisualLine {
            Range::Lines(a.line, b.line)
        } else {
            // Inclusive end -> exclusive; on an empty line select its line ending.
            let end = if b.col < self.buffer.line_len(b.line) {
                Position::new(b.line, b.col + 1)
            } else if b.line + 1 < self.buffer.line_count() {
                Position::new(b.line + 1, 0)
            } else {
                b
            };
            Range::Chars(a, end)
        };
        self.mode = Mode::Normal;
        self.run_op(op, range);
    }

    /// The text `count` repetitions of motion `m` cover from the cursor.
    fn motion_range(&self, op: Op, m: Motion, count: usize) -> Range {
        let c = self.cursor;
        let last = self.buffer.line_count() - 1;
        let page = self.view_height.max(1);
        let linewise = |target: usize| {
            let (a, b) = ordered(c.line, target.min(last));
            Range::Lines(a, b)
        };
        match m {
            Motion::Up => return linewise(c.line.saturating_sub(count)),
            Motion::Down => return linewise(c.line + count),
            Motion::PageUp => return linewise(c.line.saturating_sub(count * page)),
            Motion::PageDown => return linewise(c.line + count * page),
            Motion::FileStart => return linewise(0),
            Motion::FileEnd => return linewise(last),
            Motion::GotoLine(n) => return linewise(n),
            _ => {}
        }

        // `cw` on a word changes to its end, like `ce` but without skipping
        // to the next word when already on the last char.
        let on_word = self.buffer.char_at(c).is_some_and(|ch| !ch.is_whitespace());
        let m = if op == Op::Change && m == Motion::WordForward && on_word {
            Motion::WordEnd
        } else {
            m
        };
        let mut p = c;
        for i in 0..count {
            p = match m {
                Motion::WordEnd if i == 0 && op == Op::Change && on_word => self.word_end(p, false),
                Motion::WordForward => {
                    let next = self.word_forward(p);
                    // The last word on a line: stop at the end of that line.
                    if i + 1 == count && next.line > p.line {
                        Position::new(p.line, self.buffer.line_len(p.line))
                    } else {
                        next
                    }
                }
                _ => self.motion_pos(p, m),
            };
        }
        let (a, mut b) = ordered(c, p);
        if matches!(m, Motion::LineEnd | Motion::WordEnd) {
            b.col = (b.col + 1).min(self.buffer.line_len(b.line));
        }
        Range::Chars(a, b)
    }

    /// Where a charwise motion lands from `p`, without normal-mode clamping.
    fn motion_pos(&self, p: Position, m: Motion) -> Position {
        let len = self.buffer.line_len(p.line);
        match m {
            Motion::Left => Position::new(p.line, p.col.saturating_sub(1)),
            Motion::Right => Position::new(p.line, (p.col + 1).min(len)),
            Motion::LineStart => Position::new(p.line, 0),
            Motion::LineFirstNonBlank => Position::new(p.line, self.first_non_blank(p.line)),
            Motion::LineEnd => Position::new(p.line, len.saturating_sub(1)),
            Motion::WordForward => self.word_forward(p),
            Motion::WordBackward => self.word_backward(p),
            Motion::WordEnd => self.word_end(p, true),
            // Linewise motions are handled by the caller.
            _ => p,
        }
    }

    fn run_op(&mut self, op: Op, range: Range) {
        match range {
            Range::Chars(a, b) => {
                if a == b {
                    if op == Op::Change {
                        self.cursor = a;
                        self.set_mode(Mode::Insert);
                    }
                    return;
                }
                let text = self.buffer.slice_string(a, b).replace("\r\n", "\n");
                self.register = Some(Register {
                    text,
                    linewise: false,
                });
                if op != Op::Yank {
                    self.buffer.delete(a, b);
                }
                self.cursor = a;
                if op == Op::Change {
                    self.set_mode(Mode::Insert);
                }
            }
            Range::Lines(first, last) => {
                let mut text = String::new();
                for l in first..=last {
                    text.push_str(&self.buffer.line_string(l));
                    text.push('\n');
                }
                self.register = Some(Register {
                    text,
                    linewise: true,
                });
                let n = last - first + 1;
                match op {
                    Op::Yank => {
                        self.cursor.line = first;
                        if n > 2 {
                            self.info(format!("{n} lines yanked"));
                        }
                    }
                    Op::Delete => {
                        self.buffer.delete_lines(first, last);
                        let line = first.min(self.buffer.line_count() - 1);
                        self.cursor = Position::new(line, self.first_non_blank(line));
                        if n > 2 {
                            self.info(format!("{n} fewer lines"));
                        }
                    }
                    Op::Change => {
                        let indent = leading_ws(&self.buffer.line_string(first)).to_string();
                        let end = Position::new(last, self.buffer.line_len(last));
                        self.buffer.delete(Position::new(first, 0), end);
                        self.buffer.insert(Position::new(first, 0), &indent);
                        self.cursor = Position::new(first, indent.chars().count());
                        self.set_mode(Mode::Insert);
                    }
                }
            }
        }
        self.clamp_cursor();
        self.desired_col = self.cursor.col;
    }

    /// A paste from the terminal: the text goes in at the cursor exactly as
    /// it was copied (line endings made the file's own). In insert mode the
    /// cursor ends after it; otherwise on its last char.
    fn paste_text(&mut self, text: &str) {
        if self.mode.is_visual() {
            self.set_mode(Mode::Normal);
        }
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let text = match self.buffer.line_ending() {
            "\n" => text,
            eol => text.replace('\n', eol),
        };
        if text.is_empty() {
            return;
        }
        let at = self.buffer.clamp(self.cursor);
        let start = self.buffer.pos_to_char(at);
        self.buffer.insert(at, &text);
        let end = start + text.chars().count();
        let end = if self.mode == Mode::Insert {
            end
        } else {
            end - 1
        };
        self.cursor = self.buffer.char_to_pos(end);
        self.clamp_cursor();
        self.desired_col = self.cursor.col;
        self.completion = None;
        self.completion_quiet = Some(self.buffer.version());
        let lines = text.lines().count();
        if lines > 1 {
            self.info(format!("pasted {lines} lines"));
        }
    }

    fn paste(&mut self, after: bool) {
        let Some(reg) = self.register.clone() else {
            return self.error("nothing to paste");
        };
        let eol = self.buffer.line_ending();
        let text = if eol == "\n" {
            reg.text
        } else {
            reg.text.replace('\n', eol)
        };
        let line = self.cursor.line;
        if reg.linewise {
            let target = if after { line + 1 } else { line };
            if target < self.buffer.line_count() {
                self.buffer.insert(Position::new(target, 0), &text);
            } else {
                // Below the last line: move the line ending to the front.
                let body = text.strip_suffix(eol).unwrap_or(&text);
                let end = Position::new(line, self.buffer.line_len(line));
                self.buffer.insert(end, &format!("{eol}{body}"));
            }
            self.cursor = Position::new(target, self.first_non_blank(target));
        } else {
            let col = if after {
                (self.cursor.col + 1).min(self.buffer.line_len(line))
            } else {
                self.cursor.col
            };
            let start = self.buffer.pos_to_char(Position::new(line, col));
            self.buffer.insert(Position::new(line, col), &text);
            // Cursor on the last pasted char, like vim.
            let n = text.chars().count();
            self.cursor = self.buffer.char_to_pos(start + n.saturating_sub(1));
        }
        self.clamp_cursor();
        self.desired_col = self.cursor.col;
    }

    // ------------------------------------------------- search / diagnostics

    fn find(&mut self, pat: &str, forward: bool) {
        let text = self.buffer.text().to_string();
        let rope = self.buffer.text();
        let here = rope.char_to_byte(self.buffer.pos_to_char(self.cursor));
        let found = if forward {
            let start = here + text[here..].chars().next().map_or(0, char::len_utf8);
            text[start..]
                .find(pat)
                .map(|i| (start + i, false))
                .or_else(|| text.find(pat).map(|i| (i, true)))
        } else {
            text[..here]
                .rfind(pat)
                .map(|i| (i, false))
                .or_else(|| text.rfind(pat).map(|i| (i, true)))
        };
        let Some((byte, wrapped)) = found else {
            return self.error(format!("pattern not found: {pat}"));
        };
        self.cursor = self.buffer.char_to_pos(rope.byte_to_char(byte));
        self.clamp_cursor();
        self.desired_col = self.cursor.col;
        match (wrapped, forward) {
            (false, _) => self.info(format!("/{pat}")),
            (true, true) => self.info("search hit BOTTOM, continuing at TOP"),
            (true, false) => self.info("search hit TOP, continuing at BOTTOM"),
        }
    }

    /// Replace `n` chars from the cursor with `c` (nothing if the line is
    /// too short, like vim). The cursor ends on the last replaced char.
    fn replace_chars(&mut self, c: char, n: usize) {
        let pos = self.cursor;
        if pos.col + n > self.buffer.line_len(pos.line) {
            return;
        }
        self.buffer
            .delete(pos, Position::new(pos.line, pos.col + n));
        self.buffer.insert(pos, &c.to_string().repeat(n));
        self.cursor.col = pos.col + n - 1;
        self.desired_col = self.cursor.col;
    }

    /// `]e` / `[e`: the next compiler error or failing test after the cursor,
    /// in any file (ordered by file, then position), wrapping around.
    fn goto_error(&mut self, forward: bool) {
        let mut errors: Vec<&Diagnostic> = self
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error && d.path.is_file())
            .collect();
        if errors.is_empty() {
            return self.info("no errors or failing tests");
        }
        errors.sort_by(|a, b| (&a.path, a.start).cmp(&(&b.path, b.start)));
        let here = (
            self.buffer
                .path()
                .map(std::path::Path::to_path_buf)
                .unwrap_or_default(),
            self.cursor,
        );
        let key = |d: &Diagnostic| (d.path.clone(), self.reachable_in(&d.path, d.start));
        let target = if forward {
            errors.iter().find(|d| key(d) > here).or(errors.first())
        } else {
            errors
                .iter()
                .rev()
                .find(|d| key(d) < here)
                .or(errors.last())
        };
        let d = (*target.expect("non-empty")).clone();
        self.open_file(&d.path);
        self.set_mode(Mode::Normal);
        self.cursor = self.reachable(d.start);
        self.desired_col = self.cursor.col;
        // Keep the problems panel's selection on it.
        if let Some(i) = self.problems_list().iter().position(|p| **p == d) {
            self.problems.selected = i;
        }
        let first = d.message.lines().next().unwrap_or_default();
        self.error(format!("{}: {first}", d.source.label()));
    }

    /// [`Self::reachable`] for a position in the active file; positions in
    /// other files are compared as-is.
    fn reachable_in(&self, path: &std::path::Path, pos: Position) -> Position {
        if self.buffer.path() == Some(path) {
            self.reachable(pos)
        } else {
            pos
        }
    }

    fn goto_diagnostic(&mut self, forward: bool) {
        // Compare on positions the cursor can actually reach, so a diagnostic
        // past the end of a line can't trap `next` on itself.
        let mut ds: Vec<(Position, Severity, String)> = self
            .buffer_diagnostics()
            .map(|d| (self.reachable(d.start), d.severity, d.message.clone()))
            .collect();
        if ds.is_empty() {
            return self.info("no diagnostics");
        }
        ds.sort_by_key(|(p, sev, _)| (*p, *sev));
        let cur = self.cursor;
        let target = if forward {
            ds.iter().find(|d| d.0 > cur).or(ds.first())
        } else {
            ds.iter().rev().find(|d| d.0 < cur).or(ds.last())
        };
        let (pos, sev, msg) = target.cloned().expect("non-empty");
        self.cursor = pos;
        self.desired_col = pos.col;
        if sev == Severity::Error {
            self.error(msg);
        } else {
            self.info(msg);
        }
    }

    // ------------------------------------------------------------- motions

    /// Max column the cursor may sit on in the current mode.
    fn max_col(&self, line: usize) -> usize {
        let len = self.buffer.line_len(line);
        if self.mode == Mode::Insert {
            len
        } else {
            len.saturating_sub(1)
        }
    }

    fn reachable(&self, pos: Position) -> Position {
        let p = self.buffer.clamp(pos);
        Position::new(p.line, p.col.min(self.max_col(p.line)))
    }

    fn clamp_cursor(&mut self) {
        self.cursor = self.reachable(self.cursor);
    }

    fn first_non_blank(&self, line: usize) -> usize {
        leading_ws(&self.buffer.line_string(line)).chars().count()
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
            // Closed folds are stepped over as one line.
            Motion::Up => return vertical(self, self.visible_step(c.line, -1)),
            Motion::Down => return vertical(self, self.visible_step(c.line, 1)),
            Motion::PageUp => {
                let page = self.view_height.max(1) as isize;
                return vertical(self, self.visible_step(c.line, -page));
            }
            Motion::PageDown => {
                let page = self.view_height.max(1) as isize;
                return vertical(self, self.visible_step(c.line, page));
            }
            Motion::LineStart => self.cursor.col = 0,
            Motion::LineFirstNonBlank => self.cursor.col = self.first_non_blank(c.line),
            Motion::LineEnd => {
                self.cursor.col = self.max_col(c.line);
                self.desired_col = usize::MAX;
                return;
            }
            Motion::FileStart => self.cursor = Position::new(0, 0),
            Motion::FileEnd => self.cursor = Position::new(self.buffer.line_count() - 1, 0),
            Motion::GotoLine(n) => {
                let line = n.min(self.buffer.line_count() - 1);
                self.cursor = Position::new(line, self.first_non_blank(line));
            }
            Motion::WordForward => self.cursor = self.word_forward(c),
            Motion::WordBackward => self.cursor = self.word_backward(c),
            Motion::WordEnd => self.cursor = self.word_end(c, true),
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

    /// Last char of a word (`e`). With `advance`, always moves at least one
    /// char first, so repeated `e` walks from word end to word end.
    fn word_end(&self, pos: Position, advance: bool) -> Position {
        let text = self.buffer.text();
        let len = text.len_chars();
        let mut i = self.buffer.pos_to_char(pos);
        if advance {
            i += 1;
        }
        while i < len && class(text.char(i)) == CharClass::Space {
            i += 1;
        }
        if i >= len {
            return self.buffer.char_to_pos(len.saturating_sub(1));
        }
        let k = class(text.char(i));
        while i + 1 < len && class(text.char(i + 1)) == k {
            i += 1;
        }
        self.buffer.char_to_pos(i)
    }

    /// Keep the cursor inside the visible window.
    pub fn scroll_to_cursor(&mut self) {
        self.tree.scroll_to_selected(self.sidebar_height);
        self.problems.clamp(self.diagnostics.len());
        self.clamp_locations_scroll();
        if let Some(f) = &mut self.tree.finder {
            // One row of the sidebar is the query line.
            f.scroll_to_selected(self.sidebar_height.saturating_sub(1));
        }
        let h = self.view_height.max(1);
        let folds = self.buffer.folds();
        // Rows count visible lines: a closed fold is one row.
        self.scroll = folds.skip_up(self.scroll);
        let line = folds.skip_up(self.cursor.line);
        if line < self.scroll {
            self.scroll = line;
        } else if folds.visible_count(self.scroll, line) > h {
            self.scroll = self.visible_step(line, 1 - h as isize);
        }
    }
}

/// Actions that must not record an undo step themselves: undo/redo, and
/// anything that may switch the active file (a snapshot taken before the
/// switch belongs to a different buffer).
fn is_history(action: &Action) -> bool {
    match action {
        Action::Undo
        | Action::Redo
        | Action::OpenFile(_)
        | Action::AlternateFile
        | Action::SaveAll
        | Action::ToggleTree
        | Action::FocusTree
        | Action::TreeMove(_)
        | Action::TreeFirst
        | Action::TreeLast
        | Action::TreeOpen
        | Action::TreeCollapse
        | Action::TreeRefresh
        | Action::TreeFileOp(_)
        | Action::FindStart
        | Action::FindInput(_)
        | Action::FindBackspace
        | Action::FindMove(_)
        | Action::FindOpen
        | Action::FindCancel
        | Action::ToggleProblems
        | Action::ProblemsMove(_)
        | Action::ProblemsFirst
        | Action::ProblemsLast
        | Action::ProblemsOpen
        | Action::Split(_)
        | Action::CloseView
        | Action::FocusView(_)
        | Action::FocusDirection(_)
        | Action::ScrollView(_)
        | Action::TreeSelect(_)
        | Action::FindSelect(_)
        | Action::ProblemsSelect(_)
        | Action::CommandPrefill(_)
        | Action::NextError
        | Action::PrevError
        | Action::ResizeStart
        | Action::Resize(_)
        | Action::ShowLocations(_)
        | Action::VisualCommandLine
        | Action::LocationNext
        | Action::LocationPrev
        | Action::CloseLocations
        | Action::PopupFocus
        | Action::ShowProblemDetail
        | Action::ToggleInlayHints
        | Action::PopupScroll(_)
        | Action::PopupHalfPage(_)
        | Action::PopupTop
        | Action::PopupBottom
        | Action::PopupClose
        | Action::GotoLocation(..)
        | Action::JumpBack
        | Action::JumpForward
        | Action::NextMisspelling
        | Action::PrevMisspelling
        | Action::EditNote
        | Action::NextNote
        | Action::PrevNote
        | Action::ListNotes => true,
        Action::Repeat(_, inner) => is_history(inner),
        _ => false,
    }
}

fn display_name(path: Option<&std::path::Path>) -> String {
    path.and_then(|p| p.file_name())
        .map_or_else(|| "[scratch]".into(), |n| n.to_string_lossy().into_owned())
}

fn ordered<T: Ord>(a: T, b: T) -> (T, T) {
    if a <= b { (a, b) } else { (b, a) }
}

/// The closing bracket for an opening one (auto-pairs).
fn closer(open: char) -> Option<char> {
    match open {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        _ => None,
    }
}

fn closer_of_any(c: char) -> bool {
    matches!(c, ')' | ']' | '}')
}

fn leading_ws(s: &str) -> &str {
    &s[..s.len() - s.trim_start().len()]
}

/// Whether a new line after `s` should be indented one more level.
fn opens_block(s: &str) -> bool {
    s.trim_end().ends_with(['{', '(', '['])
}

/// Length (in chars) of whitespace `ws` after removing one indent level.
fn dedented_len(ws: &str) -> usize {
    let n = ws.chars().count();
    if ws.ends_with('\t') {
        n - 1
    } else {
        n.saturating_sub(1) / INDENT_WIDTH * INDENT_WIDTH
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
mod tests;
