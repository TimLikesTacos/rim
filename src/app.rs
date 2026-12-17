//! The main loop: input -> keymap -> editor, background checks -> diagnostics, draw.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use anyhow::Result;
use ratatui::crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use rim_core::TerminalKind;
use rim_core::{Action, DiagnosticSource, Editor, Mode, Popup, PopupKind, Severity};
use rim_rust::highlight::Language;
use rim_rust::lsp::{self, LspEvent, Server};
use rim_rust::search::SearchResult;
use rim_rust::terminal::Terminal;
use rim_rust::{CheckKind, CheckResult, Highlighter};
use rim_term::Hit;

use crate::commands::{self, Command, SpellCommand};
use crate::keymap::{Keymap, Outcome};
use crate::watch::Watcher;

/// Quiet time after the last file change before watch mode re-runs.
const WATCH_DEBOUNCE: Duration = Duration::from_millis(300);
/// How long to wait for input before polling background work again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// How long a file must stay unchanged before its type hints are asked for.
const INLAY_DELAY: Duration = Duration::from_millis(250);
/// Extra wait before asking again when the server failed to answer.
const INLAY_RETRY: Duration = Duration::from_secs(1);
/// How long `z`, `g`, `]` or `[` waits for its second key before the
/// choices pop up. Short enough to help, long enough not to flash on `gg`.
const PREFIX_HINT_DELAY: Duration = Duration::from_millis(500);
/// Shorter while the terminal panel shows, so its output appears promptly.
const TERMINAL_POLL_INTERVAL: Duration = Duration::from_millis(8);
/// Redraw this often while a spinner turns (it moves every 100ms).
const SPINNER_TICK: Duration = Duration::from_millis(100);

pub struct App {
    editor: Editor,
    keymap: Keymap,
    /// One incremental highlighter per document, with its language and the
    /// buffer version its spans were computed for (versions are unique
    /// across buffers).
    highlighters: HashMap<usize, (Highlighter, Language, u64)>,
    highlights: rim_term::Highlights,
    project_root: Option<PathBuf>,
    check_tx: Sender<CheckResult>,
    check_rx: Receiver<CheckResult>,
    /// Watch mode's file watcher (`:watch`).
    watcher: Option<Watcher>,
    /// When a watched file last changed, if a re-run is still pending.
    changed_at: Option<Instant>,
    /// Run the tests once the current `cargo check` comes back clean.
    test_after_check: bool,
    /// Checks asked for while the same kind was already running: they run
    /// again when it finishes, so results never lag behind the last save.
    rerun: Vec<CheckKind>,
    /// Language servers, started when a file of theirs is first shown.
    lsps: HashMap<Server, Lsp>,
    /// Servers currently starting or indexing.
    lsp_busy: HashSet<Server>,
    /// Per file: the buffer version last seen while waiting to ask for type
    /// hints, and from when to count [`INLAY_DELAY`].
    inlay_wait: HashMap<PathBuf, (u64, Instant)>,
    /// Buffer version and cursor when completion last looked (insert mode
    /// only), to tell typing from moving around.
    completion_seen: Option<(u64, rim_core::Position)>,
    /// Buffer version the last completion request was sent for.
    completion_asked: Option<u64>,
    /// When the git branch was last read (it's re-read every couple of
    /// seconds, so switching branches elsewhere shows up).
    branch_read: Option<Instant>,
    /// Project searches (`:search`) report back here.
    search_tx: Sender<SearchResult>,
    search_rx: Receiver<SearchResult>,
    /// Id of the latest search; results of older ones are dropped.
    search_id: u64,
    /// The code actions listed in the open code-action menu, and whose.
    code_action_menu: Option<(Server, Vec<lsp::CodeAction>)>,
    /// The dictionary (loads in the background at startup).
    speller: rim_rust::spell::Speller,
    /// Buffer version each document was last spell checked at.
    spelled: HashMap<usize, u64>,
    /// The open spelling menu: the word's range and its suggestions.
    spell_menu: Option<SpellMenu>,
    /// Terminal panel sessions (shell, Claude), started on first use.
    terminals: HashMap<TerminalKind, Terminal>,
    /// Screen size at the last draw (for sizing new terminal sessions).
    screen: ratatui::layout::Rect,
    /// A prefix key waiting for its second key, and since when (for the
    /// hint popup, see [`App::poll_prefix_hint`]).
    prefix_hint: Option<(char, Instant)>,
}

/// Suggestions for one misspelled word, picked by digit.
struct SpellMenu {
    start: rim_core::Position,
    end: rim_core::Position,
    version: u64,
    suggestions: Vec<String>,
}

impl App {
    pub fn new(editor: Editor, project_root: Option<PathBuf>) -> Self {
        let (check_tx, check_rx) = mpsc::channel();
        let (search_tx, search_rx) = mpsc::channel();
        Self {
            editor,
            keymap: Keymap::default(),
            highlighters: HashMap::new(),
            highlights: HashMap::new(),
            project_root,
            check_tx,
            check_rx,
            watcher: None,
            changed_at: None,
            test_after_check: false,
            rerun: Vec::new(),
            lsps: HashMap::new(),
            lsp_busy: HashSet::new(),
            inlay_wait: HashMap::new(),
            completion_seen: None,
            completion_asked: None,
            branch_read: None,
            search_tx,
            search_rx,
            search_id: 0,
            code_action_menu: None,
            speller: rim_rust::spell::Speller::load_in_background(),
            spelled: HashMap::new(),
            spell_menu: None,
            terminals: HashMap::new(),
            screen: ratatui::layout::Rect::new(0, 0, 80, 24),
            prefix_hint: None,
        }
    }

    pub fn run(mut self, terminal: &mut rim_term::Term) -> Result<()> {
        let mut last_mode = None;
        let mut dirty = true;
        let mut last_draw = Instant::now();
        loop {
            if should_draw(dirty, self.animating(), last_draw.elapsed()) {
                self.draw(terminal)?;
                dirty = false;
                last_draw = Instant::now();
                if last_mode != Some(self.editor.mode) {
                    rim_term::set_cursor_style(self.editor.mode);
                    last_mode = Some(self.editor.mode);
                }
            }
            if self.editor.should_quit() {
                return Ok(());
            }

            // Background work. Each poll says whether it changed anything
            // on screen; add new ones the same way.
            dirty |= self.poll_checks();
            dirty |= self.changed(Self::poll_search);
            dirty |= self.poll_watch();
            dirty |= self.changed(Self::poll_lsp);
            self.poll_completion();
            dirty |= self.refresh_branch();
            dirty |= self.poll_speller();
            dirty |= self.poll_terminals();
            dirty |= self.poll_prefix_hint();

            // Short timeout so background results show promptly; drawing
            // (the expensive part) only happens when something changed.
            let wait = if self.editor.terminal.visible {
                TERMINAL_POLL_INTERVAL
            } else {
                POLL_INTERVAL
            };
            if event::poll(wait)? {
                dirty |= self.on_event(event::read()?, terminal)?;
            }
        }
    }

