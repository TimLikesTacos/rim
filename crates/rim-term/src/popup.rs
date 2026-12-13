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
        if popup.kind == PopupKind::Menu {
            out.push(Line::from(Span::styled(l.clone(), theme::popup())));
        } else if in_code {
            out.push(Line::from(Span::styled(l.clone(), theme::popup_code())));
        } else {
            let (text, style) = match heading(l) {
                Some(h) => (h, theme::popup_heading()),
                None => (l.as_str(), theme::popup()),
            };
            let spans = links(text)
                .into_iter()
                .map(|(s, is_link)| {
                    let style = if is_link {
                        theme::popup_link(style)
                    } else {
                        style
                    };
                    Span::styled(s, style)
                })
                .collect::<Vec<_>>();
            out.push(Line::from(spans));
        }
    }
    out
}

/// The text of a Markdown heading (`## Title` -> `Title`).
fn heading(line: &str) -> Option<&str> {
    let rest = line.trim_start_matches('#');
    let level = line.len() - rest.len();
    ((1..=6).contains(&level) && (rest.is_empty() || rest.starts_with(' '))).then(|| rest.trim())
}

/// Split Markdown links out of `text`: `[label](url)` and `![alt](url)`
/// become just the label, flagged as a link. Everything else is kept as is
/// (including `[Vec]` intra-doc links, which have no URL to drop).
fn links(text: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut plain = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let after = &rest[open + 1..];
        let parsed = after.find("](").and_then(|close| {
            let label = &after[..close];
            let url_len = after[close + 2..].find(')')?;
            // A `[` inside the label means this `[` wasn't the link's start.
            (!label.contains('[')).then_some((label, close + 2 + url_len + 1))
        });
        let Some((label, len)) = parsed else {
            plain.push_str(&rest[..=open]);
            rest = after;
            continue;
        };
        let image = rest[..open].ends_with('!');
        plain.push_str(&rest[..open - usize::from(image)]);
        if !plain.is_empty() {
            out.push((std::mem::take(&mut plain), false));
        }
        out.push((label.to_string(), true));
        rest = &after[len..];
    }
    plain.push_str(rest);
    if !plain.is_empty() || out.is_empty() {
        out.push((plain, false));
    }
    out
}

/// Widths of the lines as displayed, for sizing the box.
fn content_widths(popup: &Popup) -> impl Iterator<Item = usize> {
    styled_lines(popup, 3).into_iter().map(|l| l.width())
}

fn wrapped_rows(popup: &Popup, width: u16) -> usize {
    let w = width.max(1) as usize;
    content_widths(popup).map(|l| l.div_ceil(w).max(1)).sum()
}

/// Bottom-right corner of the text area, like which-key.
fn menu_area(text: Rect, popup: &Popup) -> Option<Rect> {
    let w = content_widths(popup)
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

    let longest = content_widths(popup).max().unwrap_or(0) as u16;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_headings() {
        assert_eq!(heading("#### GitHub Workflow"), Some("GitHub Workflow"));
        assert_eq!(heading("# Title  "), Some("Title"));
        assert_eq!(heading("#[derive(Debug)]"), None); // an attribute, not a heading
        assert_eq!(heading("####### too deep"), None);
        assert_eq!(heading("plain"), None);

        let popup = Popup {
            title: "x".into(),
            lines: [
                "## Docs",
                "```rust",
                "# not a heading in code",
                "```",
                "text",
            ]
            .map(String::from)
            .to_vec(),
            kind: PopupKind::Hover,
        };
        let lines = styled_lines(&popup, 20);
        let text: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        assert_eq!(text, ["Docs", "# not a heading in code", "text"]);
        assert_eq!(lines[0].spans[0].style, theme::popup_heading());
        assert_eq!(lines[1].spans[0].style, theme::popup_code());
    }

    #[test]
    fn markdown_links() {
        let l = |s: &str, link| (s.to_string(), link);
        assert_eq!(
            links(
                "Source: [github-workflow.json](https://www.schemastore.org/github-workflow.json)"
            ),
            [l("Source: ", false), l("github-workflow.json", true)]
        );
        assert_eq!(
            links("See [`Vec`](https://doc.rust-lang.org/std/vec/struct.Vec.html) and [b](u)."),
            [
                l("See ", false),
                l("`Vec`", true),
                l(" and ", false),
                l("b", true),
                l(".", false)
            ]
        );
        assert_eq!(
            links("![logo](x.png) hi"),
            [l("logo", true), l(" hi", false)]
        );
        // Not links: intra-doc, unclosed, plain brackets.
        assert_eq!(
            links("uses [Vec] and a[0]"),
            [l("uses [Vec] and a[0]", false)]
        );
        assert_eq!(links("[x](unclosed"), [l("[x](unclosed", false)]);
        assert_eq!(links("[a] [b](u)"), [l("[a] ", false), l("b", true)]);
        assert_eq!(links(""), [l("", false)]);

        let popup = Popup {
            title: "x".into(),
            lines: vec![
                "#### [Docs](https://x)".into(),
                "go [here](https://example.com)".into(),
            ],
            kind: PopupKind::Hover,
        };
        let lines = styled_lines(&popup, 20);
        assert_eq!(
            lines.iter().map(|l| l.to_string()).collect::<Vec<_>>(),
            ["Docs", "go here"]
        );
        assert_eq!(lines[1].spans[1].style, theme::popup_link(theme::popup()));
        assert_eq!(content_widths(&popup).collect::<Vec<_>>(), [4, 7]);
    }
}
