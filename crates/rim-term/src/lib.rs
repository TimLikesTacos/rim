//! rim-term: draws an `Editor` with ratatui. Read-only over editor state.

mod completion;
mod diagnostics;
mod hit;
mod locations;
mod out;
mod popup;
mod problems;
mod status;
mod terminal;
mod text;
pub mod theme;
mod tree;

use ratatui::Frame;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::cursor::SetCursorStyle;
use ratatui::crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{EnterAlternateScreen, enable_raw_mode};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use std::collections::HashMap;

use rim_core::{
    Area, Buffer, Diagnostic, Editor, HighlightSpan, InlayHint, Misspelling, Mode, Position,
    ViewInfo,
};

pub use hit::{Hit, hit_test};
pub use popup::rows as popup_rows;
pub use text::{hscroll, visual_col};

/// The terminal rim draws on (see [`out`] for why not plain stdout).
pub type Term = Terminal<CrosstermBackend<out::Out>>;

/// Enter raw mode + alternate screen with mouse reporting on. Installs a
/// panic hook that restores the terminal.
pub fn init() -> Term {
    let _ = enable_raw_mode();
    // Bracketed paste: a paste arrives as one event, not as keystrokes
    // (which would auto-indent every line and run as commands in normal mode).
    let _ = execute!(
        std::io::stdout(),
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste
    );
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore();
        previous(info);
    }));
    Terminal::new(CrosstermBackend::new(out::Out::default())).expect("terminal size")
}

pub fn restore() {
    let _ = execute!(
        std::io::stdout(),
        DisableMouseCapture,
        DisableBracketedPaste,
        SetCursorStyle::DefaultUserShape
    );
    ratatui::restore();
}

/// Bar cursor in insert mode, block elsewhere.
pub fn set_cursor_style(mode: Mode) {
    let style = match mode {
        Mode::Insert => SetCursorStyle::SteadyBar,
        _ => SetCursorStyle::SteadyBlock,
    };
    let _ = execute!(std::io::stdout(), style);
}

/// Rows the problems panel takes (header included), 0 when hidden.
fn problems_height(total_height: u16, editor: &Editor) -> u16 {
    if editor.problems.visible {
        let max = total_height.saturating_sub(6).max(2);
        editor
            .problems_size
            .unwrap_or((total_height / 3).clamp(4, 12))
            .clamp(2, max)
    } else {
        0
    }
}

/// Rows the terminal panel takes (header included), 0 when hidden.
fn terminal_height(total_height: u16, editor: &Editor) -> u16 {
    if !editor.terminal.visible {
        return 0;
    }
    let max = total_height.saturating_sub(6).max(3);
    editor
        .terminal
        .size
        .unwrap_or((total_height * 2 / 5).clamp(8, 30))
        .clamp(3, max)
}

/// Rows of problems the panel can list (its header excluded).
pub fn problems_rows(total_height: u16, editor: &Editor) -> usize {
    problems_height(total_height, editor).saturating_sub(1) as usize
}

/// Highlight spans per document id (see [`rim_core::ViewInfo::doc_id`]).
pub type Highlights = HashMap<usize, Vec<HighlightSpan>>;

/// Where everything goes on screen.
#[derive(Debug, Clone, Copy)]
pub struct Regions {
    /// File tree sidebar (border included), if visible.
    pub tree: Option<Rect>,
    /// Problems panel (header included), if visible.
    pub problems: Option<Rect>,
    /// Terminal panel (header included), if visible.
    pub terminal: Option<Rect>,
    /// All views (splits) together.
    pub text: Rect,
    pub status: Rect,
    pub command: Rect,
}