    /// Lay out, re-highlight and draw one frame.
    fn draw(&mut self, terminal: &mut rim_term::Term) -> Result<()> {
        let size = terminal.size()?;
        let screen = ratatui::layout::Rect::new(0, 0, size.width, size.height);
        self.screen = screen;
        let regions = rim_term::regions(screen, &self.editor);
        self.editor.set_text_area(rim_term::to_area(regions.text));
        self.sync_terminal(regions.terminal);
        // While hidden, the tree would be as tall as the text area.
        self.editor.sidebar_height = regions.tree.unwrap_or(regions.text).height as usize;
        self.editor.problems.height = rim_term::problems_rows(size.height, &self.editor);
        self.editor.scroll_to_cursor();
        if let Some((rows, height)) = rim_term::popup_rows(screen, &self.editor)
            && let Some(p) = &mut self.editor.popup
        {
            (p.rows, p.height) = (rows, height);
        }
        self.refresh_highlights();
        // Ratatui writes every changed cell, then shows the cursor
        // before moving it into place. Without a synchronized update the
        // terminal can paint in between, and the cursor flickers on the
        // status line whenever its spinners redraw.
        let mut out = std::io::stdout();
        ratatui::crossterm::execute!(out, ratatui::crossterm::terminal::BeginSynchronizedUpdate)?;
        let drawn = terminal.draw(|f| rim_term::draw(f, &self.editor, &self.highlights));
        ratatui::crossterm::execute!(out, ratatui::crossterm::terminal::EndSynchronizedUpdate)?;
        drawn?;
        Ok(())
    }

    /// Something on screen animates (status line spinners).
    fn animating(&self) -> bool {
        !self.editor.checks_running.is_empty() || self.editor.lsp_busy
    }

