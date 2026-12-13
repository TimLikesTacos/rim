//! Floating boxes: the leader-key menu and hover docs.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use rim_core::{Editor, Popup, PopupKind};
use unicode_width::UnicodeWidthStr;

use crate::{Regions, text, theme, to_area};

/// Most rows a hover popup takes; longer docs are cut with "…".
const MAX_HOVER_ROWS: u16 = 16;
const MAX_HOVER_WIDTH: u16 = 84;

pub fn draw(frame: &mut Frame, regions: &Regions, editor: &Editor, popup: &Popup) {
    let area = match popup.kind {
        PopupKind::Menu => menu_area(regions.text, popup),
        PopupKind::Hover => hover_area(regions, editor, popup),
    };
    let Some(area) = area else { return };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::popup_border())
        .title(Span::styled(
            format!(" {} ", popup.title),
            theme::popup_title(),
        ))
        .style(theme::popup());
    let inner_rows = area.height.saturating_sub(2) as usize;
    let lines = styled_lines(popup, area.width.saturating_sub(2) as usize);
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        area,
    );
    // Mark truncation.
    if popup.kind == PopupKind::Hover
        && wrapped_rows(popup, area.width.saturating_sub(2)) > inner_rows
    {
        let y = area.bottom().saturating_sub(2);
        frame.render_widget(
            Paragraph::new(Span::styled("…", theme::popup_title())),
            Rect::new(area.right().saturating_sub(3), y, 1, 1),
        );
    }
}

/// Fenced code blocks (```) lose their fences and get a code colour.
fn styled_lines(popup: &Popup, width: usize) -> Vec<Line<'static>> {
    let mut in_code = false;
    let mut out = Vec::new();
    for l in &popup.lines {
        if l.trim_start().starts_with("```") {
            in_code = !in_code;
            continue;
        }
        // Markdown rule (rust-analyzer puts one between signature and docs).
        if !in_code && l.trim() == "---" {
            out.push(Line::from(Span::styled(
                "─".repeat(width),
                theme::popup_border(),
            )));
            continue;
        }
        let style = if popup.kind == PopupKind::Menu {
            theme::popup()
        } else if in_code {
            theme::popup_code()
        } else {
            theme::popup()
        };
        out.push(Line::from(Span::styled(l.clone(), style)));
    }
    out
}

fn content_lines(popup: &Popup) -> impl Iterator<Item = &String> {
    popup
        .lines
        .iter()
        .filter(|l| !l.trim_start().starts_with("```"))
}

fn wrapped_rows(popup: &Popup, width: u16) -> usize {
    let w = width.max(1) as usize;
    content_lines(popup)
        .map(|l| l.width().div_ceil(w).max(1))
        .sum()
}

/// Bottom-right corner of the text area, like which-key.
fn menu_area(text: Rect, popup: &Popup) -> Option<Rect> {
    let w = content_lines(popup)
        .map(|l| l.width())
        .chain([popup.title.width() + 2])
        .max()? as u16
        + 4;
    let h = popup.lines.len() as u16 + 2;
    let w = w.min(text.width);
    let h = h.min(text.height);
    Some(Rect::new(text.right() - w, text.bottom() - h, w, h))
}

/// Below the cursor if it fits, else above; never off screen.
fn hover_area(regions: &Regions, editor: &Editor, popup: &Popup) -> Option<Rect> {
    let screen = regions.text;
    let view = editor
        .views_in(to_area(screen))
        .into_iter()
        .find(|v| v.active)?;
    let tab = editor.config.editor.tab_width.max(1);
    let line = view.buffer.line_string(view.cursor.line);
    let vcol = text::visual_col(&line, view.cursor.col, tab) - crate::view_hscroll(editor, &view);
    let cx = view.text.x + crate::gutter_width(editor, view.buffer) + vcol as u16;
    let cy = view.text.y + view.cursor.line.saturating_sub(view.scroll) as u16;

    let longest = content_lines(popup).map(|l| l.width()).max().unwrap_or(0) as u16;
    let w = (longest + 2)
        .clamp(popup.title.width() as u16 + 6, MAX_HOVER_WIDTH)
        .min(screen.width);
    let rows = wrapped_rows(popup, w.saturating_sub(2)) as u16;
    let h = (rows + 2).min(MAX_HOVER_ROWS + 2);
    let below = screen.bottom().saturating_sub(cy + 1);
    let above = cy.saturating_sub(screen.y);
    let (y, h) = if h <= below || below >= above {
        (cy + 1, h.min(below))
    } else {
        (cy.saturating_sub(h.min(above)), h.min(above))
    };
    let x = cx.min(screen.right().saturating_sub(w)).max(screen.x);
    (h >= 3).then_some(Rect::new(x, y, w, h))
}
