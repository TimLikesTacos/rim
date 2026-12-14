//! Mouse hit-testing: which thing is at a screen cell.

use ratatui::layout::Rect;
use rim_core::{Editor, Position};

use crate::{gutter_width, regions, text, to_area, view_hscroll};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    /// A row of the file tree.
    Tree(usize),
    /// A fuzzy-search result.
    Finder(usize),
    /// Somewhere in the sidebar that isn't a row.
    Sidebar,
    /// A row of the problems panel.
    Problem(usize),
    /// The problems panel header or empty space in it.
    ProblemsPanel,
    /// The terminal panel.
    Terminal,
    /// The file-name header of a split.
    ViewHeader(usize),
    /// Text (or the gutter) of a split, mapped to a buffer position.
    Text {
        view: usize,
        pos: Position,
    },
    Nothing,
}

pub fn hit_test(screen: Rect, editor: &Editor, x: u16, y: u16) -> Hit {
    let r = regions(screen, editor);
    if let Some(tree) = r.tree.filter(|t| t.contains((x, y).into())) {
        let row = (y - tree.y) as usize;
        if let Some(f) = &editor.tree.finder {
            return match row.checked_sub(1).map(|r| f.scroll + r) {
                Some(i) if i < f.matches.len() => Hit::Finder(i),
                _ => Hit::Sidebar,
            };
        }
        let i = editor.tree.scroll + row;
        return if i < editor.tree.entries.len() {
            Hit::Tree(i)
        } else {
            Hit::Sidebar
        };
    }
    if r.terminal.is_some_and(|t| t.contains((x, y).into())) {
        return Hit::Terminal;
    }
    if let Some(p) = r.problems.filter(|p| p.contains((x, y).into())) {
        let rows = p.height.saturating_sub(1) as usize;
        // The panel shows the location list instead, when there is one.
        let (count, scroll) = match &editor.locations {
            Some(l) => (l.items.len(), crate::locations::scroll(editor, l, rows)),
            None => {
                let count = editor.diagnostics.len();
                (
                    count,
                    editor.problems.scroll.min(count.saturating_sub(rows)),
                )
            }
        };
        return match ((y - p.y) as usize).checked_sub(1).map(|r| scroll + r) {
            Some(i) if i < count => Hit::Problem(i),
            _ => Hit::ProblemsPanel,
        };
    }
    for view in editor.views_in(to_area(r.text)) {
        if view.header && y == view.area.y && x >= view.area.x && x < view.area.right() {
            return Hit::ViewHeader(view.id);
        }
        if !view.text.contains(x, y) {
            continue;
        }
        let buf = view.buffer;
        // Rows are visible lines (a closed fold is one row).
        let row = (y - view.text.y) as usize;
        let mut visible = buf.folds().visible_lines(view.scroll, buf.line_count());
        let last = buf.folds().skip_up(buf.line_count().saturating_sub(1));
        let line = visible.nth(row).unwrap_or(last);
        let gutter = gutter_width(editor, buf);
        let vcol = (x - view.text.x).saturating_sub(gutter) as usize + view_hscroll(editor, &view);
        let tab = editor.config.editor.tab_width.max(1);
        let inlays = crate::line_inlays(editor, &view, line);
        let col = text::col_at_visual_with(&buf.line_string(line), vcol, tab, inlays);
        return Hit::Text {
            view: view.id,
            pos: Position::new(line, col),
        };
    }
    Hit::Nothing
}
