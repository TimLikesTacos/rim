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
    let mut spans = vec![Span::styled(location, theme::problems_path())];
    // `text` is "  " + loc.text, possibly cut short: split around the match.
    let chars: Vec<char> = text.chars().collect();
    let (start, end) = match &loc.highlight {
        Some(r) => ((r.start + 2).min(chars.len()), (r.end + 2).min(chars.len())),
        None => (chars.len(), chars.len()),
    };
    let piece = |a: usize, b: usize| chars[a..b].iter().collect::<String>();
    spans.push(Span::styled(piece(0, start), theme::problems_message()));
    if start < end {
        spans.push(Span::styled(piece(start, end), theme::location_match()));
    }
    spans.push(Span::styled(
        piece(end, chars.len()),
        theme::problems_message(),
    ));
    spans.push(Span::raw(" ".repeat(width.saturating_sub(used))));
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use ratatui::style::Style;
    use rim_core::{Buffer, Config, Position};

    use super::*;

    #[test]
    fn row_highlights_the_match() {
        let mut e = Editor::new(Buffer::from_text(""), Config::default());
        e.tree = rim_core::FileTree::new("/p".into());
        let loc = Location::on_line("/p/a.rs".into(), Position::new(0, 8), "    let foo = 1;", 3);
        let line = row(&e, &loc, 60);
        let styled: Vec<(String, Style)> = line
            .spans
            .iter()
            .map(|s| (s.content.to_string(), s.style))
            .collect();
        assert_eq!(styled[0].0, " a.rs:1:9");
        assert_eq!(styled[1].0, "  let ");
        assert_eq!(styled[2], ("foo".to_string(), theme::location_match()));
        assert_eq!(styled[3].0, " = 1;");

        // Cut short before the match: no highlight span, nothing panics.
        let narrow = row(&e, &loc, 14);
        assert!(
            narrow
                .spans
                .iter()
                .all(|s| s.style != theme::location_match())
        );
    }
}
