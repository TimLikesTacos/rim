//! The main loop: input -> keymap -> editor, background checks -> diagnostics, draw.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use anyhow::Result;
use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{
    self, Event, KeyEventKind, MouseButton, MouseEvent, MouseEventKind,
};
use rim_core::{Action, DiagnosticSource, Editor, Mode, Popup, PopupKind, Severity};
use rim_rust::highlight::Language;
use rim_rust::lsp::{self, LspEvent, Server};
use rim_rust::{CheckKind, CheckResult, Highlighter};
use rim_term::Hit;

use crate::commands::{self, Command};
use crate::keymap::{Keymap, Outcome};
use crate::watch::Watcher;

/// Quiet time after the last file change before watch mode re-runs.
const WATCH_DEBOUNCE: Duration = Duration::from_millis(300);
/// How long to wait for input before polling background work again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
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
    /// Language servers, started when a file of theirs is first shown.
    lsps: HashMap<Server, Lsp>,
    /// Servers currently starting or indexing.
    lsp_busy: HashSet<Server>,
    /// When the git branch was last read (it's re-read every couple of
    /// seconds, so switching branches elsewhere shows up).
    branch_read: Option<Instant>,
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
        }
    }

    pub fn run(mut self, terminal: &mut DefaultTerminal) -> Result<()> {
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
            dirty |= self.poll_watch();
            dirty |= self.changed(Self::poll_lsp);
            dirty |= self.refresh_branch();

            // Short timeout so background results show promptly; drawing
            // (the expensive part) only happens when something changed.
            if event::poll(POLL_INTERVAL)? {
                dirty |= self.on_event(event::read()?, terminal)?;
            }
        }
    }

    /// Lay out, re-highlight and draw one frame.
    fn draw(&mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        let size = terminal.size()?;
        let screen = ratatui::layout::Rect::new(0, 0, size.width, size.height);
        let regions = rim_term::regions(screen, &self.editor);
        self.editor.set_text_area(rim_term::to_area(regions.text));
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
    fn on_event(&mut self, ev: Event, terminal: &mut DefaultTerminal) -> Result<bool> {
        match ev {
            Event::Key(key) if key.kind != KeyEventKind::Release => {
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
            }
            // Mouse capture reports every movement; those change nothing.
            Event::Mouse(m) if m.kind == MouseEventKind::Moved => return Ok(false),
            Event::Mouse(m) => {
                let size = terminal.size()?;
                let screen = ratatui::layout::Rect::new(0, 0, size.width, size.height);
                self.on_mouse(m, screen);
            }
            Event::Key(_) => return Ok(false),
            // Resize, focus, paste: redraw to be safe.
            _ => {}
        }
        Ok(true)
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
        e.cursor.hash(&mut h);
        e.buffer.version().hash(&mut h);
        for v in e.views() {
            v.buffer.version().hash(&mut h);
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
            // By file name; an unsaved scratch buffer is Rust.
            let lang = match buffer.path() {
                Some(p) => Language::for_path(p),
                None => Some(Language::Rust),
            };
            let Some(lang) = lang else {
                // No grammar (or no longer one, after :saveas): plain.
                self.highlighters.remove(&view.doc_id);
                self.highlights.remove(&view.doc_id);
                continue;
            };
            let entry = self
                .highlighters
                .entry(view.doc_id)
                .or_insert_with(|| (Highlighter::for_language(lang), lang, u64::MAX));
            if entry.1 != lang {
                *entry = (Highlighter::for_language(lang), lang, u64::MAX);
            }
            if entry.2 == v {
                continue;
            }
            entry.2 = v;
            self.highlights
                .insert(view.doc_id, entry.0.highlight(buffer.text()));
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
            }
            LspEvent::Exited => self.lsp_died(server, format!("{} stopped", server.name())),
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
