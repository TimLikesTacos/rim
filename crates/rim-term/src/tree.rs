//! The file tree sidebar on the left.

use std::path::Path;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use rim_core::{Editor, Finder, Mode, Severity};

use crate::theme;

/// Sidebar width (including its right border) for a terminal `total` columns wide.
pub fn width(total: u16, chosen: Option<u16>) -> u16 {
    let default = 32.min(total / 3).max(12.min(total));
    // A resized sidebar still leaves room for some text.
    chosen.map_or(default, |w| {
        w.clamp(8.min(total), total.saturating_sub(20).max(8.min(total)))
    })
}

pub fn draw(frame: &mut Frame, area: Rect, editor: &Editor) {
    let block = Block::default()
        .borders(Borders::RIGHT)
        .border_style(theme::tree_border());
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if let Some(finder) = &editor.tree.finder {
        draw_finder(frame, inner, finder);
        return;
    }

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

/// Query line on top, ranked results below, matched chars highlighted.
fn draw_finder(frame: &mut Frame, area: Rect, finder: &Finder) {
    let width = area.width as usize;
    let count = format!(" {}/{}", finder.matches.len(), finder.total);
    let prompt = format!("> {}", finder.query);
    // Keep the end of a long query visible.
    let room = width.saturating_sub(count.chars().count()).max(1);
    let skip = (prompt.chars().count() + 1).saturating_sub(room);
    let shown: String = prompt.chars().skip(skip).collect();
    let pad = width.saturating_sub(shown.chars().count() + count.chars().count());
    let mut lines = vec![Line::from(vec![
        Span::styled(shown.clone(), theme::find_prompt()),
        Span::raw(" ".repeat(pad)),
        Span::styled(count, theme::find_count()),
    ])];

    let rows = (area.height as usize).saturating_sub(1);
    for (i, m) in finder
        .matches
        .iter()
        .enumerate()
        .skip(finder.scroll)
        .take(rows)
    {
        // Long paths: drop leading chars so the file name stays visible.
        let n = m.display.chars().count();
        let cut = n.saturating_sub(width);
        let mut spans: Vec<Span> = Vec::new();
        if cut > 0 {
            spans.push(Span::styled("…", theme::find_count()));
        }
        let mut idx = m.indices.iter().peekable();
        for (ci, ch) in m.display.chars().enumerate() {
            let hit = idx.next_if(|&&x| x as usize == ci).is_some();
            if ci < cut + usize::from(cut > 0) {
                continue;
            }
            let style = if hit {
                theme::find_match()
            } else {
                theme::tree_file()
            };
            spans.push(Span::styled(ch.to_string(), style));
        }
        let used: usize = spans.iter().map(|s| s.width()).sum();
        spans.push(Span::raw(" ".repeat(width.saturating_sub(used))));
        let row_style = if i == finder.selected {
            theme::tree_selected_focused()
        } else {
            Style::default()
        };
        lines.push(Line::from(spans).style(row_style));
    }
    frame.render_widget(Paragraph::new(lines), area);
    let x = area.x + (shown.chars().count() as u16).min(area.width.saturating_sub(1));
    frame.set_cursor_position((x, area.y));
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
