//! Floating boxes: the leader-key menu and hover docs.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use rim_core::{Editor, Popup, PopupKind};
use unicode_width::UnicodeWidthStr;

use crate::{Regions, text, theme, to_area};

/// Most rows a hover popup shows at once; longer docs scroll (`K` again).
const MAX_HOVER_ROWS: u16 = 16;
const MAX_HOVER_WIDTH: u16 = 84;
/// Widest a problem's detail box gets (rustc output is ~100 columns at most).
const MAX_DETAIL_WIDTH: u16 = 110;

pub fn draw(frame: &mut Frame, regions: &Regions, editor: &Editor, popup: &Popup) {
    let Some(area) = popup_area(regions, editor, popup) else {
        return;
    };
    let inner = area.inner(ratatui::layout::Margin::new(1, 1));
    let (rows, height) = (content_rows(popup, inner.width), inner.height as usize);
    let scroll = popup.scroll.min(rows.saturating_sub(height));
    let border = if popup.focused {
        theme::popup_title()
    } else {
        theme::popup_border()
    };
    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_style(border)
        .title(Span::styled(
            format!(" {} ", popup.title),
            theme::popup_title(),
        ))
        .style(theme::popup());
    if let Some(ind) = indicator(popup.focused, scroll, height, rows) {
        block =
            block.title_bottom(Line::from(Span::styled(ind, theme::popup_title())).right_aligned());
    }
    frame.render_widget(Clear, area);
    frame.render_widget(
        paragraph(popup, inner.width)
            .block(block)
            .scroll((scroll.min(u16::MAX as usize) as u16, 0)),
        area,
    );
}

/// Bottom-border hint for a popup with more rows than fit: where we are,
/// and (until focused) how to scroll. None when everything fits.
fn indicator(focused: bool, scroll: usize, height: usize, rows: usize) -> Option<String> {
    if rows <= height || height == 0 {
        return None;
    }
    let pos = format!("{}-{}/{}", scroll + 1, (scroll + height).min(rows), rows);
    Some(if focused {
        format!(" {pos} ")
    } else {
        format!(" ▼ K to scroll  {pos} ")
    })
}

fn popup_area(regions: &Regions, editor: &Editor, popup: &Popup) -> Option<Rect> {
    match popup.kind {
        PopupKind::Menu => menu_area(regions.text, popup),
        PopupKind::Hover => hover_area(regions, editor, popup),
        PopupKind::Detail => detail_area(regions.text, popup),
    }
}

/// `(content rows, visible rows)` of the open popup as it would be drawn on
/// `screen`, for scrolling it.
pub fn rows(screen: Rect, editor: &Editor) -> Option<(usize, usize)> {
    let popup = editor.popup.as_ref()?;
    let area = popup_area(&crate::regions(screen, editor), editor, popup)?;
    let inner = area.inner(ratatui::layout::Margin::new(1, 1));
    Some((content_rows(popup, inner.width), inner.height as usize))
}

/// The content, wrapped at `width` (the box's inner width).
fn paragraph(popup: &Popup, width: u16) -> Paragraph<'static> {
    Paragraph::new(styled_lines(popup, width as usize)).wrap(Wrap { trim: false })
}

/// Display rows of the content when wrapped at `width`, exactly as drawn.
fn content_rows(popup: &Popup, width: u16) -> usize {
    paragraph(popup, width).line_count(width.max(1))
}

/// Fenced code blocks (```) lose their fences and get a code colour.
fn styled_lines(popup: &Popup, width: usize) -> Vec<Line<'static>> {
    let mut in_code = false;
    let mut out = Vec::new();
    if popup.kind == PopupKind::Detail {
        return popup.lines.iter().map(|l| detail_line(l)).collect();
    }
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

/// A line of rustc's rendered output (or test output): headlines stand
/// out, the source snippet (`-->`, `|` gutter) is code, the rest plain.
fn detail_line(l: &str) -> Line<'static> {
    let t = l.trim_start();
    let headline = ["error", "warning", "thread '"]
        .iter()
        .any(|p| l.starts_with(p));
    let style = if headline {
        theme::popup_heading()
    } else if t.starts_with("-->") || t.starts_with("::: ") || snippet_gutter(l) {
        theme::popup_code()
    } else {
        theme::popup()
    };
    Line::from(Span::styled(l.to_string(), style))
}