pub fn regions(total: Rect, editor: &Editor) -> Regions {
    let [main, problems, terminal, status, command] = Layout::vertical([
        Constraint::Min(1),
        Constraint::Length(problems_height(total.height, editor)),
        Constraint::Length(terminal_height(total.height, editor)),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(total);
    let (tree, text) = if editor.tree.visible {
        let [tree, rest] = Layout::horizontal([
            Constraint::Length(tree::width(main.width, editor.tree_width)),
            Constraint::Min(1),
        ])
        .areas(main);
        (Some(tree), rest)
    } else {
        (None, main)
    };
    Regions {
        tree,
        problems: editor.problems.visible.then_some(problems),
        terminal: editor.terminal.visible.then_some(terminal),
        text,
        status,
        command,
    }
}

/// Convert between ratatui and rim-core rectangles.
pub fn to_area(r: Rect) -> Area {
    Area::new(r.x, r.y, r.width, r.height)
}

fn to_rect(a: Area) -> Rect {
    Rect::new(a.x, a.y, a.width, a.height)
}

pub fn draw(frame: &mut Frame, editor: &Editor, highlights: &Highlights) {
    let (selection, linewise) = (editor.selection(), editor.mode == Mode::VisualLine);
    draw_with_selection(frame, editor, highlights, selection, linewise);
}

/// Like [`draw`], with an explicit visual selection (normalized, inclusive
/// end) for the active view. `linewise` selects whole lines.
pub fn draw_with_selection(
    frame: &mut Frame,
    editor: &Editor,
    highlights: &Highlights,
    selection: Option<(Position, Position)>,
    linewise: bool,
) {
    let r = regions(frame.area(), editor);
    if let Some(area) = r.problems {
        match &editor.locations {
            Some(list) => locations::draw(frame, area, editor, list),
            None => problems::draw(frame, area, editor),
        }
    }
    if let Some(area) = r.tree {
        tree::draw(frame, area, editor);
    }
    if let Some(area) = r.terminal {
        terminal::draw(frame, area, editor);
    }
    let views = editor.views_in(to_area(r.text));
    for view in &views {
        let hl = highlights.get(&view.doc_id).map_or(&[][..], Vec::as_slice);
        let sel = if view.active { selection } else { None };
        draw_view(frame, editor, view, hl, sel, linewise);
        // Separator to the right of views that don't touch the right edge.
        if view.area.right() < r.text.right() {
            let x = view.area.right();
            let sep: Vec<Line> = (0..view.area.height).map(|_| Line::from("│")).collect();
            frame.render_widget(
                Paragraph::new(sep).style(theme::tree_border()),
                Rect::new(x, view.area.y, 1, view.area.height),
            );
        }
    }
    status::draw_status(frame, r.status, editor, status::spinner_now());
    status::draw_bottom(frame, r.command, editor);
    if let Some(c) = &editor.completion {
        completion::draw(frame, &r, editor, c);
    }
    if let Some(p) = &editor.popup {
        popup::draw(frame, &r, editor, p);
    }
}

/// Width of the line-number part of the gutter (0 when disabled).
fn number_width(editor: &Editor, buf: &Buffer) -> usize {
    if !editor.config.editor.line_numbers {
        return 0;
    }
    (buf.line_count().to_string().len() + 1).max(3)
}

/// Total gutter width: sign column, line numbers, one space.
pub fn gutter_width(editor: &Editor, buf: &Buffer) -> u16 {
    (1 + number_width(editor, buf) + 1) as u16
}

fn gutter(
    editor: &Editor,
    buf: &Buffer,
    cursor_line: usize,
    diags: &[&Diagnostic],
    line_idx: usize,
) -> Vec<Span<'static>> {
    let sign = match diagnostics::sign(diags, line_idx) {
        Some((c, style)) => Span::styled(c.to_string(), style),
        None if buf.notes().at(line_idx).is_some() => Span::styled("N", theme::note_sign()),
        None => Span::raw(" "),
    };
    let width = number_width(editor, buf);
    let n = if editor.config.editor.relative_line_numbers && line_idx != cursor_line {
        // Rows apart on screen, so `5j` lands on the line marked 5.
        buf.folds().row_distance(line_idx, cursor_line)
    } else {
        line_idx + 1
    };
    let style = if line_idx == cursor_line {
        theme::line_number_current()
    } else {
        theme::line_number()
    };
    let number = if width > 0 {
        format!("{n:>width$} ")
    } else {
        " ".to_string()
    };
    vec![sign, Span::styled(number, style)]
}

/// Highlights for `line`, assuming `all` is sorted by line.
fn line_highlights(all: &[HighlightSpan], line: usize) -> &[HighlightSpan] {
    let start = all.partition_point(|h| h.line < line);
    let len = all[start..].partition_point(|h| h.line == line);
    &all[start..start + len]
}

/// Horizontal scroll of a view (stateless: keeps its cursor visible).
pub fn view_hscroll(editor: &Editor, view: &ViewInfo) -> usize {
    let tab = editor.config.editor.tab_width.max(1);
    let text_w = view
        .text
        .width
        .saturating_sub(gutter_width(editor, view.buffer)) as usize;
    text::hscroll(
        &view.buffer.line_string(view.cursor.line),
        view.cursor.col,
        tab,
        text_w,
        line_inlays(editor, view, view.cursor.line),
    )
}

/// The inlay hints shown on `line` of `view`: none when they're off, and
/// none on the line being typed on (they'd sit in the way until refreshed).
pub(crate) fn line_inlays<'a>(
    editor: &Editor,
    view: &ViewInfo<'a>,
    line: usize,
) -> &'a [InlayHint] {
    let typing = view.active && editor.mode == Mode::Insert && line == view.cursor.line;
    if !editor.inlay_hints || typing {
        return &[];
    }
    view.buffer.inlays().on_line(line)
}

