//! rim-term: draws an `Editor` with ratatui. Read-only over editor state.

use ratatui::DefaultTerminal;
use ratatui::Frame;
use ratatui::crossterm::cursor::SetCursorStyle;
use ratatui::crossterm::execute;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use rim_core::{Editor, HighlightSpan, MessageKind, Mode};

/// Enter raw mode + alternate screen. Installs a panic hook that restores the terminal.
pub fn init() -> DefaultTerminal {
    ratatui::init()
}

pub fn restore() {
    let _ = execute!(std::io::stdout(), SetCursorStyle::DefaultUserShape);
    ratatui::restore();
}

/// Bar cursor in insert mode, block elsewhere.
pub fn set_cursor_style(mode: Mode) {
    let style = match mode {
        Mode::Insert => SetCursorStyle::SteadyBar,
        _ => SetCursorStyle::SteadyBlock,
    };
    let _ = execute!(std::io::stdout(), style);
}

/// Lines reserved below the text area (status line + message/command line).
const BOTTOM_ROWS: u16 = 2;

/// Height of the text area for a terminal of `total_height` rows.
pub fn text_height(total_height: u16) -> usize {
    total_height.saturating_sub(BOTTOM_ROWS).max(1) as usize
}

pub fn draw(frame: &mut Frame, editor: &Editor, highlights: &[HighlightSpan]) {
    let [text_area, status_area, cmd_area] = Layout::vertical([
        Constraint::Min(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(frame.area());

    draw_text(frame, text_area, editor, highlights);
    draw_status(frame, status_area, editor);
    draw_bottom(frame, cmd_area, editor);
}

fn gutter_width(editor: &Editor) -> u16 {
    if !editor.config.editor.line_numbers {
        return 0;
    }
    let digits = editor.buffer.line_count().to_string().len().max(3);
    digits as u16 + 1
}

fn draw_text(frame: &mut Frame, area: Rect, editor: &Editor, _highlights: &[HighlightSpan]) {
    let tab = editor.config.editor.tab_width.max(1);
    let gutter = gutter_width(editor);
    let buf = &editor.buffer;
    let mut lines = Vec::with_capacity(area.height as usize);

    for row in 0..area.height as usize {
        let line_idx = editor.scroll + row;
        let mut spans = Vec::new();
        if line_idx >= buf.line_count() {
            spans.push(Span::styled("~", Style::default().fg(Color::DarkGray)));
        } else {
            if gutter > 0 {
                let n = if editor.config.editor.relative_line_numbers
                    && line_idx != editor.cursor.line
                {
                    line_idx.abs_diff(editor.cursor.line)
                } else {
                    line_idx + 1
                };
                let style = if line_idx == editor.cursor.line {
                    Style::default().fg(Color::Yellow)
                } else {
                    Style::default().fg(Color::DarkGray)
                };
                spans.push(Span::styled(
                    format!("{n:>w$} ", w = gutter as usize - 1),
                    style,
                ));
            }
            // TODO(ui agent): apply highlight spans + diagnostic underlines.
            spans.push(Span::raw(expand_tabs(&buf.line_string(line_idx), tab)));
        }
        lines.push(Line::from(spans));
    }
    frame.render_widget(Paragraph::new(lines), area);

    if editor.mode != Mode::Command {
        let line = buf.line_string(editor.cursor.line);
        let vcol = visual_col(&line, editor.cursor.col, tab);
        let y = editor.cursor.line.saturating_sub(editor.scroll) as u16;
        frame.set_cursor_position((area.x + gutter + vcol as u16, area.y + y));
    }
}

fn draw_status(frame: &mut Frame, area: Rect, editor: &Editor) {
    let mode_style = match editor.mode {
        Mode::Normal => Style::default().bg(Color::Blue),
        Mode::Insert => Style::default().bg(Color::Green),
        Mode::Visual => Style::default().bg(Color::Magenta),
        Mode::Command => Style::default().bg(Color::Yellow),
    }
    .fg(Color::Black)
    .add_modifier(Modifier::BOLD);

    let name = editor
        .buffer
        .path()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned());
    let name = name.unwrap_or_else(|| "[scratch]".into());
    let dirty = if editor.buffer.is_dirty() { " [+]" } else { "" };
    let pos = format!(" {}:{} ", editor.cursor.line + 1, editor.cursor.col + 1);

    let bar = Style::default().bg(Color::Rgb(40, 40, 50)).fg(Color::White);
    let left = vec![
        Span::styled(format!(" {} ", editor.mode.label()), mode_style),
        Span::styled(format!(" {name}{dirty}"), bar),
    ];
    // TODO(ui agent): separate compiler / clippy counts + "running" indicator.
    let used: usize = left.iter().map(|s| s.width()).sum::<usize>() + pos.len();
    let pad = (area.width as usize).saturating_sub(used);
    let mut spans = left;
    spans.push(Span::styled(" ".repeat(pad), bar));
    spans.push(Span::styled(pos, bar));
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn draw_bottom(frame: &mut Frame, area: Rect, editor: &Editor) {
    if editor.mode == Mode::Command {
        let text = format!(":{}", editor.command_line);
        let x = area.x + text.chars().count() as u16;
        frame.render_widget(Paragraph::new(text), area);
        frame.set_cursor_position((x, area.y));
    } else if let Some(msg) = &editor.message {
        let style = match msg.kind {
            MessageKind::Info => Style::default(),
            MessageKind::Error => Style::default().fg(Color::Red),
        };
        frame.render_widget(Paragraph::new(Span::styled(msg.text.as_str(), style)), area);
    }
}

fn expand_tabs(s: &str, tab: usize) -> String {
    let mut out = String::with_capacity(s.len());
    let mut col = 0;
    for c in s.chars() {
        if c == '\t' {
            let n = tab - col % tab;
            out.extend(std::iter::repeat_n(' ', n));
            col += n;
        } else {
            out.push(c);
            col += 1;
        }
    }
    out
}

/// Screen column of char index `col` in `line`, accounting for tabs.
fn visual_col(line: &str, col: usize, tab: usize) -> usize {
    line.chars()
        .take(col)
        .fold(0, |v, c| if c == '\t' { v + tab - v % tab } else { v + 1 })
}