    /// Handle one terminal event; whether it may have changed the screen.
    fn on_event(&mut self, ev: Event, terminal: &mut rim_term::Term) -> Result<bool> {
        match ev {
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                if self.completion_key(key) || self.code_action_key(key) || self.spell_menu_key(key)
                {
                    return Ok(true);
                }
                let popup_keys = self
                    .editor
                    .popup
                    .as_ref()
                    .and_then(|p| self.keymap.popup_key(p, self.editor.mode, key));
                if let Some(actions) = popup_keys {
                    for a in actions {
                        self.editor.apply(a);
                    }
                    return Ok(true);
                }
                // Any other key closes a popup (and still does its job).
                self.editor.popup = None;
                let outcome = self
                    .keymap
                    .handle(self.editor.mode, key, &self.editor.command_line);
                self.on_outcome(outcome);
                if self.keymap.leader_pending() {
                    self.editor.popup = Some(leader_popup());
                }
                self.prefix_hint = self
                    .keymap
                    .prefix_pending()
                    .filter(|_| self.editor.mode == Mode::Normal)
                    .map(|c| (c, Instant::now()));
            }
            // Mouse capture reports every movement; those change nothing.
            Event::Mouse(m) if m.kind == MouseEventKind::Moved => return Ok(false),
            Event::Mouse(m) => {
                let size = terminal.size()?;
                let screen = ratatui::layout::Rect::new(0, 0, size.width, size.height);
                self.on_mouse(m, screen);
            }
            Event::Key(_) => return Ok(false),
            Event::Paste(text) => self.on_paste(text),
            // Resize, focus: redraw to be safe.
            _ => {}
        }
        Ok(true)
    }

    /// A prefix key (`z`, `g`, ...) has waited [`PREFIX_HINT_DELAY`] for its
    /// second key: list the choices. Whether it opened the popup.
    fn poll_prefix_hint(&mut self) -> bool {
        let Some((c, since)) = self.prefix_hint else {
            return false;
        };
        if since.elapsed() < PREFIX_HINT_DELAY {
            return false;
        }
        self.prefix_hint = None;
        if self.editor.popup.is_some() {
            return false;
        }
        self.editor.popup = prefix_popup(c);
        self.editor.popup.is_some()
    }

    /// Run `poll` and say whether it changed anything drawn, for polls that
    /// don't report it themselves.
    fn changed(&mut self, poll: impl FnOnce(&mut Self)) -> bool {
        let before = self.fingerprint();
        poll(self);
        before != self.fingerprint()
    }

    /// A hash of the editor state that background work (language servers)
    /// changes: messages, popups, diagnostics, busy spinners, buffer
    /// versions. Cheap: no text is hashed.
    fn fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let e = &self.editor;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        e.message.hash(&mut h);
        e.popup.hash(&mut h);
        e.diagnostics.hash(&mut h);
        e.lsp_busy.hash(&mut h);
        e.completion.hash(&mut h);
        e.cursor.hash(&mut h);
        e.buffer.version().hash(&mut h);
        for v in e.views() {
            v.buffer.version().hash(&mut h);
            v.buffer.inlays().version().hash(&mut h);
        }
        h.finish()
    }

    /// Take finished `cargo` runs.
    fn poll_checks(&mut self) -> bool {
        let mut changed = false;
        while let Ok(result) = self.check_rx.try_recv() {
            self.on_check_result(result);
            changed = true;
        }
        changed
    }

    /// Click to focus / place the cursor / open, drag to select, wheel to scroll.
    fn on_mouse(&mut self, m: MouseEvent, screen: ratatui::layout::Rect) {
        use Action::*;
        let hit = rim_term::hit_test(screen, &self.editor, m.column, m.row);
        let actions = match (m.kind, hit) {
            (MouseEventKind::Down(MouseButton::Left), hit) => {
                self.editor.popup = None;
                match hit {
                    Hit::Tree(i) => vec![SetMode(Mode::Tree), TreeSelect(i), TreeOpen],
                    Hit::Finder(i) => vec![FindSelect(i), FindOpen],
                    Hit::Sidebar if self.editor.mode != Mode::Find => vec![SetMode(Mode::Tree)],
                    Hit::Problem(i) => {
                        vec![SetMode(Mode::Problems), ProblemsSelect(i), ProblemsOpen]
                    }
                    Hit::ProblemsPanel => vec![SetMode(Mode::Problems)],
                    Hit::ViewHeader(v) => vec![FocusView(v)],
                    Hit::Terminal => vec![SetMode(Mode::Terminal)],
                    Hit::Text { view, pos } => {
                        // A click ends a selection; dragging starts a new one.
                        let mut acts = vec![FocusView(view)];
                        if self.editor.mode.is_visual() {
                            acts.push(SetMode(Mode::Normal));
                        }
                        acts.push(SetCursor(pos));
                        // Past the end of a closed fold's header: on its
                        // `⋯ n lines` marker, which opens it.
                        let folded = self.editor.views().into_iter().any(|v| {
                            v.id == view
                                && v.buffer.folds().shown_fold(pos.line).is_some()
                                && pos.col >= v.buffer.line_len(pos.line)
                        });
                        if folded {
                            acts.push(FoldOpen);
                        }
                        acts
                    }
                    _ => vec![],
                }
            }
            (MouseEventKind::Drag(MouseButton::Left), Hit::Text { view, pos })
                if view == self.editor.active_view =>
            {
                let mut acts = vec![];
                if !self.editor.mode.is_visual() && self.editor.mode != Mode::Insert {
                    acts.push(SetMode(Mode::Visual));
                }
                acts.push(SetCursor(pos));
                acts
            }
            (MouseEventKind::ScrollDown | MouseEventKind::ScrollUp, hit) => {
                let n = if m.kind == MouseEventKind::ScrollDown {
                    3
                } else {
                    -3
                };
                match hit {
                    Hit::Tree(_) | Hit::Sidebar => vec![TreeMove(n)],
                    Hit::Finder(_) => vec![FindMove(n)],
                    Hit::Problem(_) | Hit::ProblemsPanel => vec![ProblemsMove(n)],
                    Hit::Text { view, .. } | Hit::ViewHeader(view) => {
                        vec![FocusView(view), ScrollView(n)]
                    }
                    // Wheel up goes back through the session's history.
                    Hit::Terminal => {
                        let kind = self.editor.terminal.kind;
                        if let Some(t) = self.terminals.get_mut(&kind) {
                            t.scroll(-n);
                        }
                        vec![]
                    }
                    Hit::Nothing => vec![],
                }
            }
            _ => vec![],
        };
        for a in actions {
            self.editor.apply(a);
        }
    }

    /// Re-highlight every document on screen whose text changed.
    fn refresh_highlights(&mut self) {
        let mut misspelled = Vec::new();
        for view in self.editor.views() {
            let buffer = view.buffer;
            let v = buffer.version();
            // By file name; an unsaved scratch buffer is Rust.
            let lang = match buffer.path() {
                Some(p) => Language::for_path(p),
                None => Some(Language::Rust),
            };
            let Some(lang) = lang else {
                // No grammar (or no longer one, after :saveas): plain.
                self.highlighters.remove(&view.doc_id);
                self.highlights.remove(&view.doc_id);
                self.spelled.remove(&view.doc_id);
                misspelled.push((view.doc_id, Vec::new()));
                continue;
            };
            let entry = self
                .highlighters
                .entry(view.doc_id)
                .or_insert_with(|| (Highlighter::for_language(lang), lang, u64::MAX));
            if entry.1 != lang {
                *entry = (Highlighter::for_language(lang), lang, u64::MAX);
            }
            if entry.2 != v {
                entry.2 = v;
                self.highlights
                    .insert(view.doc_id, entry.0.highlight(buffer.text()));
            }
            if self.editor.spell_check
                && self.speller.is_ready()
                && self.spelled.get(&view.doc_id) != Some(&v)
            {
                self.spelled.insert(view.doc_id, v);
                let hl = self
                    .highlights
                    .get(&view.doc_id)
                    .map_or(&[][..], Vec::as_slice);
                let words = self.speller.check(lang, buffer.text(), hl);
                misspelled.push((view.doc_id, words));
            }
        }
        for (doc, words) in misspelled {
            self.editor.misspellings.insert(doc, words);
        }
    }

    /// Take the dictionary once it has loaded; whether that changed the screen.
    fn poll_speller(&mut self) -> bool {
        match self.speller.poll() {
            Some(Ok(())) => true,
            Some(Err(e)) => {
                self.editor.error(format!("spell checking off: {e}"));
                true
            }
            None => false,
        }
    }

    fn on_outcome(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::None => {}
            Outcome::TerminalKey(key) => self.terminal_key(key),
            Outcome::Actions(actions) => {
                if matches!(self.editor.mode, Mode::Normal | Mode::Tree | Mode::Problems) {
                    self.editor.message = None;
                }
                for a in actions {
                    self.editor.apply(a);
                }
            }
            Outcome::Submit(line) => {
                let back = match self.editor.mode {
                    Mode::Command => self.editor.command_return,
                    _ => Mode::Normal,
                };
                self.editor.apply(Action::SetMode(back));
                match commands::parse(&line) {
                    Ok(cmds) => {
                        for c in cmds {
                            self.run_command(c);
                        }
                    }
                    Err(e) => self.editor.error(e),
                }
            }
        }
    }

    fn run_command(&mut self, cmd: Command) {
        match cmd {
            Command::Edit(action) => {
                let is_save = matches!(action, Action::Save | Action::SaveAs(_) | Action::SaveAll);
                if is_save {
                    self.save_formatted(action);
                } else {
                    self.editor.apply(action);
                }
                // In watch mode the watcher sees the save and runs everything.
                if is_save
                    && !self.editor.watching
                    && !self.editor.any_dirty()
                    && self.editor.config.rust.check_on_save
                {
                    self.start_check(CheckKind::Check);
                    if self.editor.config.rust.clippy.enabled {
                        self.start_check(CheckKind::Clippy);
                    }
                }
            }
            Command::Check => self.start_check(CheckKind::Check),
            Command::Clippy => self.start_check(CheckKind::Clippy),
            Command::Test => self.start_check(CheckKind::Test),
            Command::Watch => self.toggle_watch(),
            Command::Hover => self.hover(),
            Command::Rename(None) => match self.editor.word_under_cursor() {
                Some(w) => self
                    .editor
                    .apply(Action::CommandPrefill(format!("rename {w}"))),
                None => self.editor.error("no symbol under the cursor"),
            },
            Command::Rename(Some(name)) => self.rename(&name),
            Command::Fmt => self.fmt_command(),
            Command::NewPath(p) => crate::files::new_path(&mut self.editor, &p),
            Command::MovePath(a, b) => crate::files::move_path(&mut self.editor, &a, &b),
            Command::CopyPath(a, b) => crate::files::copy_path(&mut self.editor, &a, &b),
            Command::RemovePath(p) => crate::files::remove_path(&mut self.editor, &p),
            Command::Keys(filter) => match crate::help::cheat_sheet(filter.as_deref()) {
                Some(p) => self.editor.popup = Some(p),
                None => self.editor.error(format!(
                    "no key or command matches '{}'",
                    filter.unwrap_or_default()
                )),
            },
            Command::Search(query) => self.start_search(query),
            Command::Definition => self.definition(),
            Command::References => self.references(),
            Command::CodeActions => self.code_actions(),
            Command::Spell(SpellCommand::Toggle) => {
                self.editor.spell_check = !self.editor.spell_check;
                self.spelled.clear();
                if self.editor.spell_check {
                    self.editor.info("spell checking on");
                } else {
                    self.editor.misspellings.clear();
                    self.editor.info("spell checking off");
                }
            }
            Command::Spell(SpellCommand::Suggest) => self.spell_suggest(),
            Command::Terminal(kind) => self.toggle_terminal(kind),
            Command::Spell(SpellCommand::Add(word)) => self.spell_add(word),
            Command::Todo(None) => {
                let n = crate::todo::open_count();
                self.editor
                    .info(format!("{n} open todo(s) in {}", crate::todo::TODO_FILE));
            }
            Command::Todo(Some(text)) => match crate::todo::add(
                &text,
                self.editor.buffer.path(),
                self.editor.config.todo.context,
            ) {
                Ok(n) => self.editor.info(format!("todo queued ({n} open)")),
                Err(e) => self.editor.error(format!("todo: {e}")),
            },
        }
    }

    /// Run a save action, formatting `.rs` files with rustfmt first
    /// (`[rust] format_on_save`). If rustfmt fails, the file is saved anyway.
    fn save_formatted(&mut self, action: Action) {
        if !self.editor.config.rust.format_on_save {
            return self.editor.apply(action);
        }
        let is_rs = |p: &std::path::Path| p.extension().is_some_and(|e| e == "rs");
        let mut failed = None;
        match &action {
            Action::Save => {
                let path = self.editor.buffer.path().filter(|p| is_rs(p));
                if let Some(p) = path.map(PathBuf::from) {
                    failed = self.format_file(&p).err();
                }
                self.editor.apply(action);
            }
            // Save under the new name first, so the formatter sees where the
            // file lives (and a scratch buffer gets a path); then format and
            // save again if that changed anything.
            Action::SaveAs(p) if is_rs(p) => {
                self.editor.apply(action);
                if self.editor.buffer.is_dirty() {
                    return; // the save failed and said why
                }
                if let Some(p) = self.editor.buffer.path().map(PathBuf::from) {
                    failed = self.format_file(&p).err();
                    if self.editor.buffer.is_dirty() {
                        self.editor.apply(Action::Save);
                    }
                }
            }
            Action::SaveAll => {
                let dirty: Vec<PathBuf> = self
                    .editor
                    .buffers()
                    .filter(|b| b.is_dirty())
                    .filter_map(|b| b.path())
                    .filter(|p| is_rs(p))
                    .map(PathBuf::from)
                    .collect();
                for p in dirty {
                    if let Err(e) = self.format_file(&p) {
                        let name = p.file_name().unwrap_or_default().to_string_lossy();
                        failed.get_or_insert(format!("{name}: {e}"));
                    }
                }
                self.editor.apply(action);
            }
            _ => self.editor.apply(action),
        }
        let saved = self
            .editor
            .message
            .as_ref()
            .is_some_and(|m| m.kind == rim_core::MessageKind::Info);
        if let Some(why) = failed.filter(|_| saved) {
            self.editor
                .error(format!("not formatted: {why} (saved anyway)"));
        }
    }

    /// Run rustfmt on the open file at `path` and apply the result (one
    /// undo step, only if it changed).
    fn format_file(&mut self, path: &std::path::Path) -> Result<(), String> {
        let Some(buf) = self.editor.buffers().find(|b| b.path() == Some(path)) else {
            return Ok(());
        };
        let mut text = buf.text().to_string();
        if !text.is_empty() {
            text.push_str(buf.line_ending());
        }
        // A syntax error shows in the gutter at once, without waiting for
        // cargo; it goes away the next time the file formats.
        self.editor
            .diagnostics
            .retain(|d| !(d.source == DiagnosticSource::Rustfmt && d.path == path));
        let formatted = match rim_rust::fmt::format(&text, path) {
            Ok(text) => text,
            Err(e) => {
                if let Some(at) = e.at {
                    let message = e
                        .message
                        .strip_prefix("syntax error: ")
                        .unwrap_or(&e.message);
                    self.editor.diagnostics.push(rim_core::Diagnostic {
                        path: path.to_path_buf(),
                        start: at,
                        end: rim_core::Position::new(at.line, at.col + 1),
                        severity: Severity::Error,
                        source: DiagnosticSource::Rustfmt,
                        code: None,
                        message: message.to_string(),
                        detail: None,
                    });
                }
                return Err(e.message);
            }
        };
        self.editor.apply(Action::Formatted {
            path: path.to_path_buf(),
            text: formatted,
        });
        Ok(())
    }

    /// `:fmt`: format the current file without saving.
    fn fmt_command(&mut self) {
        let Some(path) = self.editor.buffer.path().map(PathBuf::from) else {
            return self.editor.error(":fmt needs a saved .rs file");
        };
        if path.extension().is_none_or(|e| e != "rs") {
            return self.editor.error(":fmt works in .rs files");
        }
        let before = self.editor.buffer.version();
        match self.format_file(&path) {
            Ok(()) if self.editor.buffer.version() == before => {
                self.editor.info("already formatted")
            }
            Ok(()) => self.editor.info("formatted"),
            Err(e) => self.editor.error(format!("not formatted: {e}")),
        }
    }

    /// `:search <text>`: search the project in the background; the results
    /// become the active location list.
    fn start_search(&mut self, query: String) {
        self.search_id += 1;
        let open: Vec<(PathBuf, String)> = self
            .editor
            .buffers()
            .filter_map(|b| Some((b.path()?.to_path_buf(), b.text().to_string())))
            .collect();
        self.editor.info(format!("searching for {query}…"));
        rim_rust::search::spawn_search(
            self.search_id,
            self.editor.tree.root.clone(),
            query,
            open,
            self.search_tx.clone(),
        );
    }

    fn poll_search(&mut self) {
        while let Ok(r) = self.search_rx.try_recv() {
            if r.id == self.search_id {
                self.editor.apply(Action::ShowLocations(r.list));
            }
        }
    }

    /// Re-read the git branch now and then; whether it changed.
    fn refresh_branch(&mut self) -> bool {
        if self
            .branch_read
            .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
        {
            return false;
        }
        self.branch_read = Some(Instant::now());
        let dir = self
            .project_root
            .clone()
            .unwrap_or_else(|| self.editor.tree.root.clone());
        let branch = crate::git::branch(&dir);
        let changed = branch != self.editor.git_branch;
        self.editor.git_branch = branch;
        changed
    }

    /// The server for `path`, started on first use. Reports (once) why it
    /// can't run.
    fn ensure_lsp(&mut self, server: Server) {
        if self.lsps.contains_key(&server) {
            return;
        }
        let root = match server {
            Server::RustAnalyzer => self.project_root.clone(),
            Server::Yaml => Some(
                self.project_root
                    .clone()
                    .unwrap_or_else(|| self.editor.tree.root.clone()),
            ),
        };
        let lsp = match root {
            None => Lsp::Failed("not inside a cargo project".into()),
            Some(root) => match lsp::Client::start(server, &root) {
                Ok(c) => {
                    self.lsp_busy.insert(server);
                    Lsp::Running(c)
                }
                Err(e) => {
                    let why = if e.kind() == std::io::ErrorKind::NotFound {
                        format!(
                            "{} isn't installed ({})",
                            server.name(),
                            server.install_hint()
                        )
                    } else {
                        format!("can't start {}: {e}", server.name())
                    };
                    self.editor.info(why.clone());
                    Lsp::Failed(why)
                }
            },
        };
        self.lsps.insert(server, lsp);
    }

    /// Keep each server's copy of the visible files current and handle
    /// whatever the servers sent back.
    fn poll_lsp(&mut self) {
        let visible: Vec<(Server, PathBuf, u64, _, bool)> = self
            .editor
            .views()
            .into_iter()
            .filter_map(|v| {
                let path = v.buffer.path()?;
                let server = lsp::Server::for_path(path)?;
                let hints_current = v.buffer.inlays().version() == Some(v.buffer.version());
                Some((
                    server,
                    path.to_path_buf(),
                    v.buffer.version(),
                    v.buffer.text().clone(),
                    hints_current,
                ))
            })
            .collect();
        for (server, ..) in &visible {
            self.ensure_lsp(*server);
        }
        for server in Server::ALL {
            let Some(Lsp::Running(client)) = self.lsps.get_mut(&server) else {
                continue;
            };
            let mut failed = None;
            for (_, path, version, text, hints_current) in visible.iter().filter(|v| v.0 == server)
            {
                if let Err(e) = client.sync(path, *version, text) {
                    failed = Some(e.to_string());
                }
                let want_hints = server == Server::RustAnalyzer
                    && self.editor.inlay_hints
                    && !hints_current
                    && client.is_ready()
                    && !client.inlay_hints_pending(path);
                if want_hints && failed.is_none() {
                    // Once the text has stayed the same for a moment.
                    let now = Instant::now();
                    let wait = self
                        .inlay_wait
                        .entry(path.clone())
                        .or_insert((*version, now));
                    if wait.0 != *version {
                        *wait = (*version, now);
                    } else if wait.1.elapsed() >= INLAY_DELAY {
                        wait.1 = now;
                        if let Err(e) = client.inlay_hints(path, *version) {
                            failed = Some(e.to_string());
                        }
                    }
                }
            }
            let events = client.poll();
            if let Some(e) = failed {
                self.lsp_died(server, format!("{}: {e}", server.name()));
                continue;
            }
            for event in events {
                self.on_lsp_event(server, event);
            }
        }
        self.editor.lsp_busy = !self.lsp_busy.is_empty();
    }

    fn on_lsp_event(&mut self, server: Server, event: LspEvent) {
        match event {
            LspEvent::Hover(Some(text)) => {
                self.editor.popup = Some(Popup {
                    title: self
                        .editor
                        .word_under_cursor()
                        .unwrap_or_else(|| "docs".into()),
                    lines: text.lines().map(String::from).collect(),
                    kind: PopupKind::Hover,
                    ..Default::default()
                });
            }
            LspEvent::Hover(None) => self.editor.info("no docs here"),
            LspEvent::Rename(files) if files.is_empty() => {
                self.editor.error("nothing to rename here")
            }
            LspEvent::Rename(files) => self.editor.apply(Action::ApplyEdits(files)),
            LspEvent::Diagnostics(path, source, diagnostics) => {
                self.editor
                    .diagnostics
                    .retain(|d| !(d.path == path && d.source == source));
                self.editor.diagnostics.extend(diagnostics);
            }
            LspEvent::Error(e) => self.editor.error(e),
            LspEvent::Busy(true) => {
                self.lsp_busy.insert(server);
            }
            LspEvent::Busy(false) => {
                self.lsp_busy.remove(&server);
                // Done loading: hints asked for meanwhile may be incomplete.
                if server == Server::RustAnalyzer {
                    self.editor.invalidate_inlays();
                }
            }
            LspEvent::InlayHints {
                path,
                version,
                hints: Some(hints),
            } => {
                self.inlay_wait.remove(&path);
                self.editor.set_inlays(&path, hints, version);
            }
            LspEvent::InlayHints {
                path, hints: None, ..
            } => {
                if let Some(wait) = self.inlay_wait.get_mut(&path) {
                    wait.1 = Instant::now() + INLAY_RETRY;
                }
            }
            LspEvent::InlayHintsStale => self.editor.invalidate_inlays(),
            LspEvent::CompletionEdits { path, edits } => {
                // Only into the file it was for, and only above the cursor
                // (a `use` line), so typing since then can't be in the way.
                let here = self.editor.buffer.path() == Some(path.as_path());
                let above = edits.iter().all(|e| e.end.line < self.editor.cursor.line);
                if here && above {
                    self.editor.apply(Action::CompletionEdits(edits));
                }
            }
            LspEvent::Completions {
                path,
                start,
                items,
                incomplete,
            } => {
                let current = self.editor.buffer.path() == Some(path.as_path());
                let version = self.editor.buffer.version();
                let dismissed = self.editor.completion_quiet == Some(version);
                if current && !dismissed {
                    self.editor.show_completions(start, items, incomplete);
                    // Typed on while waiting, and the server held some back:
                    // ask again for what's typed now.
                    let open = self.editor.completion.is_some();
                    if open && incomplete && self.completion_asked != Some(version) {
                        self.request_completion(&path);
                    }
                }
            }
            LspEvent::Exited => self.lsp_died(server, format!("{} stopped", server.name())),
            LspEvent::Definition(locations) => self.on_definition(locations),
            LspEvent::References(locations) if locations.is_empty() => {
                self.editor.info("no references found")
            }
            LspEvent::References(items) => {
                let name = self.editor.word_under_cursor().unwrap_or_default();
                self.editor
                    .apply(Action::ShowLocations(rim_core::LocationList {
                        title: format!("references to `{name}`"),
                        items,
                        selected: 0,
                    }));
            }
            LspEvent::CodeActions(actions) => self.show_code_actions(server, actions),
            LspEvent::CodeActionEdits(title, files) if files.is_empty() => {
                self.editor.info(format!("{title}: nothing to change"))
            }
            LspEvent::CodeActionEdits(_, files) => self.editor.apply(Action::ApplyEdits(files)),
        }
    }

    fn lsp_died(&mut self, server: Server, why: String) {
        self.lsps.insert(server, Lsp::Failed(why.clone()));
        self.lsp_busy.remove(&server);
        if server == Server::Yaml {
            // Stale once nothing keeps them current.
            self.editor
                .diagnostics
                .retain(|d| d.source != DiagnosticSource::Yaml);
        }
        self.editor.error(why);
    }

    /// The active file, its server's client and the cursor; or None after
    /// saying (as a message) why that isn't possible.
    fn lsp_for_active(
        &mut self,
        what: &str,
    ) -> Option<(&mut lsp::Client, PathBuf, rim_core::Position)> {
        let cursor = self.editor.cursor;
        let Some(path) = self.editor.buffer.path().map(PathBuf::from) else {
            self.editor.error(format!("{what} needs a saved file"));
            return None;
        };
        let Some(server) = Server::for_path(&path) else {
            self.editor
                .error(format!("{what} works in .rs and .yaml files"));
            return None;
        };
        self.ensure_lsp(server);
        match self.lsps.get_mut(&server) {
            Some(Lsp::Running(c)) if c.is_ready() => Some((c, path, cursor)),
            Some(Lsp::Running(_)) => {
                self.editor
                    .info(format!("{} is still starting…", server.name()));
                None
            }
            Some(Lsp::Failed(why)) => {
                let why = why.clone();
                self.editor.error(why);
                None
            }
            None => None,
        }
    }

    fn hover(&mut self) {
        let Some((client, path, pos)) = self.lsp_for_active("hover") else {
            return;
        };
        let server = client.server();
        if let Err(e) = client.hover(&path, pos) {
            self.lsp_died(server, format!("{}: {e}", server.name()));
        }
    }

    fn rename(&mut self, new_name: &str) {
        let Some((client, path, pos)) = self.lsp_for_active("rename") else {
            return;
        };
        let server = client.server();
        if let Err(e) = client.rename(&path, pos, new_name) {
            self.lsp_died(server, format!("{}: {e}", server.name()));
        }
    }

    /// `gd`.
    fn definition(&mut self) {
        let Some((client, path, pos)) = self.lsp_for_active("go to definition") else {
            return;
        };
        let server = client.server();
        if let Err(e) = client.definition(&path, pos) {
            self.lsp_died(server, format!("{}: {e}", server.name()));
        }
    }

    /// One definition: go there. Several (a trait method, a macro): list them.
    fn on_definition(&mut self, mut items: Vec<rim_core::Location>) {
        match items.len() {
            0 => self.editor.error("no definition found"),
            1 => {
                let loc = items.remove(0);
                self.editor.apply(Action::GotoLocation(loc.path, loc.pos));
            }
            _ => {
                let name = self.editor.word_under_cursor().unwrap_or_default();
                self.editor
                    .apply(Action::ShowLocations(rim_core::LocationList {
                        title: format!("definitions of `{name}`"),
                        items,
                        selected: 0,
                    }));
            }
        }
    }

    /// `gr`.
    fn references(&mut self) {
        let Some((client, path, pos)) = self.lsp_for_active("references") else {
            return;
        };
        let server = client.server();
        if let Err(e) = client.references(&path, pos) {
            self.lsp_died(server, format!("{}: {e}", server.name()));
        }
    }

    /// Space a: ask for the code actions at the cursor, passing along the
    /// diagnostics on the cursor's line so their fixes are offered too.
    fn code_actions(&mut self) {
        let line = self.editor.cursor.line;
        let diagnostics: Vec<rim_core::Diagnostic> = self
            .editor
            .buffer_diagnostics()
            .filter(|d| d.source != DiagnosticSource::Test)
            .filter(|d| d.start.line <= line && line <= d.end.line)
            .cloned()
            .collect();
        let Some((client, path, pos)) = self.lsp_for_active("code actions") else {
            return;
        };
        let server = client.server();
        if let Err(e) = client.code_actions(&path, pos, &diagnostics) {
            self.lsp_died(server, format!("{}: {e}", server.name()));
        }
    }

    /// The code-action menu: the first nine, picked by digit.
    fn show_code_actions(&mut self, server: Server, mut actions: Vec<lsp::CodeAction>) {
        if actions.is_empty() {
            self.editor.info("no code actions here");
            return;
        }
        actions.truncate(9);
        self.editor.popup = Some(Popup {
            title: CODE_ACTIONS_TITLE.into(),
            lines: actions
                .iter()
                .enumerate()
                .map(|(i, a)| format!("{}  {}", i + 1, a.title))
                .collect(),
            kind: PopupKind::Menu,
            ..Default::default()
        });
        self.code_action_menu = Some((server, actions));
    }

    /// While the completion list is open (insert mode): Tab accepts, Ctrl-n
    /// / Ctrl-p or arrows move, Esc closes it. Other keys type as usual and
    /// the list follows.
    fn completion_key(&mut self, key: KeyEvent) -> bool {
        let showing = self
            .editor
            .completion
            .as_ref()
            .is_some_and(|c| !c.shown.is_empty());
        if self.editor.mode != Mode::Insert || !showing {
            return false;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let action = match key.code {
            KeyCode::Tab => Action::CompletionAccept,
            KeyCode::Down => Action::CompletionMove(1),
            KeyCode::Up => Action::CompletionMove(-1),
            KeyCode::Char('n') if ctrl => Action::CompletionMove(1),
            KeyCode::Char('p') if ctrl => Action::CompletionMove(-1),
            KeyCode::Esc => Action::CompletionClose,
            _ => return false,
        };
        self.editor.apply(action);
        self.resolve_completion();
        true
    }

    /// A suggestion was picked whose auto-import the server sends on request.
    fn resolve_completion(&mut self) {
        let Some(item) = self.editor.completion_resolve.take() else {
            return;
        };
        let Some(path) = self.editor.buffer.path().map(PathBuf::from) else {
            return;
        };
        let Some(Lsp::Running(client)) = self.lsps.get_mut(&Server::RustAnalyzer) else {
            return;
        };
        // Its edits are computed against the text with the pick in it.
        let text = self.editor.buffer.text().clone();
        let sent = client
            .sync(&path, self.editor.buffer.version(), &text)
            .and_then(|()| client.resolve_completion(&path, &item));
        if let Err(e) = sent {
            self.editor.error(format!("auto-import: {e}"));
        }
    }

    /// Ask for completions as you type in a Rust file: after 2 letters of a
    /// word, right after `.` or `::`, and again while the open list is
    /// incomplete. Only typing (moving forward on the line) asks.
    fn poll_completion(&mut self) {
        if self.editor.mode != Mode::Insert {
            self.completion_seen = None;
            return;
        }
        let version = self.editor.buffer.version();
        let cursor = self.editor.cursor;
        let Some((seen, before)) = self.completion_seen.replace((version, cursor)) else {
            return; // just entered insert mode
        };
        let typed = seen != version && cursor.line == before.line && cursor.col > before.col;
        if !typed || self.editor.completion_quiet == Some(version) {
            return;
        }
        let Some(path) = self.editor.buffer.path().map(PathBuf::from) else {
            return;
        };
        if Server::for_path(&path) != Some(Server::RustAnalyzer) {
            return;
        }
        let (start, word) = self.editor.word_before_cursor();
        let line: Vec<char> = self.editor.buffer.line_string(start.line).chars().collect();
        let prev = |n: usize| start.col.checked_sub(n).and_then(|i| line.get(i)).copied();
        let after_dot = prev(1) == Some('.') || (prev(1) == Some(':') && prev(2) == Some(':'));
        let ask = match &self.editor.completion {
            Some(c) => c.incomplete,
            None if word.starts_with(|c: char| c.is_ascii_digit()) => false,
            None => word.chars().count() >= 2 || (word.is_empty() && after_dot),
        };
        if ask {
            self.request_completion(&path);
        }
    }

    /// Ask rust-analyzer for completions at the cursor of the active file.
    fn request_completion(&mut self, path: &std::path::Path) {
        let Some(Lsp::Running(client)) = self.lsps.get_mut(&Server::RustAnalyzer) else {
            return;
        };
        if !client.is_ready() {
            return;
        }
        let version = self.editor.buffer.version();
        let text = self.editor.buffer.text().clone();
        let sent = client
            .sync(path, version, &text)
            .and_then(|()| client.completion(path, self.editor.cursor));
        match sent {
            Ok(()) => self.completion_asked = Some(version),
            Err(e) => self.lsp_died(Server::RustAnalyzer, format!("rust-analyzer: {e}")),
        }
    }

    /// While the code-action menu is open, a digit runs that action (and is
    /// used up). Any other key closes the menu and does its usual job.
    fn code_action_key(&mut self, key: KeyEvent) -> bool {
        let Some((server, actions)) = self.code_action_menu.take() else {
            return false;
        };
        let menu_open = self
            .editor
            .popup
            .as_ref()
            .is_some_and(|p| p.title == CODE_ACTIONS_TITLE);
        let digit = match key.code {
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => c.to_digit(10),
            _ => None,
        };
        let (true, Some(digit)) = (menu_open, digit) else {
            return false;
        };
        self.editor.popup = None;
        let Some(action) = (digit as usize).checked_sub(1).and_then(|i| actions.get(i)) else {
            return true;
        };
        match self.lsps.get_mut(&server) {
            Some(Lsp::Running(client)) => {
                if let Err(e) = client.code_action(action) {
                    self.lsp_died(server, format!("{}: {e}", server.name()));
                }
            }
            _ => self
                .editor
                .error(format!("{} isn't running", server.name())),
        }
        true
    }

    /// `z=`: suggestions for the misspelled word under the cursor.
    fn spell_suggest(&mut self) {
        if !self.speller.is_ready() {
            return self.editor.info("the dictionary is still loading…");
        }
        let Some((start, end, word)) = self.editor.misspelling_at_cursor() else {
            return self
                .editor
                .info("no misspelled word under the cursor (]s finds one)");
        };
        let suggestions = self.speller.suggest(&word);
        if suggestions.is_empty() {
            return self
                .editor
                .info(format!("no suggestions for '{word}' (zg adds it)"));
        }
        let mut lines: Vec<String> = suggestions
            .iter()
            .enumerate()
            .map(|(i, w)| format!("{}  {w}", i + 1))
            .collect();
        lines.push("zg  add to your words".into());
        self.editor.popup = Some(Popup {
            title: format!("{SPELL_TITLE} '{word}'"),
            lines,
            kind: PopupKind::Menu,
            ..Default::default()
        });
        self.spell_menu = Some(SpellMenu {
            start,
            end,
            version: self.editor.buffer.version(),
            suggestions,
        });
    }

    /// While the spelling menu is open, a digit replaces the word (and is
    /// used up). Any other key closes it and does its usual job.
    fn spell_menu_key(&mut self, key: KeyEvent) -> bool {
        let Some(menu) = self.spell_menu.take() else {
            return false;
        };
        let menu_open = self
            .editor
            .popup
            .as_ref()
            .is_some_and(|p| p.title.starts_with(SPELL_TITLE));
        let digit = match key.code {
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => c.to_digit(10),
            _ => None,
        };
        let (true, Some(digit)) = (menu_open, digit) else {
            return false;
        };
        self.editor.popup = None;
        let pick = (digit as usize)
            .checked_sub(1)
            .and_then(|i| menu.suggestions.get(i));
        if let Some(text) = pick {
            if self.editor.buffer.version() != menu.version {
                self.editor.error("the text changed; try z= again");
            } else {
                self.editor.apply(Action::ReplaceText {
                    start: menu.start,
                    end: menu.end,
                    text: text.clone(),
                });
            }
        }
        true
    }

    /// `zg` / `:spell add [word]`: accept a word from now on.
    fn spell_add(&mut self, word: Option<String>) {
        let word = word.or_else(|| {
            self.editor
                .misspelling_at_cursor()
                .map(|(_, _, w)| w)
                .or_else(|| self.editor.word_under_cursor())
        });
        let Some(word) = word else {
            return self.editor.error("no word under the cursor");
        };
        match self.speller.add(&word) {
            Ok(path) => {
                // Re-check everything with the new word.
                self.spelled.clear();
                self.editor
                    .info(format!("added '{word}' to {}", path.display()));
            }
            Err(e) => self.editor.error(format!("spell: {e}")),
        }
    }

    /// Alt-h / Alt-c (`:terminal`, `:claude`): hidden -> show and focus
    /// that session (starting it if needed); shown but unfocused -> focus;
    /// focused -> hide. The session keeps running while hidden.
    fn toggle_terminal(&mut self, kind: TerminalKind) {
        let panel = &self.editor.terminal;
        let showing = panel.visible && panel.kind == kind;
        if showing && self.editor.mode == Mode::Terminal {
            self.editor.terminal.visible = false;
            self.editor.apply(Action::SetMode(Mode::Normal));
            return;
        }
        if !self.terminals.contains_key(&kind) {
            let dir = self
                .project_root
                .clone()
                .unwrap_or_else(|| self.editor.tree.root.clone());
            // A first guess at the size; the next draw fits it to the panel.
            let rows = (self.screen.height * 2 / 5).clamp(8, 30).saturating_sub(1);
            match Terminal::spawn(kind, &dir, rows, self.screen.width) {
                Ok(t) => {
                    self.terminals.insert(kind, t);
                }
                Err(e) => return self.editor.error(e),
            }
        }
        self.editor.terminal.visible = true;
        self.editor.terminal.kind = kind;
        self.refresh_running();
        self.editor.apply(Action::SetMode(Mode::Terminal));
    }

    fn refresh_running(&mut self) {
        self.editor.terminal.running = TerminalKind::ALL
            .into_iter()
            .filter(|k| self.terminals.contains_key(k))
            .collect();
    }

    /// Fit the shown session to its panel and copy its screen for drawing.
    fn sync_terminal(&mut self, area: Option<ratatui::layout::Rect>) {
        let Some(area) = area else {
            return;
        };
        let rows = area.height.saturating_sub(1);
        self.editor.terminal.rows = rows as usize;
        if let Some(t) = self.terminals.get_mut(&self.editor.terminal.kind) {
            t.resize(rows, area.width);
            self.editor.terminal.screen = t.screen();
        }
    }

    /// Output from the sessions; sessions that ended are dropped. Whether
    /// the screen changed.
    fn poll_terminals(&mut self) -> bool {
        let mut changed = false;
        let mut ended = Vec::new();
        for (kind, t) in &mut self.terminals {
            let shown = self.editor.terminal.visible && self.editor.terminal.kind == *kind;
            changed |= t.poll() && shown;
            if t.exited() {
                ended.push(*kind);
            }
        }
        for kind in ended {
            self.terminals.remove(&kind);
            self.refresh_running();
            if self.editor.terminal.kind == kind && self.editor.terminal.visible {
                self.editor.terminal.visible = false;
                self.editor.terminal.screen = Default::default();
                if self.editor.mode == Mode::Terminal {
                    self.editor.apply(Action::SetMode(Mode::Normal));
                }
            }
            self.editor.info(format!("{} exited", kind.label()));
            changed = true;
        }
        changed
    }

    /// A paste from the terminal (bracketed paste), wherever focus is.
    fn on_paste(&mut self, text: String) {
        self.editor.popup = None;
        match self.editor.mode {
            Mode::Terminal => {
                let kind = self.editor.terminal.kind;
                let Some(t) = self.terminals.get_mut(&kind) else {
                    return;
                };
                // Pass it on as a paste if the program asked for that.
                let bytes = if t.bracketed_paste() {
                    format!("\x1b[200~{text}\x1b[201~")
                } else {
                    text
                };
                if let Err(e) = t.write(bytes.as_bytes()) {
                    self.editor.error(format!("{}: {e}", kind.label()));
                }
            }
            // One-line prompts take the first line.
            Mode::Command | Mode::Search | Mode::Find => {
                let first = text.lines().next().unwrap_or_default();
                for c in first.chars().filter(|c| !c.is_control()) {
                    self.editor.apply(if self.editor.mode == Mode::Find {
                        Action::FindInput(c)
                    } else {
                        Action::CommandInput(c)
                    });
                }
            }
            Mode::Tree | Mode::Problems => {}
            _ => self.editor.apply(Action::PasteText(text)),
        }
    }

    fn terminal_key(&mut self, key: KeyEvent) {
        let kind = self.editor.terminal.kind;
        let Some(t) = self.terminals.get_mut(&kind) else {
            return self.editor.apply(Action::SetMode(Mode::Normal));
        };
        let Some(bytes) = crate::terminal_keys::encode(key, t.application_cursor()) else {
            return;
        };
        if let Err(e) = t.write(&bytes) {
            self.editor.error(format!("{}: {e}", kind.label()));
        }
    }

    fn toggle_watch(&mut self) {
        if self.watcher.take().is_some() {
            self.editor.watching = false;
            self.changed_at = None;
            self.editor.info("watch off");
            return;
        }
        let Some(root) = self.project_root.clone() else {
            self.editor.error("not inside a cargo project");
            return;
        };
        match Watcher::new(&root) {
            Ok(w) => {
                self.watcher = Some(w);
                self.editor.watching = true;
                self.editor.info(
                    "watching: check, clippy and tests re-run on every change (:watch to stop)",
                );
                self.run_all();
            }
            Err(e) => self.editor.error(format!("watch: {e}")),
        }
    }

    /// Watch mode: once files have been quiet for a moment and nothing is
    /// running, re-run everything. Changes during a run queue another one.
    /// Whether it started a run.
    fn poll_watch(&mut self) -> bool {
        let Some(w) = &self.watcher else {
            return false;
        };
        if w.changed() {
            self.changed_at = Some(Instant::now());
        }
        let quiet = self
            .changed_at
            .is_some_and(|t| t.elapsed() >= WATCH_DEBOUNCE);
        if quiet && self.editor.checks_running.is_empty() {
            self.changed_at = None;
            self.run_all();
            return true;
        }
        false
    }

    /// check + clippy now; tests once check is clean.
    fn run_all(&mut self) {
        self.start_check(CheckKind::Check);
        if self.editor.config.rust.clippy.enabled {
            self.start_check(CheckKind::Clippy);
        }
        self.test_after_check = true;
    }

    fn start_check(&mut self, kind: CheckKind) {
        let Some(root) = self.project_root.clone() else {
            self.editor.error("not inside a cargo project");
            return;
        };
        if self.editor.checks_running.contains(&kind.source()) {
            if !self.rerun.contains(&kind) {
                self.rerun.push(kind);
            }
            return;
        }
        self.editor.checks_running.push(kind.source());
        rim_rust::spawn_check(
            root,
            kind,
            self.editor.config.rust.clone(),
            self.check_tx.clone(),
        );
    }

    fn on_check_result(&mut self, r: CheckResult) {
        let kind = r.kind;
        self.apply_check_result(r);
        if let Some(i) = self.rerun.iter().position(|k| *k == kind) {
            self.rerun.remove(i);
            self.start_check(kind);
        }
    }

    fn apply_check_result(&mut self, r: CheckResult) {
        let source = r.kind.source();
        self.editor.checks_running.retain(|s| *s != source);
        let name = match source {
            DiagnosticSource::Compiler => "check",
            DiagnosticSource::Clippy => "clippy",
            DiagnosticSource::Test => "test",
            DiagnosticSource::Yaml => "yaml",
            DiagnosticSource::Rustfmt => "rustfmt",
        };
        if r.error.as_deref() == Some(rim_rust::cargo::CLIPPY_BLOCKED) {
            // `check` reports the errors; don't talk over it.
            self.editor.diagnostics.retain(|d| d.source != source);
            if !self
                .editor
                .message
                .as_ref()
                .is_some_and(|m| m.kind == rim_core::MessageKind::Error)
            {
                self.editor
                    .info(format!("{name}: {}", rim_rust::cargo::CLIPPY_BLOCKED));
            }
            return;
        }
        if let Some(e) = r.error {
            self.test_after_check &= source != DiagnosticSource::Compiler;
            self.editor.error(format!("{name}: {e}"));
            return;
        }
        let errors = r
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .count();
        let warnings = r
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Warning)
            .count();
        self.editor.diagnostics.retain(|d| d.source != source);
        self.editor.diagnostics.extend(r.diagnostics);

        if source == DiagnosticSource::Compiler
            && std::mem::take(&mut self.test_after_check)
            && errors == 0
        {
            self.start_check(CheckKind::Test);
        }
        if let Some(summary) = r.test_summary {
            self.editor.test_summary = Some(summary);
            let text = if summary.failed > 0 {
                format!("test: {} failed, {} passed", summary.failed, summary.passed)
            } else {
                format!("test: {} passed", summary.passed)
            };
            // Watch mode stays quiet unless something broke; the status
            // line and problems panel carry the details.
            if summary.failed > 0 {
                self.editor.error(text);
            } else if !self.editor.watching {
                self.editor.info(text);
            }
            return;
        }
        if self.editor.watching && errors == 0 {
            return;
        }
        let plural = |n: usize, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
        let summary = match (errors, warnings) {
            (0, 0) => format!("{name}: clean"),
            (0, w) => format!("{name}: {}", plural(w, "warning")),
            (e, 0) => format!("{name}: {}", plural(e, "error")),
            (e, w) => format!("{name}: {}, {}", plural(e, "error"), plural(w, "warning")),
        };
        if errors > 0 {
            self.editor.error(summary)
        } else {
            self.editor.info(summary)
        }
    }
}

