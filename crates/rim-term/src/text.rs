//! Turning one buffer line into styled screen cells.
//!
//! Buffer columns count chars; the screen counts cells. A tab spans up to
//! `tab` cells, wide (CJK, emoji) chars span two. Everything here works in
//! "virtual columns" (cells from the start of the line) and then clips to the
//! visible window `[hscroll, hscroll + width)`.

use ratatui::style::{Color, Style};
use ratatui::text::Span;
use rim_core::{HighlightSpan, InlayHint, Position};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::theme;

/// Cells `c` occupies when it starts at virtual column `vcol`.
pub fn char_width(c: char, vcol: usize, tab: usize) -> usize {
    if c == '\t' {
        tab - vcol % tab
    } else {
        c.width().unwrap_or(1)
    }
}

/// What actually gets drawn for `c` (tabs and control chars are replaced).
fn glyph(c: char) -> char {
    if c == '\t' || c.width().is_some() {
        c
    } else {
        '?'
    }
}

/// Virtual column of char index `col` in `line`.
pub fn visual_col(line: &str, col: usize, tab: usize) -> usize {
    visual_col_with(line, col, tab, &[])
}

/// Cells of the inlay hints drawn before char `i` (those at columns up to
/// `i` not counted yet; `next` is the first one not counted).
fn inlays_before(inlays: &[InlayHint], next: &mut usize, i: usize) -> usize {
    let mut cells = 0;
    while let Some(h) = inlays.get(*next).filter(|h| h.pos.col <= i) {
        cells += h.label.width();
        *next += 1;
    }
    cells
}

/// [`visual_col`] on a line showing `inlays` (sorted by column): a char
/// comes after the hints at its column.
pub fn visual_col_with(line: &str, col: usize, tab: usize, inlays: &[InlayHint]) -> usize {
    let mut next = 0;
    let mut v = 0;
    for (i, c) in line.chars().take(col).enumerate() {
        v += inlays_before(inlays, &mut next, i);
        v += char_width(c, v, tab);
    }
    v + inlays_before(inlays, &mut next, col)
}

/// Char index at screen column `vcol` (inverse of [`visual_col_with`]) on
/// a line showing `inlays`. A column inside a wide char or tab maps to that
/// char, inside a hint to the char after it, past the end to the end.
pub fn col_at_visual_with(line: &str, vcol: usize, tab: usize, inlays: &[InlayHint]) -> usize {
    let mut next = 0;
    let mut v = 0;
    for (i, c) in line.chars().enumerate() {
        v += inlays_before(inlays, &mut next, i);
        if vcol < v {
            return i;
        }
        let w = char_width(c, v, tab);
        if vcol < v + w.max(1) {
            return i;
        }
        v += w;
    }
    line.chars().count()
}

/// Horizontal scroll offset, computed statelessly from the cursor: the
/// minimum shift that keeps the cursor's cell(s) inside `width` columns.
pub fn hscroll(
    line: &str,
    cursor_col: usize,
    tab: usize,
    width: usize,
    inlays: &[InlayHint],
) -> usize {
    let vcol = visual_col_with(line, cursor_col, tab, inlays);
    let cursor_cells = line
        .chars()
        .nth(cursor_col)
        .map_or(1, |c| char_width(c, vcol, tab).max(1));
    (vcol + cursor_cells).saturating_sub(width)
}

/// Char range (`start..end`, exclusive) of `line` covered by a visual
/// selection. `selection` is normalized with an inclusive end. `end` may be
/// `line_len + 1`, meaning the line break is selected too (drawn as one
/// highlighted cell past the end of the line, like vim).
pub fn selection_range(
    selection: Option<(Position, Position)>,
    linewise: bool,
    line: usize,
    line_len: usize,
) -> Option<(usize, usize)> {
    let (start, end) = selection?;
    if line < start.line || line > end.line {
        return None;
    }
    if linewise {
        return Some((0, line_len.max(1)));
    }
    let s = if line == start.line { start.col } else { 0 };
    let e = if line == end.line {
        end.col + 1
    } else {
        line_len + 1
    };
    Some((s, e.min(line_len + 1)))
}

/// Everything drawn over a line's text besides the text itself.
#[derive(Default)]
pub struct Decorations<'a> {
    /// Highlights for this line only, sorted and non-overlapping.
    pub highlights: &'a [HighlightSpan],
    /// Diagnostic underlines, applied in order (later wins).
    pub underlines: Vec<(usize, usize, Color)>,
    pub selection: Option<(usize, usize)>,
    /// Marker drawn right after the text (a closed fold: `⋯ 12 lines`).
    pub marker: Option<(String, Style)>,
    /// Dimmed message shown after the end of the line, if it fits.
    pub eol: Option<(String, Style)>,
    /// Inlay hints drawn between the chars, sorted by column.
    pub inlays: &'a [InlayHint],
    /// Columns of a matched bracket pair on this line (cursor on one).
    pub brackets: Vec<usize>,
}

