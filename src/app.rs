//! The main loop: input -> keymap -> editor, background checks -> diagnostics, draw.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use anyhow::Result;
use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use rim_core::{Action, DiagnosticSource, Editor, Mode, Popup, PopupKind, Severity};
use rim_rust::lsp::{self, LspEvent, Server};
use rim_rust::{CheckKind, CheckResult, Highlighter};
use rim_term::Hit;

use crate::commands::{self, Command};
use crate::keymap::{Keymap, Outcome};
use crate::watch::Watcher;

/// Quiet time after the last file change before watch mode re-runs.
const WATCH_DEBOUNCE: Duration = Duration::from_millis(300);

pub struct App {
    editor: Editor,
    keymap: Keymap,
    /// One incremental highlighter per document, with the buffer version
    /// its spans were computed for (versions are unique across buffers).
    highlighters: HashMap<usize, (Highlighter, u64)>,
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
    /// Language servers, started when a file of theirs is first shown.
    lsps: HashMap<Server, Lsp>,
    /// Servers currently starting or indexing.
    lsp_busy: HashSet<Server>,
    /// When the git branch was last read (it's re-read every couple of
    /// seconds, so switching branches elsewhere shows up).
    branch_read: Option<Instant>,
    /// The code actions listed in the open code-action menu, and whose.
    code_action_menu: Option<(Server, Vec<lsp::CodeAction>)>,
}