/// `12 |     let x = ...` / `   |         ^^^ label`: a line number (or
/// nothing) then `|`.
fn snippet_gutter(l: &str) -> bool {
    l.split_once('|')
        .is_some_and(|(before, _)| before.trim().chars().all(|c| c.is_ascii_digit()))
        && !l.trim_start().starts_with('=')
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

/// Centred over the text, as big as the content needs (code snippets are
/// not wrapped up to [`MAX_DETAIL_WIDTH`]), leaving a margin.
fn detail_area(text: Rect, popup: &Popup) -> Option<Rect> {
    let widest = content_widths(popup)
        .chain([popup.title.width() + 2])
        .max()? as u16;
    let w = (widest + 4)
        .min(MAX_DETAIL_WIDTH)
        .min(text.width.saturating_sub(4))
        .max(20.min(text.width));
    let rows = content_rows(popup, w.saturating_sub(2)) as u16;
    let h = (rows + 2)
        .min(text.height.saturating_sub(2))
        .max(3.min(text.height));
    let x = text.x + (text.width - w) / 2;
    let y = text.y + (text.height - h) / 2;
    Some(Rect::new(x, y, w, h))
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
    let inlays = crate::line_inlays(editor, &view, view.cursor.line);
    let vcol = text::visual_col_with(&line, view.cursor.col, tab, inlays)
        - crate::view_hscroll(editor, &view);
    let cx = view.text.x + crate::gutter_width(editor, view.buffer) + vcol as u16;
    let cy = view.text.y + crate::cursor_row(&view, view.text.height)?;

    let longest = content_widths(popup).max().unwrap_or(0) as u16;
    let mut w = (longest + 2)
        .clamp(popup.title.width() as u16 + 6, MAX_HOVER_WIDTH)
        .min(screen.width);
    let rows = content_rows(popup, w.saturating_sub(2)).min(u16::MAX as usize) as u16;
    let h = (rows + 2).min(MAX_HOVER_ROWS + 2);
    let below = screen.bottom().saturating_sub(cy + 1);
    let above = cy.saturating_sub(screen.y);
    let (y, h) = if h <= below || below >= above {
        (cy + 1, h.min(below))
    } else {
        (cy.saturating_sub(h.min(above)), h.min(above))
    };
    // Room for the scroll indicator in the bottom border.
    let rows = rows as usize;
    let visible = h.saturating_sub(2) as usize;
    if let Some(ind) = indicator(false, rows.saturating_sub(visible), visible, rows) {
        w = w.max(ind.width() as u16 + 4).min(screen.width);
    }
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
            ..Default::default()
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
            ..Default::default()
        };
        let lines = styled_lines(&popup, 20);
        assert_eq!(
            lines.iter().map(|l| l.to_string()).collect::<Vec<_>>(),
            ["Docs", "go here"]
        );
        assert_eq!(lines[1].spans[1].style, theme::popup_link(theme::popup()));
        assert_eq!(content_widths(&popup).collect::<Vec<_>>(), [4, 7]);
    }

    /// Render the editor with a 30-line hover popup at `scroll` on a
    /// 40x14 screen; returns all screen rows.
    fn render_hover(scroll: usize, focused: bool) -> (Vec<String>, Option<(usize, usize)>) {
        use ratatui::{Terminal, backend::TestBackend};
        let mut e = Editor::new(
            rim_core::Buffer::from_text("fn main() {}\n"),
            rim_core::Config::default(),
        );
        let screen = Rect::new(0, 0, 40, 14);
        e.set_text_area(to_area(crate::regions(screen, &e).text));
        e.popup = Some(Popup {
            title: "docs".into(),
            lines: (1..=30).map(|i| format!("line {i}")).collect(),
            kind: PopupKind::Hover,
            scroll,
            focused,
            ..Default::default()
        });
        let sizes = rows(screen, &e);
        let mut t = Terminal::new(TestBackend::new(40, 14)).unwrap();
        t.draw(|f| crate::draw(f, &e, &Default::default())).unwrap();
        let buf = t.backend().buffer();
        let rows = (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect();
        (rows, sizes)
    }

    #[test]
    fn hover_below_a_closed_fold_sits_under_the_cursor() {
        // 20 folded lines above the cursor: it's on screen row 1, not 21,
        // and the popup (the cheat sheet is one) must still show under it.
        let body: String = (0..20).map(|i| format!("    l{i}();\n")).collect();
        let mut e = Editor::new(
            rim_core::Buffer::from_text(&format!("fn a() {{\n{body}}}\nfn b() {{}}\n")),
            rim_core::Config::default(),
        );
        let screen = Rect::new(0, 0, 40, 14);
        e.set_text_area(to_area(crate::regions(screen, &e).text));
        e.apply(rim_core::Action::FoldClose);
        e.apply(rim_core::Action::Move(rim_core::Motion::Down));
        e.popup = Some(Popup {
            title: "keys".into(),
            lines: vec!["one".into(), "two".into()],
            kind: PopupKind::Hover,
            ..Default::default()
        });
        let area = popup_area(&crate::regions(screen, &e), &e, e.popup.as_ref().unwrap());
        assert_eq!(area.map(|a| (a.y, a.height)), Some((2, 4)));
    }

    #[test]
    fn hover_scrolls_with_position_indicator() {
        // Text area is 12 rows; the popup opens below line 1: 11 rows, 9 inside.
        let (screen, sizes) = render_hover(0, false);
        assert_eq!(sizes, Some((30, 9)));
        assert!(screen[2].contains("│line 1 "), "{screen:#?}");
        assert!(screen[10].contains("│line 9 "), "{screen:#?}");
        assert!(screen[11].contains("▼ K to scroll  1-9/30"), "{screen:#?}");

        let (screen, _) = render_hover(5, true);
        assert!(screen[2].contains("│line 6 "), "{screen:#?}");
        assert!(screen[10].contains("│line 14 "), "{screen:#?}");
        assert!(screen[11].contains(" 6-14/30 "), "{screen:#?}");
        assert!(!screen[11].contains("K to scroll"));

        // Past the end is clamped to the last page.
        let (screen, _) = render_hover(100, true);
        assert!(screen[10].contains("│line 30 "), "{screen:#?}");
        assert!(screen[11].contains(" 22-30/30 "), "{screen:#?}");
    }

    #[test]
    fn short_hover_has_no_indicator() {
        assert_eq!(indicator(false, 0, 9, 9), None);
        assert_eq!(indicator(true, 2, 9, 20).as_deref(), Some(" 3-11/20 "));
    }

    #[test]
    fn wrapped_rows_count_as_display_rows() {
        let popup = Popup {
            lines: vec!["aaaa bbbb cccc".into(), "x".into()],
            kind: PopupKind::Hover,
            ..Default::default()
        };
        // Word wrap at 9 columns: "aaaa bbbb" / "cccc" / "x".
        assert_eq!(content_rows(&popup, 9), 3);
        assert_eq!(content_rows(&popup, 40), 2);
    }
}