/// Title of the code-action menu popup (how its key handling recognises it).
const CODE_ACTIONS_TITLE: &str = "code actions";
/// Start of the spelling menu's title (followed by the word).
const SPELL_TITLE: &str = "spelling:";

/// The which-key style list shown after Space.
fn leader_popup() -> Popup {
    Popup {
        title: "Space".into(),
        lines: crate::keymap::LEADER_KEYS
            .iter()
            .map(|(k, what)| format!("{k}  {what}"))
            .collect(),
        kind: PopupKind::Menu,
        ..Default::default()
    }
}

/// The which-key style list for a prefix key, after [`PREFIX_HINT_DELAY`].
fn prefix_popup(prefix: char) -> Option<Popup> {
    let (_, keys) = crate::keymap::PREFIX_KEYS
        .iter()
        .find(|(p, _)| *p == prefix)?;
    Some(Popup {
        title: prefix.to_string(),
        lines: keys
            .iter()
            .map(|(k, what)| format!("{prefix}{k}  {what}"))
            .collect(),
        kind: PopupKind::Menu,
        ..Default::default()
    })
}

/// Draw when something changed, or for the next frame of a spinner.
fn should_draw(dirty: bool, animating: bool, since_draw: Duration) -> bool {
    dirty || (animating && since_draw >= SPINNER_TICK)
}

