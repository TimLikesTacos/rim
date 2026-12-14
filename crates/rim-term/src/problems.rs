//! The problems panel: every error, warning and failing test in the project.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use rim_core::{Diagnostic, DiagnosticSource, Editor, Mode, Severity};
use unicode_width::UnicodeWidthStr;

use crate::text::truncate;
use crate::theme;

pub fn draw(frame: &mut Frame, area: Rect, editor: &Editor) {
    let list = editor.problems_list();
    let width = area.width as usize;
    let focused = editor.mode == Mode::Problems;

    let title = format!(" PROBLEMS ({}) ", list.len());
    let hint = if focused {
        "Enter: jump  K: details  q: close  Esc: back "
    } else {
        "Ctrl-e: focus "
    };
    let pad = width.saturating_sub(title.width() + hint.width());
    let mut lines = vec![Line::from(vec![
        Span::styled(title, theme::problems_header()),
        Span::styled(" ".repeat(pad), theme::problems_header()),
        Span::styled(hint, theme::problems_header().patch(theme::problems_hint())),
    ])];

    let rows = (area.height as usize).saturating_sub(1);
    if list.is_empty() {
        let (text, style) = if !editor.checks_running.is_empty() {
            ("  checking…", theme::problems_hint())
        } else if has_run(editor) {
            ("  no problems ✓", theme::problems_clean())
        } else {
            (
                "  nothing checked yet: save, :check, :test or :watch",
                theme::problems_hint(),
            )
        };
        lines.push(Line::from(Span::styled(text, style)));
    }
    let scroll = editor.problems.scroll.min(list.len().saturating_sub(rows));
    for (i, d) in list.iter().enumerate().skip(scroll).take(rows) {
        let mut line = row(editor, d, width);
        if i == editor.problems.selected {
            line = line.style(if focused {
                theme::tree_selected_focused()
            } else {
                theme::tree_selected_unfocused()
            });
        }
        lines.push(line);
    }
    frame.render_widget(Paragraph::new(lines), area);
}

/// Has any check produced results yet? (So "no problems" means something.)
fn has_run(editor: &Editor) -> bool {
    editor.test_summary.is_some()
        || !editor.diagnostics.is_empty()
        || editor
            .message
            .as_ref()
            .is_some_and(|m| ["check:", "clippy:"].iter().any(|p| m.text.starts_with(p)))
}

/// `E rustc  src/main.rs:12:5  mismatched types`
fn row(editor: &Editor, d: &Diagnostic, width: usize) -> Line<'static> {
    let color = theme::diagnostic_color(d.source, d.severity);
    let sign = match (d.source, d.severity) {
        (DiagnosticSource::Test, _) => 'T',
        (_, Severity::Error) => 'E',
        (_, Severity::Warning) => 'W',
        _ => 'i',
    };
    let rel = d.path.strip_prefix(&editor.tree.root).unwrap_or(&d.path);
    let location = if d.path.is_file() {
        format!("{}:{}:{}", rel.display(), d.start.line + 1, d.start.col + 1)
    } else {
        "(no location)".to_string()
    };
    let head = format!(" {sign} {:<6} ", d.source.label());
    let msg = d.message.lines().next().unwrap_or("").to_string();
    let rest = width.saturating_sub(head.width());
    let location = truncate(&location, rest);
    let msg = truncate(&format!("  {msg}"), rest.saturating_sub(location.width()));
    let used = head.width() + location.width() + msg.width();
    Line::from(vec![
        Span::styled(head, Style::default().fg(color)),
        Span::styled(location, theme::problems_path()),
        Span::styled(msg, theme::problems_message()),
        Span::raw(" ".repeat(width.saturating_sub(used))),
    ])
}
