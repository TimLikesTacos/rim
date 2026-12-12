//! The file tree sidebar on the left.

use std::path::Path;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use rim_core::{Editor, Mode, Severity};

use crate::theme;

/// Sidebar width (including its right border) for a terminal `total` columns wide.
pub fn width(total: u16) -> u16 {
    32.min(total / 3).max(12.min(total))
}

pub fn draw(frame: &mut Frame, area: Rect, editor: &Editor) {
    let block = Block::default()
        .borders(Borders::RIGHT)
        .border_style(theme::tree_border());
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let tree = &editor.tree;
    let focused = editor.mode == Mode::Tree;
    let current = editor.buffer.path();
    let width = inner.width as usize;

    let lines: Vec<Line> = tree
        .entries
        .iter()
        .enumerate()
        .skip(tree.scroll)
        .take(inner.height as usize)
        .map(|(i, e)| {
            let icon = match (e.is_dir, e.expanded) {
                (true, true) => "▾ ",
                (true, false) => "▸ ",
                (false, _) => "  ",
            };
            let mut name = e.name();
            if e.is_dir {
                name.push('/');
            }
            let mut style = if Some(e.path.as_path()) == current {
                theme::tree_current()
            } else if e.is_dir {
                theme::tree_dir()
            } else {
                theme::tree_file()
            };
            // Files (and folders containing files) with problems take the
            // colour of the worst one.
            if let Some(color) = worst_diagnostic(editor, &e.path, e.is_dir) {
                style = style.fg(color);
            }
            let text = format!("{}{icon}{name}", "  ".repeat(e.depth));
            let text = truncate(&text, width);
            let pad = width.saturating_sub(text.chars().count());
            let row_style = match (i == tree.selected, focused) {
                (true, true) => theme::tree_selected_focused(),
                (true, false) => theme::tree_selected_unfocused(),
                _ => Style::default(),
            };
            Line::from(vec![Span::styled(text, style), Span::raw(" ".repeat(pad))]).style(row_style)
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
}

/// Colour of the most severe error/warning in `path` (or under it, for dirs).
fn worst_diagnostic(editor: &Editor, path: &Path, is_dir: bool) -> Option<ratatui::style::Color> {
    let worst = editor
        .diagnostics
        .iter()
        .filter(|d| {
            if is_dir {
                d.path.starts_with(path)
            } else {
                d.path == path
            }
        })
        .map(|d| d.severity)
        .filter(|s| matches!(s, Severity::Error | Severity::Warning))
        .min()?;
    Some(if worst == Severity::Error {
        theme::ERROR
    } else {
        theme::WARNING
    })
}

fn truncate(s: &str, width: usize) -> String {
    if s.chars().count() <= width {
        s.to_string()
    } else if width == 0 {
        String::new()
    } else {
        let mut t: String = s.chars().take(width - 1).collect();
        t.push('…');
        t
    }
}
