//! The main loop: input -> keymap -> editor, background checks -> diagnostics, draw.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use anyhow::Result;
use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{self, Event, KeyEventKind};
use rim_core::{Action, DiagnosticSource, Editor, HighlightSpan, Mode, Severity};
use rim_rust::{CheckKind, CheckResult, Highlighter};

use crate::commands::{self, Command};
use crate::keymap::{Keymap, Outcome};

pub struct App {
    editor: Editor,
    keymap: Keymap,
    highlighter: Highlighter,
    highlights: Vec<HighlightSpan>,
    /// Buffer version the highlights were computed for (unique across files).
    highlight_version: Option<u64>,
    /// File the highlighter's incremental parse tree belongs to.
    highlight_path: Option<PathBuf>,
    project_root: Option<PathBuf>,
    check_tx: Sender<CheckResult>,
    check_rx: Receiver<CheckResult>,
}

impl App {
    pub fn new(editor: Editor, project_root: Option<PathBuf>) -> Self {
        let (check_tx, check_rx) = mpsc::channel();
        Self {
            editor,
            keymap: Keymap::default(),
            highlighter: Highlighter::new(),
            highlights: Vec::new(),
            highlight_version: None,
            highlight_path: None,
            project_root,
            check_tx,
            check_rx,
        }
    }

    pub fn run(mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        let mut last_mode = None;
        loop {
            self.editor.view_height = rim_term::text_height(terminal.size()?.height);
            self.editor.scroll_to_cursor();
            self.refresh_highlights();
            terminal.draw(|f| rim_term::draw(f, &self.editor, &self.highlights))?;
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

            if event::poll(Duration::from_millis(50))? {
                match event::read()? {
                    Event::Key(key) if key.kind != KeyEventKind::Release => {
                        let outcome =
                            self.keymap
                                .handle(self.editor.mode, key, &self.editor.command_line);
                        self.on_outcome(outcome);
                    }
                    _ => {}
                }
            }
        }
    }

    fn refresh_highlights(&mut self) {
        let buffer = &self.editor.buffer;
        let v = buffer.version();
        if self.highlight_version == Some(v) {
            return;
        }
        self.highlight_version = Some(v);
        // Switched files: the incremental parse tree is for the old one.
        if self.highlight_path.as_deref() != buffer.path() {
            self.highlighter = Highlighter::new();
            self.highlight_path = buffer.path().map(PathBuf::from);
        }
        // Rust only: Cargo.toml, README.md etc. are shown plain.
        let is_rust = buffer
            .path()
            .is_none_or(|p| p.extension().is_some_and(|e| e == "rs"));
        self.highlights = if is_rust {
            self.highlighter.highlight(buffer.text())
        } else {
            Vec::new()
        };
    }

    fn on_outcome(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::None => {}
            Outcome::Actions(actions) => {
                if self.editor.mode == Mode::Normal {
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
                if is_save && !self.editor.any_dirty() && self.editor.config.rust.check_on_save {
                    self.start_check(CheckKind::Check);
                    if self.editor.config.rust.clippy.enabled {
                        self.start_check(CheckKind::Clippy);
                    }
                }
            }
            Command::Check => self.start_check(CheckKind::Check),
            Command::Clippy => self.start_check(CheckKind::Clippy),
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
        };
        if let Some(e) = r.error {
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