fn draw_view(
    frame: &mut Frame,
    editor: &Editor,
    view: &ViewInfo,
    highlights: &[HighlightSpan],
    selection: Option<(Position, Position)>,
    linewise: bool,
) {
    if view.header {
        let name = view
            .buffer
            .path()
            .and_then(|p| p.file_name())
            .map_or_else(|| "[scratch]".into(), |n| n.to_string_lossy().into_owned());
        let dirty = if view.buffer.is_dirty() { " [+]" } else { "" };
        let style = if view.active {
            theme::view_header_active()
        } else {
            theme::view_header()
        };
        let text = format!(" {name}{dirty}");
        let pad = (view.area.width as usize).saturating_sub(text.chars().count());
        frame.render_widget(
            Paragraph::new(Line::from(format!("{text}{}", " ".repeat(pad)))).style(style),
            Rect::new(view.area.x, view.area.y, view.area.width, 1),
        );
    }

    let area = to_rect(view.text);
    let tab = editor.config.editor.tab_width.max(1);
    let buf = view.buffer;
    let gutter_w = gutter_width(editor, buf);
    let text_w = (area.width.saturating_sub(gutter_w)) as usize;
    let cursor_line = buf.line_string(view.cursor.line);
    let hscroll = view_hscroll(editor, view);
    let path = buf.path();
    let diags: Vec<&Diagnostic> = editor
        .diagnostics
        .iter()
        .filter(|d| path.is_some() && Some(d.path.as_path()) == path)
        .collect();

    let misspelled: &[Misspelling] = if editor.spell_check {
        editor
            .misspellings
            .get(&view.doc_id)
            .map_or(&[][..], Vec::as_slice)
    } else {
        &[]
    };

    // The bracket under the cursor and its match (active view only).
    let brackets = if view.active && !editor.mode.is_prompt() {
        buf.bracket_match(view.cursor, editor.mode == Mode::Insert)
    } else {
        None
    };
    let mut lines = Vec::with_capacity(area.height as usize);
    // Closed folds take one row (their header); the lines they hide are skipped.
    let mut visible = buf.folds().visible_lines(view.scroll, buf.line_count());
    for _ in 0..area.height as usize {
        let Some(line_idx) = visible.next() else {
            lines.push(Line::from(Span::styled("~", theme::tilde())));
            continue;
        };
        let line = buf.line_string(line_idx);
        let line_len = line.chars().count();
        // Spelling first: diagnostics on the same chars win.
        let mut underlines: Vec<(usize, usize, ratatui::style::Color)> = misspelled
            .iter()
            .filter(|m| m.line == line_idx)
            .map(|m| (m.start_col, m.end_col, theme::SPELLING))
            .collect();
        underlines.extend(diagnostics::underlines(&diags, line_idx, line_len));
        let marker = buf.folds().shown_fold(line_idx).map(|f| {
            let n = f.len();
            let s = if n == 1 { "" } else { "s" };
            (format!(" ⋯ {n} line{s} "), theme::fold_marker())
        });
        let deco = text::Decorations {
            highlights: line_highlights(highlights, line_idx),
            underlines,
            selection: text::selection_range(selection, linewise, line_idx, line_len),
            marker,
            // A note was written on purpose: it beats a diagnostic, whose
            // sign and underline still show.
            inlays: line_inlays(editor, view, line_idx),
            brackets: brackets
                .into_iter()
                .flat_map(|(a, b)| [a, b])
                .filter(|p| p.line == line_idx)
                .map(|p| p.col)
                .collect(),
            eol: buf
                .notes()
                .at(line_idx)
                .map(|n| (format!("note: {}", n.text), theme::note()))
                .or_else(|| diagnostics::eol_message(&diags, line_idx)),
        };
        let mut spans = gutter(editor, buf, view.cursor.line, &diags, line_idx);
        spans.extend(text::render_line(&line, tab, hscroll, text_w, &deco));
        lines.push(Line::from(spans));
    }
    frame.render_widget(Paragraph::new(lines), area);

    // Text cursor only in the active view, and not while typing in the
    // bottom line or browsing the tree / problems.
    if !view.active
        || editor.mode.is_prompt()
        || matches!(
            editor.mode,
            Mode::Tree | Mode::Find | Mode::Problems | Mode::Terminal
        )
    {
        return;
    }
    if let Some(row) = cursor_row(view, area.height) {
        let inlays = line_inlays(editor, view, view.cursor.line);
        let vcol = text::visual_col_with(&cursor_line, view.cursor.col, tab, inlays) - hscroll;
        let x = (area.x + gutter_w + vcol as u16).min(area.right().saturating_sub(1));
        frame.set_cursor_position((x, area.y + row));
    }
}