/// Collects text into spans, merging runs that share a style.
#[derive(Default)]
struct SpanBuilder {
    spans: Vec<Span<'static>>,
    text: String,
    style: Style,
    cells: usize,
}

impl SpanBuilder {
    fn push(&mut self, s: &str, cells: usize, style: Style) {
        if style != self.style && !self.text.is_empty() {
            self.flush();
        }
        self.style = style;
        self.text.push_str(s);
        self.cells += cells;
    }

    fn push_char(&mut self, c: char, cells: usize, style: Style) {
        let mut b = [0u8; 4];
        self.push(c.encode_utf8(&mut b), cells, style);
    }

    fn pad_to(&mut self, cells: usize) {
        if self.cells < cells {
            let n = cells - self.cells;
            self.push(&" ".repeat(n), n, Style::default());
        }
    }

    fn flush(&mut self) {
        let text = std::mem::take(&mut self.text);
        self.spans.push(Span::styled(text, self.style));
    }

    fn finish(mut self) -> Vec<Span<'static>> {
        if !self.text.is_empty() {
            self.flush();
        }
        self.spans
    }
}

/// Render one line of text, clipped to `width` cells starting at virtual
/// column `hscroll`.
pub fn render_line(
    line: &str,
    tab: usize,
    hscroll: usize,
    width: usize,
    deco: &Decorations,
) -> Vec<Span<'static>> {
    let chars: Vec<char> = line.chars().collect();
    let n = chars.len();
    let mut styles = vec![Style::default(); n];
    let mut patch = |start: usize, end: usize, style: Style| {
        for s in &mut styles[start.min(n)..end.min(n)] {
            *s = s.patch(style);
        }
    };
    for h in deco.highlights {
        patch(h.start_col, h.end_col, theme::highlight(h.kind));
    }
    for &(s, e, color) in &deco.underlines {
        patch(s, e, theme::diagnostic_underline(color));
    }
    for &col in &deco.brackets {
        patch(col, col + 1, theme::bracket_match());
    }
    if let Some((s, e)) = deco.selection {
        patch(s, e, theme::selection());
    }

    let right = hscroll + width;
    let mut out = SpanBuilder::default();
    let mut vcol = 0;
    let mut next_inlay = 0;
    // Inlay hints at (or before) char `i`, clipped to the window.
    let mut inlays = |i: usize, vcol: &mut usize, out: &mut SpanBuilder| {
        while let Some(h) = deco.inlays.get(next_inlay).filter(|h| h.pos.col <= i) {
            next_inlay += 1;
            for c in h.label.chars() {
                let w = c.width().unwrap_or(1);
                if *vcol >= hscroll && *vcol + w <= right {
                    out.push_char(glyph(c), w, theme::inlay());
                } else if *vcol < right && *vcol + w > hscroll {
                    // A wide char cut by the window edge.
                    let cells = (*vcol + w).min(right) - (*vcol).max(hscroll);
                    out.push(&" ".repeat(cells), cells, theme::inlay());
                }
                *vcol += w;
            }
        }
    };
    for (i, (&c, &style)) in chars.iter().zip(&styles).enumerate() {
        inlays(i, &mut vcol, &mut out);
        if vcol >= right {
            break;
        }
        let w = char_width(c, vcol, tab);
        let (lo, hi) = (vcol.max(hscroll), (vcol + w).min(right));
        if w == 0 {
            // Combining mark: attach to the previous visible cell.
            if vcol > hscroll {
                out.push_char(c, 0, style);
            }
        } else if lo < hi {
            let g = glyph(c);
            if g == '\t' || hi - lo < w {
                // Tabs, and wide chars cut by the window edge, become spaces.
                out.push(&" ".repeat(hi - lo), hi - lo, style);
            } else {
                out.push_char(g, w, style);
            }
        }
        vcol += w;
    }

    if vcol < right {
        inlays(n, &mut vcol, &mut out);
    }

    // Selected line break: one highlighted cell after the text.
    if deco.selection.is_some_and(|(_, e)| e > n) && (hscroll..right).contains(&vcol) {
        out.pad_to(vcol - hscroll);
        out.push(" ", 1, theme::selection());
    }

    if let Some((marker, style)) = &deco.marker {
        let start = vcol.saturating_sub(hscroll) + 1;
        if start < width {
            out.pad_to(start);
            let marker = truncate(marker, width - start);
            out.push(&marker, marker.width(), *style);
            vcol = hscroll + out.cells;
        }
    }

    if let Some((msg, style)) = &deco.eol {
        const GAP: usize = 2;
        let start = vcol.saturating_sub(hscroll) + GAP;
        if start + 3 < width {
            out.pad_to(start);
            let msg = truncate(msg, width - start);
            out.push(&msg, msg.width(), *style);
        }
    }
    out.finish()
}

