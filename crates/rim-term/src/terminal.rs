//! The terminal panel: a header with the sessions as tabs, then the
//! program's screen cell by cell.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use rim_core::{Editor, Mode, TermCell, TermColor, TerminalKind};
use unicode_width::UnicodeWidthStr;

use crate::theme;

pub fn draw(frame: &mut Frame, area: Rect, editor: &Editor) {
    let panel = &editor.terminal;
    let focused = editor.mode == Mode::Terminal;
    let header = theme::problems_header();

    let mut spans = vec![Span::styled(" ", header)];
    for kind in TerminalKind::ALL {
        let running = panel.running.contains(&kind);
        if !running && kind != panel.kind {
            continue;
        }
        let style = if kind == panel.kind {
            theme::terminal_tab_active()
        } else {
            header
        };
        spans.push(Span::styled(format!(" {} ", kind.label()), style));
        spans.push(Span::styled(" ", header));
    }
    if panel.screen.scrollback > 0 {
        spans.push(Span::styled(
            format!(" ↑{} lines back ", panel.screen.scrollback),
            header.patch(theme::problems_hint()),
        ));
    }
    let hint = if focused {
        "Alt-h shell  Alt-c claude  Alt-↑↓ size  Ctrl-↑ editor "
    } else {
        "Alt-h shell  Alt-c claude  Ctrl-↓ focus "
    };
    let used: usize = spans.iter().map(|s| s.content.width()).sum();
    let pad = (area.width as usize).saturating_sub(used + hint.width());
    spans.push(Span::styled(" ".repeat(pad), header));
    spans.push(Span::styled(hint, header.patch(theme::problems_hint())));
    let mut lines = vec![Line::from(spans)];

    let rows = area.height.saturating_sub(1) as usize;
    for row in panel.screen.rows.iter().take(rows) {
        lines.push(screen_line(row, area.width as usize));
    }
    frame.render_widget(Paragraph::new(lines), area);

    if focused
        && let Some((r, c)) = panel.screen.cursor
        && (r as usize) < rows
        && c < area.width
    {
        frame.set_cursor_position((area.x + c, area.y + 1 + r));
    }
}

fn screen_line(row: &[TermCell], width: usize) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut text = String::new();
    let mut style = Style::default();
    let mut cells = 0;
    for cell in row {
        if cell.continuation {
            continue;
        }
        let w = cell.text.width().max(1);
        if cells + w > width {
            break;
        }
        cells += w;
        let s = cell_style(cell);
        if s != style && !text.is_empty() {
            spans.push(Span::styled(std::mem::take(&mut text), style));
        }
        style = s;
        if cell.text.is_empty() {
            text.push(' ');
        } else {
            text.push_str(&cell.text);
        }
    }
    if !text.is_empty() {
        spans.push(Span::styled(text, style));
    }
    Line::from(spans)
}

fn color(c: TermColor) -> Color {
    match c {
        TermColor::Default => Color::Reset,
        TermColor::Indexed(i) => Color::Indexed(i),
        TermColor::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

fn cell_style(cell: &TermCell) -> Style {
    let (mut fg, mut bg) = (color(cell.fg), color(cell.bg));
    if cell.inverse {
        // Reset can't be swapped meaningfully: use the theme's colours.
        let swap = |c: Color, fallback: Color| if c == Color::Reset { fallback } else { c };
        (fg, bg) = (swap(bg, theme::TERMINAL_BG), swap(fg, theme::TERMINAL_FG));
    }
    let mut style = Style::default().fg(fg).bg(bg);
    for (on, m) in [
        (cell.bold, Modifier::BOLD),
        (cell.dim, Modifier::DIM),
        (cell.italic, Modifier::ITALIC),
        (cell.underline, Modifier::UNDERLINED),
    ] {
        if on {
            style = style.add_modifier(m);
        }
    }
    style
}
