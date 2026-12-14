//! The completion list: under the word being typed (above it if there's
//! no room), no border, the selected row highlighted.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use rim_core::{Completion, Editor};
use unicode_width::UnicodeWidthStr;

use crate::text::truncate;
use crate::{Regions, theme, to_area};

/// Most rows shown at once; the window scrolls with the selection.
const MAX_ROWS: usize = 10;
/// Widest the label column gets; the detail column takes what's left.
const MAX_LABEL: usize = 40;
const MAX_WIDTH: usize = 80;

pub fn draw(frame: &mut Frame, regions: &Regions, editor: &Editor, c: &Completion) {
    if c.shown.is_empty() {
        return;
    }
    let screen = regions.text;
    let Some(view) = editor
        .views_in(to_area(screen))
        .into_iter()
        .find(|v| v.active)
    else {
        return;
    };
    let area = crate::to_rect(view.text);
    let Some(row) = crate::cursor_row(&view, area.height) else {
        return;
    };
    // Line up with the start of the word.
    let tab = editor.config.editor.tab_width.max(1);
    let line = view.buffer.line_string(c.start.line);
    let inlays = crate::line_inlays(editor, &view, c.start.line);
    let vcol = crate::text::visual_col_with(&line, c.start.col, tab, inlays)
        .saturating_sub(crate::view_hscroll(editor, &view));
    let kind_w = c
        .shown
        .iter()
        .map(|&i| c.items[i].kind.width())
        .max()
        .unwrap_or(0);
    // Labels line up with the word; the kind column sits to its left.
    let word_x = area.x + crate::gutter_width(editor, view.buffer) + vcol as u16;
    let x = word_x.saturating_sub(kind_w as u16 + 2).max(area.x);
    let label_w = c
        .shown
        .iter()
        .map(|&i| c.items[i].label.width())
        .max()
        .unwrap_or(0)
        .min(MAX_LABEL);
    let detail_w = c
        .shown
        .iter()
        .filter_map(|&i| c.items[i].detail.as_deref())
        .map(UnicodeWidthStr::width)
        .max()
        .map_or(0, |w| w + 2);
    // ` kind label  detail `
    let want = (1 + kind_w + 1 + label_w + detail_w + 1).min(MAX_WIDTH);
    let width = want.min(screen.width as usize) as u16;
    let x = x.min(screen.right().saturating_sub(width));

    let rows = c.shown.len().min(MAX_ROWS) as u16;
    let below = area.y + row + 1;
    let y = if below + rows <= screen.bottom() {
        below
    } else {
        (area.y + row).saturating_sub(rows).max(screen.y)
    };
    let height = rows.min(screen.bottom().saturating_sub(y));
    if height == 0 || width < 8 {
        return;
    }
    let rect = Rect::new(x, y, width, height);

    // Keep the selection in the window.
    let h = height as usize;
    let first = c.selected.saturating_sub(h - 1);
    let lines: Vec<Line> = c
        .shown
        .iter()
        .enumerate()
        .skip(first)
        .take(h)
        .map(|(n, &i)| {
            let item = &c.items[i];
            let selected = n == c.selected;
            let base = if selected {
                theme::completion_selected()
            } else {
                theme::popup()
            };
            let label = truncate(&item.label, label_w);
            let mut spans = vec![
                Span::styled(
                    format!(" {:kind_w$} ", item.kind),
                    base.patch(theme::completion_kind()),
                ),
                Span::styled(format!("{label:label_w$}"), base),
            ];
            let used = 1 + kind_w + 1 + label_w;
            if let Some(detail) = item.detail.as_deref() {
                let room = (width as usize).saturating_sub(used + 3);
                if room > 3 {
                    spans.push(Span::styled(
                        format!("  {}", truncate(detail, room)),
                        base.patch(theme::completion_detail()),
                    ));
                }
            }
            let drawn: usize = spans.iter().map(|s| s.content.width()).sum();
            spans.push(Span::styled(
                " ".repeat((width as usize).saturating_sub(drawn)),
                base,
            ));
            Line::from(spans)
        })
        .collect();
    frame.render_widget(Clear, rect);
    frame.render_widget(Paragraph::new(lines), rect);
}