impl App {
    pub fn new(editor: Editor, project_root: Option<PathBuf>) -> Self {
        let (check_tx, check_rx) = mpsc::channel();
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
            lsps: HashMap::new(),
            lsp_busy: HashSet::new(),
            branch_read: None,
            code_action_menu: None,
        }
    }

    pub fn run(mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        let mut last_mode = None;
        loop {
            let size = terminal.size()?;
            let screen = ratatui::layout::Rect::new(0, 0, size.width, size.height);
            let regions = rim_term::regions(screen, &self.editor);
            self.editor.set_text_area(rim_term::to_area(regions.text));
            // While hidden, the tree would be as tall as the text area.
            self.editor.sidebar_height = regions.tree.unwrap_or(regions.text).height as usize;
            self.editor.problems.height = rim_term::problems_rows(size.height, &self.editor);
            self.editor.scroll_to_cursor();
            self.refresh_highlights();
            // Ratatui writes every changed cell, then shows the cursor
            // before moving it into place. Without a synchronized update the
            // terminal can paint in between, and the cursor flickers on the
            // status line whenever its spinners redraw.
            let mut out = std::io::stdout();
            ratatui::crossterm::execute!(
                out,
                ratatui::crossterm::terminal::BeginSynchronizedUpdate
            )?;
            let drawn = terminal.draw(|f| rim_term::draw(f, &self.editor, &self.highlights));
            ratatui::crossterm::execute!(out, ratatui::crossterm::terminal::EndSynchronizedUpdate)?;
            drawn?;
            if last_mode != Some(self.editor.mode) {
                rim_term::set_cursor_style(self.editor.mode);
                last_mode = Some(self.editor.mode);
            }
            if self.editor.should_quit() {
                return Ok(());
            }

            while let Ok(result) = self.check_rx.try_recv() {
                self.on_check_result(result);
            }
            self.poll_watch();
            self.poll_lsp();
            self.refresh_branch();

            if event::poll(Duration::from_millis(50))? {
                match event::read()? {
                    Event::Key(key) if key.kind != KeyEventKind::Release => {
                        if self.code_action_key(key) {
                            continue;
                        }
                        // Any key closes a popup (and still does its job).
                        self.editor.popup = None;
                        let outcome =
                            self.keymap
                                .handle(self.editor.mode, key, &self.editor.command_line);
                        self.on_outcome(outcome);
                        if self.keymap.leader_pending() {
                            self.editor.popup = Some(leader_popup());
                        }
                    }
                    Event::Mouse(m) => {
                        let size = terminal.size()?;
                        let screen = ratatui::layout::Rect::new(0, 0, size.width, size.height);
                        self.on_mouse(m, screen);
                    }
                    _ => {}
                }
            }
        }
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
                    Hit::Text { view, pos } => {
                        // A click ends a selection; dragging starts a new one.
                        let mut acts = vec![FocusView(view)];
                        if self.editor.mode.is_visual() {
                            acts.push(SetMode(Mode::Normal));
                        }
                        acts.push(SetCursor(pos));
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
        for view in self.editor.views() {
            let buffer = view.buffer;
            let v = buffer.version();
            let entry = self
                .highlighters
                .entry(view.doc_id)
                .or_insert_with(|| (Highlighter::new(), u64::MAX));
            if entry.1 == v {
                continue;
            }
            entry.1 = v;
            // Rust only: Cargo.toml, README.md etc. are shown plain.
            let is_rust = buffer
                .path()
                .is_none_or(|p| p.extension().is_some_and(|e| e == "rs"));
            let spans = if is_rust {
                entry.0.highlight(buffer.text())
            } else {
                Vec::new()
            };
            self.highlights.insert(view.doc_id, spans);
        }
    }

    fn on_outcome(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::None => {}
            Outcome::Actions(actions) => {
                if matches!(self.editor.mode, Mode::Normal | Mode::Tree | Mode::Problems) {
                    self.editor.message = None;
                }
                for a in actions {
                    self.editor.apply(a);
                }
            }
            Outcome::Submit(line) => {
                self.editor.apply(Action::SetMode(Mode::Normal));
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
                self.editor.apply(action);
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
            Command::Definition => self.definition(),
            Command::References => self.references(),
            Command::CodeActions => self.code_actions(),
            Command::Todo(None) => {
                let n = crate::todo::open_count();
                self.editor
                    .info(format!("{n} open todo(s) in {}", crate::todo::TODO_FILE));
            }
            Command::Todo(Some(text)) => match crate::todo::add(&text, self.editor.buffer.path()) {
                Ok(n) => self.editor.info(format!("todo queued ({n} open)")),
                Err(e) => self.editor.error(format!("todo: {e}")),
            },
        }
    }

    fn refresh_branch(&mut self) {
        if self
            .branch_read
            .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
        {
            return;
        }
        self.branch_read = Some(Instant::now());
        let dir = self
            .project_root
            .clone()
            .unwrap_or_else(|| self.editor.tree.root.clone());
        self.editor.git_branch = crate::git::branch(&dir);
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
        let visible: Vec<(Server, PathBuf, u64, _)> = self
            .editor
            .views()
            .into_iter()
            .filter_map(|v| {
                let path = v.buffer.path()?;
                let server = lsp::Server::for_path(path)?;
                Some((
                    server,
                    path.to_path_buf(),
                    v.buffer.version(),
                    v.buffer.text().clone(),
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
            for (_, path, version, text) in visible.iter().filter(|v| v.0 == server) {
                if let Err(e) = client.sync(path, *version, text) {
                    failed = Some(e.to_string());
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
        });
        self.code_action_menu = Some((server, actions));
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
    fn poll_watch(&mut self) {
        let Some(w) = &self.watcher else { return };
        if w.changed() {
            self.changed_at = Some(Instant::now());
        }
        let quiet = self
            .changed_at
            .is_some_and(|t| t.elapsed() >= WATCH_DEBOUNCE);
        if quiet && self.editor.checks_running.is_empty() {
            self.changed_at = None;
            self.run_all();
        }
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
        let source = r.kind.source();
        self.editor.checks_running.retain(|s| *s != source);
        let name = match source {
            DiagnosticSource::Compiler => "check",
            DiagnosticSource::Clippy => "clippy",
            DiagnosticSource::Test => "test",
            DiagnosticSource::Yaml => "yaml",
        };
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

/// The which-key style list shown after Space.
fn leader_popup() -> Popup {
    Popup {
        title: "Space".into(),
        lines: crate::keymap::LEADER_KEYS
            .iter()
            .map(|(k, what)| format!("{k}  {what}"))
            .collect(),
        kind: PopupKind::Menu,
    }
}

/// A language server, or why there isn't one (said once, then on use).
enum Lsp {
    Running(lsp::Client),
    Failed(String),
}