/// Cut `s` to at most `width` cells, ending in `…` if anything was cut.
pub fn truncate(s: &str, width: usize) -> String {
    if s.width() <= width {
        return s.to_string();
    }
    if width == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let w = c.width().unwrap_or(0);
        if used + w > width - 1 {
            break;
        }
        out.push(c);
        used += w;
    }
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(spans: &[Span]) -> String {
        spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn widths_with_tabs_and_wide_chars() {
        assert_eq!(visual_col("\tx", 1, 4), 4);
        let hint = |col: usize, label: &str| InlayHint {
            pos: Position::new(0, col),
            label: label.into(),
        };
        // `let x: u8 = 1;` with `: u8` after `x` (col 5).
        let hints = [hint(5, ": u8")];
        let line = "let x = 1;";
        assert_eq!(visual_col_with(line, 4, 4, &hints), 4);
        assert_eq!(visual_col_with(line, 5, 4, &hints), 9);
        assert_eq!(visual_col_with(line, 10, 4, &hints), 14);
        // Clicking on the hint lands after it.
        assert_eq!(col_at_visual_with(line, 6, 4, &hints), 5);
        assert_eq!(col_at_visual_with(line, 9, 4, &hints), 5);
        assert_eq!(col_at_visual_with(line, 10, 4, &hints), 6);
        let deco = Decorations {
            inlays: &hints,
            ..Default::default()
        };
        let drawn: String = render_line(line, 4, 0, 40, &deco)
            .iter()
            .map(|s| s.content.to_string())
            .collect();
        assert_eq!(drawn, "let x: u8 = 1;");
        let clipped: String = render_line(line, 4, 6, 5, &deco)
            .iter()
            .map(|s| s.content.to_string())
            .collect();
        assert_eq!(clipped, " u8 =");
        // A hint at the end of the line.
        let end = [hint(10, " // x")];
        let deco = Decorations {
            inlays: &end,
            ..Default::default()
        };
        let drawn: String = render_line(line, 4, 0, 40, &deco)
            .iter()
            .map(|s| s.content.to_string())
            .collect();
        assert_eq!(drawn, "let x = 1; // x");
        assert_eq!(visual_col("ab\tx", 3, 4), 4);
        assert_eq!(visual_col("日本x", 2, 4), 4);
    }

    #[test]
    fn hscroll_keeps_cursor_visible() {
        let line = "0123456789abcdef";
        assert_eq!(hscroll(line, 5, 4, 10, &[]), 0);
        assert_eq!(hscroll(line, 9, 4, 10, &[]), 0);
        assert_eq!(hscroll(line, 10, 4, 10, &[]), 1);
        assert_eq!(hscroll(line, 15, 4, 10, &[]), 6);
        // Insert mode past the end of the line.
        assert_eq!(hscroll(line, 16, 4, 10, &[]), 7);
        // Wide char under the cursor needs both cells visible.
        assert_eq!(hscroll("abcd日", 4, 4, 5, &[]), 1);
    }

    #[test]
    fn render_clips_window() {
        let d = Decorations::default();
        assert_eq!(text(&render_line("0123456789", 4, 3, 4, &d)), "3456");
        assert_eq!(text(&render_line("\tx", 4, 0, 10, &d)), "    x");
        // Wide char split by the left edge becomes a space.
        assert_eq!(text(&render_line("日本x", 4, 1, 10, &d)), " 本x");
        // ...and by the right edge.
        assert_eq!(text(&render_line("a日", 4, 0, 2, &d)), "a ");
    }

    #[test]
    fn eol_message_truncated() {
        let d = Decorations {
            eol: Some(("rustc: a long message".into(), Style::default())),
            ..Default::default()
        };
        assert_eq!(text(&render_line("ab", 4, 0, 15, &d)), "ab  rustc: a l…");
        // No room: dropped.
        assert_eq!(text(&render_line("abcdef", 4, 0, 8, &d)), "abcdef");
    }

    #[test]
    fn selection_ranges() {
        let sel = Some((Position::new(1, 2), Position::new(3, 1)));
        assert_eq!(selection_range(sel, false, 0, 5), None);
        assert_eq!(selection_range(sel, false, 1, 5), Some((2, 6)));
        assert_eq!(selection_range(sel, false, 2, 0), Some((0, 1)));
        assert_eq!(selection_range(sel, false, 3, 5), Some((0, 2)));
        assert_eq!(selection_range(sel, false, 4, 5), None);
        assert_eq!(selection_range(sel, true, 1, 5), Some((0, 5)));
        assert_eq!(selection_range(sel, true, 2, 0), Some((0, 1)));
        assert_eq!(selection_range(None, false, 1, 5), None);
    }

    #[test]
    fn selected_line_break_drawn() {
        let d = Decorations {
            selection: Some((1, 3)),
            ..Default::default()
        };
        let spans = render_line("ab", 4, 0, 10, &d);
        assert_eq!(text(&spans), "ab ");
        assert_eq!(spans[0].style, Style::default());
        assert_eq!(spans[1].style, theme::selection());
        assert_eq!(spans[1].content, "b ");
    }
}