/// The cursor's row in its view's text area, `height` rows tall, or None
/// when it's scrolled out of sight. A closed fold takes one row, so this
/// isn't simply `cursor.line - scroll`.
pub(crate) fn cursor_row(view: &ViewInfo, height: u16) -> Option<u16> {
    let folds = view.buffer.folds();
    let top = folds.skip_up(view.scroll);
    let row = (view.cursor.line >= top)
        .then(|| folds.visible_count(top, view.cursor.line).saturating_sub(1))?;
    (row < height as usize).then_some(row as u16)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::style::Modifier;
    use rim_core::{Buffer, Config, DiagnosticSource, HighlightKind, Severity};

    fn editor(text: &str) -> Editor {
        Editor::new(Buffer::from_text(text), Config::default())
    }

    /// Editor whose buffer has a path, so diagnostics attach to it.
    fn editor_with_path(text: &str, name: &str) -> Editor {
        let dir = std::env::temp_dir().join(format!("rim-term-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        Editor::new(Buffer::open(&path).unwrap(), Config::default())
    }

    fn diag(
        e: &Editor,
        line: usize,
        cols: (usize, usize),
        severity: Severity,
        source: DiagnosticSource,
        message: &str,
    ) -> Diagnostic {
        Diagnostic {
            path: e.buffer.path().unwrap().to_path_buf(),
            start: Position::new(line, cols.0),
            end: Position::new(line, cols.1),
            severity,
            source,
            code: None,
            message: message.into(),
            detail: None,
        }
    }

    fn render(e: &Editor, hl: &[HighlightSpan], w: u16, h: u16) -> Terminal<TestBackend> {
        render_sel(e, hl, w, h, None, false)
    }

    fn render_sel(
        e: &Editor,
        hl: &[HighlightSpan],
        w: u16,
        h: u16,
        sel: Option<(Position, Position)>,
        linewise: bool,
    ) -> Terminal<TestBackend> {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        let hl: Highlights = HashMap::from([(e.doc_id, hl.to_vec())]);
        t.draw(|f| draw_with_selection(f, e, &hl, sel, linewise))
            .unwrap();
        t
    }

    fn row(t: &Terminal<TestBackend>, y: u16) -> String {
        let buf = t.backend().buffer();
        (0..buf.area.width)
            .map(|x| buf[(x, y)].symbol())
            .collect::<String>()
    }

    #[test]
    fn basic_layout() {
        let e = editor("fn main() {}\n");
        let mut t = render(&e, &[], 30, 5);
        assert_eq!(row(&t, 0), "   1 fn main() {}             ");
        // The final newline is not a line of its own (core contract).
        assert!(row(&t, 1).starts_with('~'));
        assert!(row(&t, 2).starts_with('~'));
        assert!(row(&t, 3).starts_with(" NORMAL  [scratch]"));
        assert!(
            row(&t, 3).trim_end().ends_with("1:1  100%"),
            "{}",
            row(&t, 3)
        );
        assert_eq!(t.get_cursor_position().unwrap(), (5, 0).into());
    }

    #[test]
    fn highlight_colors_applied() {
        let e = editor("fn main");
        let hl = [HighlightSpan {
            line: 0,
            start_col: 0,
            end_col: 2,
            kind: HighlightKind::Keyword,
        }];
        let t = render(&e, &hl, 20, 3);
        let buf = t.backend().buffer();
        let kw = theme::highlight(HighlightKind::Keyword).fg;
        assert_eq!(Some(buf[(5, 0)].fg), kw);
        assert_eq!(Some(buf[(6, 0)].fg), kw);
        assert_ne!(Some(buf[(8, 0)].fg), kw);
    }

    #[test]
    fn cursor_after_tab_and_wide_chars() {
        let mut e = editor("\t日本x");
        e.cursor.col = 3;
        let mut t = render(&e, &[], 20, 3);
        // gutter 6 + tab 4 + two wide chars 4.
        assert_eq!(t.get_cursor_position().unwrap(), (13, 0).into());
        assert_eq!(row(&t, 0).trim_end(), "   1     日 本 x");
    }

    #[test]
    fn horizontal_scroll() {
        let mut e = editor("abcdefghijklmnopqrstuvwxyz\nshort");
        e.cursor.col = 20;
        let mut t = render(&e, &[], 16, 4);
        // 10 text columns; cursor (u, vcol 20) lands in the last one.
        assert_eq!(row(&t, 0), "   1 klmnopqrstu");
        assert_eq!(row(&t, 1), "   2            ");
        assert_eq!(t.get_cursor_position().unwrap(), (15, 0).into());
    }

    #[test]
    fn diagnostics_signs_underlines_and_eol() {
        let mut e = editor_with_path("let a = 1;\nlet b = 2;\nlet c = 3;\n", "diag.rs");
        e.diagnostics = vec![
            diag(
                &e,
                0,
                (4, 5),
                Severity::Error,
                DiagnosticSource::Compiler,
                "bad a",
            ),
            diag(
                &e,
                1,
                (4, 5),
                Severity::Warning,
                DiagnosticSource::Clippy,
                "lint b",
            ),
            diag(
                &e,
                1,
                (4, 5),
                Severity::Warning,
                DiagnosticSource::Compiler,
                "warn b",
            ),
            diag(
                &e,
                2,
                (4, 5),
                Severity::Warning,
                DiagnosticSource::Clippy,
                "lint c",
            ),
        ];
        let t = render(&e, &[], 60, 6);
        assert_eq!(row(&t, 0).trim_end(), "E  1 let a = 1;  rustc: bad a");
        assert_eq!(row(&t, 1).trim_end(), "W  2 let b = 2;  rustc: warn b");
        assert_eq!(row(&t, 2).trim_end(), "C  3 let c = 3;  clippy: lint c");

        let buf = t.backend().buffer();
        assert_eq!(buf[(0, 0)].fg, theme::ERROR);
        assert_eq!(buf[(0, 2)].fg, theme::CLIPPY);
        let a = &buf[(9, 0)];
        assert!(a.modifier.contains(Modifier::UNDERLINED));
        assert_eq!(a.underline_color, theme::ERROR);
        assert!(!buf[(10, 0)].modifier.contains(Modifier::UNDERLINED));
        // Compiler underline wins over clippy at the same severity.
        assert_eq!(buf[(9, 1)].underline_color, theme::WARNING);
        assert_eq!(buf[(9, 2)].underline_color, theme::CLIPPY);
        assert!(buf[(17, 2)].modifier.contains(Modifier::DIM));

        let status = row(&t, 4);
        assert!(status.contains("rustc ✖1 ⚠1 │ clippy ⚠2"), "{status}");
    }

    #[test]
    fn running_checks_show_spinner() {
        let mut e = editor("x");
        e.checks_running = vec![DiagnosticSource::Clippy];
        let mut t = Terminal::new(TestBackend::new(40, 3)).unwrap();
        t.draw(|f| status::draw_status(f, f.area(), &e, '…'))
            .unwrap();
        let status = row(&t, 0);
        assert!(status.contains("   clippy …"), "{status}");
        assert!(!status.contains("rustc"), "{status}");
    }

    #[test]
    fn selection_drawn() {
        let e = editor("abcd\nefgh\nijkl");
        let sel = Some((Position::new(0, 2), Position::new(1, 1)));
        let t = render_sel(&e, &[], 20, 5, sel, false);
        let buf = t.backend().buffer();
        let bg = theme::selection().bg.unwrap();
        let selected = |x: u16, y: u16| buf[(x, y)].bg == bg;
        // Line 0: "cd" plus the line break cell.
        assert!(!selected(6, 0));
        assert!(selected(7, 0) && selected(8, 0) && selected(9, 0));
        assert!(!selected(10, 0));
        // Line 1: "ef".
        assert!(selected(5, 1) && selected(6, 1) && !selected(7, 1));
        assert!(!selected(5, 2));

        let t = render_sel(&e, &[], 20, 5, sel, true);
        let buf = t.backend().buffer();
        let selected = |x: u16, y: u16| buf[(x, y)].bg == bg;
        assert!((5..9).all(|x| selected(x, 0) && selected(x, 1)));
        assert!(!selected(9, 0) && !selected(5, 2));
    }

    #[test]
    fn folds_and_misspellings_drawn() {
        use rim_core::{Action, Misspelling, Motion};
        let mut e = editor("fn a() {\n    one();\n    two();\n}\n// teh end\n");
        e.view_height = 4;
        e.apply(Action::FoldClose);
        e.apply(Action::Move(Motion::Down));
        e.misspellings.insert(
            e.doc_id,
            vec![Misspelling {
                line: 4,
                start_col: 3,
                end_col: 6,
            }],
        );
        let mut t = render(&e, &[], 40, 6);
        assert_eq!(row(&t, 0).trim_end(), "   1 fn a() {  ⋯ 2 lines");
        assert_eq!(row(&t, 1).trim_end(), "   4 }");
        assert_eq!(row(&t, 2).trim_end(), "   5 // teh end");
        assert!(row(&t, 3).starts_with('~'));
        // The cursor is on `}`, the second row.
        assert_eq!(t.get_cursor_position().unwrap(), (5, 1).into());
        let buf = t.backend().buffer();
        let under = |x: u16| buf[(x, 2)].modifier.contains(Modifier::UNDERLINED);
        assert!(!under(7) && under(8) && under(10) && !under(11));
        assert_eq!(buf[(8, 2)].underline_color, theme::SPELLING);
        // Clicks map rows to visible lines; spell checking can be off.
        let screen = Rect::new(0, 0, 40, 6);
        assert_eq!(
            hit_test(screen, &e, 6, 2),
            Hit::Text {
                view: 0,
                pos: Position::new(4, 1)
            }
        );
        e.spell_check = false;
        let t = render(&e, &[], 40, 6);
        assert!(
            !t.backend().buffer()[(8, 2)]
                .modifier
                .contains(Modifier::UNDERLINED)
        );
    }

    #[test]
    fn long_message_truncated() {
        let mut e = editor("x");
        e.error("this is a very long error message that will not fit");
        let t = render(&e, &[], 20, 4);
        assert_eq!(row(&t, 3), "this is a very long…");
    }

    #[test]
    fn long_command_line_scrolls() {
        let mut e = editor("x");
        e.mode = Mode::Command;
        e.command_line = "abcdefghijklmnopqrstuvwxyz".into();
        let mut t = render(&e, &[], 10, 4);
        assert_eq!(row(&t, 3), "rstuvwxyz ");
        assert_eq!(t.get_cursor_position().unwrap(), (9, 3).into());
    }

    #[test]
    fn line_numbers_off_keeps_sign_column() {
        let mut e = editor("ab");
        e.config.editor.line_numbers = false;
        let mut t = render(&e, &[], 10, 3);
        assert_eq!(row(&t, 0), "  ab      ");
        assert_eq!(t.get_cursor_position().unwrap(), (2, 0).into());
    }

    #[test]
    fn tree_sidebar() {
        use rim_core::{FileTree, TreeEntry};
        let mut e = editor("fn main() {}");
        let entry = |p: &str, depth, is_dir, expanded| TreeEntry {
            path: format!("/p/{p}").into(),
            depth,
            is_dir,
            expanded,
        };
        e.tree = FileTree::new("/p".into());
        e.tree.entries = vec![
            entry("src", 0, true, true),
            entry("src/main.rs", 1, false, false),
            entry("Cargo.toml", 0, false, false),
        ];
        e.tree.visible = true;
        e.tree.selected = 1;
        e.mode = Mode::Tree;
        let t = render(&e, &[], 60, 6);
        assert!(row(&t, 0).starts_with("▾ src/"), "{}", row(&t, 0));
        assert!(row(&t, 1).starts_with("    main.rs"));
        assert!(row(&t, 2).starts_with("  Cargo.toml"));
        // Sidebar is 20 wide (60 / 3) with a border; text starts after it.
        assert_eq!(row(&t, 0).chars().nth(19), Some('│'));
        assert!(
            row(&t, 0)[row(&t, 0).char_indices().nth(20).unwrap().0..].contains("fn main() {}")
        );
        // The selected row is highlighted.
        assert!(t.backend().buffer()[(1, 1)].bg != ratatui::style::Color::Reset);
    }

    #[test]
    fn splits_render_side_by_side_with_headers() {
        use rim_core::{Action, SplitDir};
        let mut e = editor("left text");
        e.apply(Action::Split(SplitDir::Vertical));
        let mut t = render(&e, &[], 41, 6);
        let top = row(&t, 0);
        // Two 20-wide views around a 1-col separator, each with a header.
        assert!(top.starts_with(" [scratch]"), "{top}");
        assert_eq!(top.chars().nth(20), Some('│'));
        assert!(row(&t, 1).contains("left text"));
        assert_eq!(row(&t, 1).matches("left text").count(), 2);
        // Cursor is in the active (right, new) view.
        let (x, y) = t.get_cursor_position().map(|p| (p.x, p.y)).unwrap();
        assert!(x > 20 && y == 1, "cursor at {x},{y}");
    }

    #[test]
    fn location_list_replaces_problems_panel() {
        use rim_core::{Action, Location, LocationList};
        let mut e = editor("x");
        e.tree = rim_core::FileTree::new("/p".into());
        let loc = |line, text: &str| Location {
            path: "/p/src/main.rs".into(),
            pos: Position::new(line, 4),
            text: text.into(),
            highlight: Some(4..7),
        };
        e.apply(Action::ShowLocations(LocationList {
            title: "search: foo".into(),
            items: vec![loc(0, "let foo = 1;"), loc(9, "foo();"), loc(20, "x")],
            selected: 0,
        }));
        e.problems.height = 2;
        e.apply(Action::ProblemsMove(2));
        // 10 rows: panel is 4 (header + 3), from row 6 down to the status line.
        let t = render(&e, &[], 50, 12);
        let header = row(&t, 6);
        assert!(header.starts_with(" search: foo (3) "), "{header}");
        assert!(
            header.trim_end().ends_with("Enter: jump  q: close"),
            "{header}"
        );
        assert_eq!(row(&t, 7).trim_end(), " src/main.rs:1:5  let foo = 1;");
        assert_eq!(row(&t, 8).trim_end(), " src/main.rs:10:5  foo();");
        assert_eq!(row(&t, 9).trim_end(), " src/main.rs:21:5  x");
        assert!(row(&t, 10).starts_with(" RESULTS "), "{}", row(&t, 10));
        let buf = t.backend().buffer();
        let sel = theme::tree_selected_focused().bg;
        assert_eq!(Some(buf[(3, 9)].bg), sel);
        assert_ne!(Some(buf[(3, 8)].bg), sel);
        let screen = Rect::new(0, 0, 50, 12);
        assert_eq!(hit_test(screen, &e, 3, 8), Hit::Problem(1));
        assert_eq!(hit_test(screen, &e, 3, 6), Hit::ProblemsPanel);

        // Closing the list brings the problems back.
        e.apply(Action::CloseLocations);
        let t = render(&e, &[], 50, 12);
        assert!(row(&t, 6).starts_with(" PROBLEMS (0)"), "{}", row(&t, 6));
        assert!(row(&t, 10).starts_with(" PROBLEMS "), "{}", row(&t, 10));
    }

    #[test]
    fn mouse_hit_test() {
        use rim_core::{Action, FileTree, SplitDir, TreeEntry};
        let mut e = editor("fn main() {}\n\tlet x = 1;");
        e.tree = FileTree::new("/p".into());
        e.tree.entries = vec![TreeEntry {
            path: "/p/a.rs".into(),
            depth: 0,
            is_dir: false,
            expanded: false,
        }];
        e.tree.visible = true;
        let screen = Rect::new(0, 0, 60, 10);
        // Sidebar is 20 wide: row 0 is the entry, row 1 is empty space.
        assert_eq!(hit_test(screen, &e, 3, 0), Hit::Tree(0));
        assert_eq!(hit_test(screen, &e, 3, 1), Hit::Sidebar);
        // Text starts after the 20-col sidebar and a 5-col gutter.
        assert_eq!(
            hit_test(screen, &e, 25 + 3, 0),
            Hit::Text {
                view: 0,
                pos: Position::new(0, 3)
            }
        );
        // The tab is 4 cells wide: cells 0..4 are the tab, 4 is 'l'.
        assert_eq!(
            hit_test(screen, &e, 25 + 2, 1),
            Hit::Text {
                view: 0,
                pos: Position::new(1, 0)
            }
        );
        assert_eq!(
            hit_test(screen, &e, 25 + 4, 1),
            Hit::Text {
                view: 0,
                pos: Position::new(1, 1)
            }
        );
        // Gutter and past the end of the file.
        assert_eq!(
            hit_test(screen, &e, 21, 5),
            Hit::Text {
                view: 0,
                pos: Position::new(1, 0)
            }
        );
        assert_eq!(
            hit_test(screen, &e, 59, 0),
            Hit::Text {
                view: 0,
                pos: Position::new(0, 12)
            }
        );
        // Status line.
        assert_eq!(hit_test(screen, &e, 30, 8), Hit::Nothing);

        e.apply(Action::Split(SplitDir::Horizontal));
        assert_eq!(hit_test(screen, &e, 30, 0), Hit::ViewHeader(0));
        assert!(matches!(
            hit_test(screen, &e, 30, 5),
            Hit::ViewHeader(1) | Hit::Text { view: 1, .. }
        ));
    }
}