/// A language server, or why there isn't one (said once, then on use).
enum Lsp {
    Running(lsp::Client),
    Failed(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use rim_core::{Buffer, Config};

    fn app_with(files: &[(&str, &str)]) -> (App, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("rim-app-fmt-{}-{}", files[0].0, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        let mut config = Config::default();
        config.rust.check_on_save = false;
        let editor = Editor::new(Buffer::open(&dir.join(files[0].0)).unwrap(), config);
        (App::new(editor, None), dir)
    }

    #[test]
    fn save_formats_rust_files() {
        let (mut app, dir) = app_with(&[("a.rs", "fn a(){}\n"), ("b.rs", " fn b(){}\n")]);
        app.run_command(Command::Edit(Action::Save));
        assert_eq!(
            std::fs::read_to_string(dir.join("a.rs")).unwrap(),
            "fn a() {}\n"
        );

        // :wa formats background files too.
        app.editor.apply(Action::OpenFile(dir.join("b.rs")));
        app.editor.apply(Action::DeleteForward);
        app.editor.apply(Action::OpenFile(dir.join("a.rs")));
        app.run_command(Command::Edit(Action::SaveAll));
        assert_eq!(
            std::fs::read_to_string(dir.join("b.rs")).unwrap(),
            "fn b() {}\n"
        );
    }

    #[test]
    fn syntax_error_saves_unformatted() {
        let (mut app, dir) = app_with(&[("c.rs", "fn c(){\n")]);
        app.editor.apply(Action::DeleteForward);
        app.run_command(Command::Edit(Action::Save));
        assert_eq!(
            std::fs::read_to_string(dir.join("c.rs")).unwrap(),
            "n c(){\n"
        );
        assert!(!app.editor.buffer.is_dirty());
        let msg = app.editor.message.clone().unwrap();
        assert_eq!(msg.kind, rim_core::MessageKind::Error);
        assert!(
            msg.text.starts_with("not formatted: syntax error: "),
            "{}",
            msg.text
        );
    }

    #[test]
    fn format_on_save_off_and_fmt_command() {
        let (mut app, dir) = app_with(&[("d.rs", "fn d(){}\n"), ("d.txt", "fn d(){}\n")]);
        app.editor.config.rust.format_on_save = false;
        app.run_command(Command::Edit(Action::Save));
        assert_eq!(
            std::fs::read_to_string(dir.join("d.rs")).unwrap(),
            "fn d(){}\n"
        );
        app.run_command(Command::Fmt);
        assert_eq!(app.editor.buffer.text().to_string(), "fn d() {}");
        assert!(app.editor.buffer.is_dirty());
        app.run_command(Command::Fmt);
        assert_eq!(
            app.editor.message.as_ref().unwrap().text,
            "already formatted"
        );

        // Other files are saved as they are.
        app.editor.config.rust.format_on_save = true;
        app.editor.apply(Action::OpenFile(dir.join("d.txt")));
        app.editor.apply(Action::Undo);
        app.run_command(Command::Edit(Action::Save));
        assert_eq!(
            std::fs::read_to_string(dir.join("d.txt")).unwrap(),
            "fn d(){}\n"
        );
    }

    #[test]
    fn spelling_suggestions_replace_the_word() {
        let (mut app, _dir) = app_with(&[("spell.rs", "// a coment here\nfn main() {}\n")]);
        app.speller = rim_rust::spell::Speller::load_now();
        app.refresh_highlights();
        let words = &app.editor.misspellings[&app.editor.doc_id];
        assert_eq!(words.len(), 1);
        assert_eq!((words[0].line, words[0].start_col), (0, 5));

        app.editor.apply(Action::NextMisspelling);
        app.run_command(Command::Spell(SpellCommand::Suggest));
        let popup = app.editor.popup.clone().expect("suggestions shown");
        assert_eq!(popup.title, "spelling: 'coment'");
        let n = popup
            .lines
            .iter()
            .position(|l| l.ends_with(" comment"))
            .expect("'comment' offered");
        let key = KeyEvent::new(
            KeyCode::Char(char::from_digit(n as u32 + 1, 10).unwrap()),
            KeyModifiers::NONE,
        );
        assert!(app.spell_menu_key(key));
        assert!(app.editor.popup.is_none());
        assert_eq!(app.editor.buffer.line_string(0), "// a comment here");
        app.refresh_highlights();
        assert!(app.editor.misspellings[&app.editor.doc_id].is_empty());

        // Turned off: nothing is flagged.
        app.editor.apply(Action::Undo);
        app.run_command(Command::Spell(SpellCommand::Toggle));
        app.refresh_highlights();
        assert!(app.editor.misspellings.is_empty());
    }

    #[test]
    fn draws_only_on_change_or_spinner_tick() {
        let ms = Duration::from_millis;
        assert!(should_draw(true, false, ms(0)));
        // Idle: nothing changed, nothing animates -> never redraw.
        assert!(!should_draw(false, false, ms(10_000)));
        // Spinners turn at their own pace, not every poll.
        assert!(!should_draw(false, true, ms(50)));
        assert!(should_draw(false, true, ms(100)));
    }
}
