//! Status line and the bottom message / command line.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use rim_core::{DiagnosticSource, Editor, MessageKind, Mode, Severity};
use unicode_width::UnicodeWidthStr;

use crate::text::truncate;
use crate::theme;

const SPINNER: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];

/// Spinner frame for "check running", derived from the wall clock so the
/// renderer stays stateless.
pub fn spinner_now() -> char {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    SPINNER[(ms / 100) as usize % SPINNER.len()]
}

/// Error / warning counts for one source, plus a spinner if it is running.
/// Empty when there is nothing to say about that source.
fn source_section(editor: &Editor, source: DiagnosticSource, spinner: char) -> Vec<Span<'static>> {
    let count = |sev: Severity| {
        editor
            .diagnostics
            .iter()
            .filter(|d| d.source == source && d.severity == sev)
            .count()
    };
    let (errors, warnings) = (count(Severity::Error), count(Severity::Warning));
    let running = editor.checks_running.contains(&source);
    if errors == 0 && warnings == 0 && !running {
        return Vec::new();
    }
    let mut spans = vec![Span::styled(source.label(), theme::status_source(source))];
    if errors > 0 {
        spans.push(Span::styled(
            format!(" ✖{errors}"),
            theme::status_count(Severity::Error),
        ));
    }
    if warnings > 0 {
        spans.push(Span::styled(
            format!(" ⚠{warnings}"),
            theme::status_count(Severity::Warning),
        ));
    }
    if running {
        spans.push(Span::styled(format!(" {spinner}"), theme::status_bar()));
    }
    spans
}

/// `test ✓40 ✖1` from the last test run, plus a spinner while running.
fn test_section(editor: &Editor, spinner: char) -> Vec<Span<'static>> {
    let running = editor.checks_running.contains(&DiagnosticSource::Test);
    let Some(summary) = editor.test_summary.or(running.then(Default::default)) else {
        return Vec::new();
    };
    let source = DiagnosticSource::Test;
    let mut spans = vec![Span::styled(source.label(), theme::status_source(source))];
    if editor.test_summary.is_some() {
        spans.push(Span::styled(
            format!(" ✓{}", summary.passed),
            theme::status_pass(),
        ));
        if summary.failed > 0 {
            spans.push(Span::styled(
                format!(" ✖{}", summary.failed),
                theme::status_count(Severity::Error),
            ));
        }
    }
    if running {
        spans.push(Span::styled(format!(" {spinner}"), theme::status_bar()));
    }
    spans
}

/// ` MODE  name [+]   rustc ✖2 ⚠3 │ clippy ⚠4 │ test ✓40 ✖1    ⟳ watch  12:5  34% `
///
/// Counts cover all diagnostics in the workspace, not only the open file.
pub fn draw_status(frame: &mut Frame, area: Rect, editor: &Editor, spinner: char) {
    let bar = theme::status_bar();
    let name = editor
        .buffer
        .path()
        .and_then(|p| p.file_name())
        .map_or_else(|| "[scratch]".into(), |n| n.to_string_lossy().into_owned());
    let dirty = if editor.buffer.is_dirty() { " [+]" } else { "" };

    // The bottom panel shows a location list (search results, references)
    // in place of the problems: name it after what's on screen.
    let mode = match editor.mode {
        Mode::Problems if editor.locations.is_some() => "RESULTS",
        m => m.label(),
    };
    let mut left = vec![
        Span::styled(format!(" {mode} "), theme::status_mode(editor.mode)),
        Span::styled(format!(" {name}{dirty}"), bar),
    ];
    if let Some(branch) = &editor.git_branch {
        left.push(Span::styled(
            format!("  ⎇ {branch}"),
            theme::status_branch(),
        ));
    }
    let sections: Vec<_> = [
        DiagnosticSource::Compiler,
        DiagnosticSource::Clippy,
        DiagnosticSource::Yaml,
    ]
    .into_iter()
    .map(|s| source_section(editor, s, spinner))
    .chain(std::iter::once(test_section(editor, spinner)))
    .filter(|s| !s.is_empty())
    .collect();
    for (i, section) in sections.into_iter().enumerate() {
        let sep = if i == 0 { "   " } else { " │ " };
        left.push(Span::styled(sep, theme::status_separator()));
        left.extend(section);
    }

    let lines = editor.buffer.line_count().max(1);
    let percent = (editor.cursor.line + 1) * 100 / lines;
    let right = format!(
        " {}:{}  {percent:>3}% ",
        editor.cursor.line + 1,
        editor.cursor.col + 1
    );

    let ra = if editor.lsp_busy {
        format!("lsp {spinner} ")
    } else {
        String::new()
    };
    let watch = if editor.watching { "⟳ watch " } else { "" };
    let used: usize =
        left.iter().map(Span::width).sum::<usize>() + ra.width() + watch.width() + right.width();
    let pad = (area.width as usize).saturating_sub(used).max(1);
    let mut spans = left;
    spans.push(Span::styled(" ".repeat(pad), bar));
    spans.push(Span::styled(ra, theme::status_bar()));
    spans.push(Span::styled(watch, theme::status_watch()));
    spans.push(Span::styled(right, bar));
    frame.render_widget(Paragraph::new(Line::from(spans)).style(bar), area);
}

/// `:command` or `/search` while typing one (scrolled so the cursor stays visible),
/// otherwise the current message, truncated to fit.
pub fn draw_bottom(frame: &mut Frame, area: Rect, editor: &Editor) {
    let width = area.width as usize;
    if editor.mode.is_prompt() {
        let text = format!("{}{}", editor.mode.prompt_char(), editor.command_line);
        let mut shown = text.as_str();
        // Drop chars from the front until the text plus cursor cell fits.
        while shown.width() + 1 > width && !shown.is_empty() {
            let mut chars = shown.chars();
            chars.next();
            shown = chars.as_str();
        }
        let x = area.x + shown.width() as u16;
        frame.render_widget(Paragraph::new(shown.to_string()), area);
        frame.set_cursor_position((x.min(area.right().saturating_sub(1)), area.y));
    } else if let Some(msg) = &editor.message {
        let style = match msg.kind {
            MessageKind::Info => Style::default(),
            MessageKind::Error => theme::message_error(),
        };
        let first = msg.text.lines().next().unwrap_or("");
        let text = if msg.text.contains('\n') {
            truncate(&format!("{first} …"), width)
        } else {
            truncate(first, width)
        };
        frame.render_widget(Paragraph::new(Span::styled(text, style)), area);
    }
}
