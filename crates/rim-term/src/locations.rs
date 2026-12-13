//! The active location list (search results, references), drawn in the
//! bottom panel in place of the problems.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use rim_core::{Editor, Location, LocationList, Mode};
use unicode_width::UnicodeWidthStr;

use crate::text::truncate;
use crate::theme;

pub fn draw(frame: &mut Frame, area: Rect, editor: &Editor, list: &LocationList) {
    let width = area.width as usize;
    let focused = editor.mode == Mode::Problems;

    let title = format!(" {} ({}) ", list.title, list.items.len());
    let hint = if focused {
        "Enter: jump  q: close "
    } else {
        "]q [q: next/prev  Ctrl-e: focus "
    };
    let title = truncate(&title, width.saturating_sub(hint.width()));
    let pad = width.saturating_sub(title.width() + hint.width());
    let mut lines = vec![Line::from(vec![
        Span::styled(title, theme::problems_header()),
        Span::styled(" ".repeat(pad), theme::problems_header()),
        Span::styled(hint, theme::problems_header().patch(theme::problems_hint())),
    ])];

    let rows = (area.height as usize).saturating_sub(1);
    let scroll = scroll(editor, list, rows);
    for (i, loc) in list.items.iter().enumerate().skip(scroll).take(rows) {
        let mut line = row(editor, loc, width);
        if i == list.selected {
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

/// First visible row, given `rows` rows for the list.
pub fn scroll(editor: &Editor, list: &LocationList, rows: usize) -> usize {
    editor
        .locations_scroll
        .min(list.items.len().saturating_sub(rows))
}

/// ` src/main.rs:12:5  let foo = bar();`
fn row(editor: &Editor, loc: &Location, width: usize) -> Line<'static> {
    let rel = loc
        .path
        .strip_prefix(&editor.tree.root)
        .unwrap_or(&loc.path);
    let location = format!(
        " {}:{}:{}",
        rel.display(),
        loc.pos.line + 1,
        loc.pos.col + 1
    );
    let location = truncate(&location, width);
    let text = truncate(
        &format!("  {}", loc.text),
        width.saturating_sub(location.width()),
    );
    let used = location.width() + text.width();
    Line::from(vec![
        Span::styled(location, theme::problems_path()),
        Span::styled(text, theme::problems_message()),
        Span::raw(" ".repeat(width.saturating_sub(used))),
    ])
}
