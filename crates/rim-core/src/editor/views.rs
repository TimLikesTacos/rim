//! Splits. The active view's state is the editor's own `buffer` / `cursor` /
//! `scroll` (so all editing code is unaware of splits); every other view
//! keeps a [`ViewSlot`] and is swapped in when focused. Several views may show
//! the same document.

use super::{Document, Editor};
use crate::buffer::{Buffer, Position};
use crate::layout::{Area, Direction, SplitDir};
use crate::mode::Mode;

/// Saved state of a view while it isn't the active one.
#[derive(Debug, Clone, Copy)]
pub(super) struct ViewSlot {
    pub doc_id: usize,
    pub cursor: Position,
    pub desired_col: usize,
    pub scroll: usize,
}

/// Everything the UI needs to draw one view.
#[derive(Debug)]
pub struct ViewInfo<'a> {
    pub id: usize,
    /// The document shown (for per-document caches like highlights).
    pub doc_id: usize,
    /// The whole view, header row included.
    pub area: Area,
    /// Where the text goes (below the header, if there is one).
    pub text: Area,
    /// Views get a one-row header (file name) when there is more than one.
    pub header: bool,
    pub buffer: &'a Buffer,
    pub cursor: Position,
    pub scroll: usize,
    pub active: bool,
}

impl Editor {
    /// Tell the editor where views are drawn (set by the UI every frame).
    pub fn set_text_area(&mut self, area: Area) {
        self.text_area = area;
        self.refresh_view_height();
    }

    /// All visible views, in layout order.
    pub fn views(&self) -> Vec<ViewInfo<'_>> {
        self.views_in(self.text_area)
    }

    /// All views laid out in `area`.
    pub fn views_in(&self, area: Area) -> Vec<ViewInfo<'_>> {
        let header = self.layout.leaves().len() > 1;
        self.layout
            .areas(area)
            .into_iter()
            .filter_map(|(id, area)| {
                let active = id == self.active_view;
                let (doc_id, buffer, cursor, scroll) = if active {
                    (self.doc_id, &self.buffer, self.cursor, self.scroll)
                } else {
                    let slot = self.views.get(id)?;
                    let buffer = self.doc_buffer(slot.doc_id)?;
                    let cursor = buffer.clamp(slot.cursor);
                    let scroll = slot.scroll.min(buffer.line_count().saturating_sub(1));
                    (slot.doc_id, buffer, cursor, scroll)
                };
                let text = text_area(area, header);
                Some(ViewInfo {
                    id,
                    doc_id,
                    area,
                    text,
                    header,
                    buffer,
                    cursor,
                    scroll,
                    active,
                })
            })
            .collect()
    }

    pub fn view_count(&self) -> usize {
        self.layout.leaves().len()
    }

    /// The buffer of an open document (`self.buffer` if it's the active one).
    pub fn doc_buffer(&self, id: usize) -> Option<&Buffer> {
        if id == self.doc_id {
            Some(&self.buffer)
        } else {
            self.hidden.iter().find(|d| d.id == id).map(|d| &d.buffer)
        }
    }

    pub(super) fn refresh_view_height(&mut self) {
        let header = self.view_count() > 1;
        if let Some((_, area)) = self
            .layout
            .areas(self.text_area)
            .into_iter()
            .find(|(v, _)| *v == self.active_view)
        {
            self.view_height = (text_area(area, header).height as usize).max(1);
        }
    }

    fn save_active_view(&mut self) {
        let slot = ViewSlot {
            doc_id: self.doc_id,
            cursor: self.cursor,
            desired_col: self.desired_col,
            scroll: self.scroll,
        };
        self.views[self.active_view] = slot;
    }

    /// Is document `id` shown by a view other than the active one?
    pub(super) fn shown_elsewhere(&self, id: usize) -> bool {
        self.layout
            .leaves()
            .into_iter()
            .any(|v| v != self.active_view && self.views[v].doc_id == id)
    }

    /// Split the active view; the new view shows the same file and gets focus.
    pub(super) fn split_view(&mut self, dir: SplitDir) {
        self.leave_editing_modes();
        self.save_active_view();
        let new = self.views.len();
        self.views.push(self.views[self.active_view]);
        self.layout.split(self.active_view, new, dir);
        self.active_view = new;
        self.refresh_view_height();
    }

    /// Close the active view. The file stays open in the background.
    pub(super) fn close_view(&mut self) {
        if self.view_count() <= 1 {
            self.error("this is the only split (:q quits)");
            return;
        }
        let leaves = self.layout.leaves();
        let i = leaves
            .iter()
            .position(|v| *v == self.active_view)
            .unwrap_or(0);
        let closing = self.active_view;
        self.layout.remove(closing);
        let next = self.layout.leaves()[i.saturating_sub(1).min(leaves.len() - 2)];
        self.save_active_view();
        self.focus_view(next);
    }

    /// Make view `v` the active one.
    pub(super) fn focus_view(&mut self, v: usize) {
        if self.mode == Mode::Find {
            self.end_find();
        }
        if v == self.active_view || !self.layout.leaves().contains(&v) {
            if matches!(
                self.mode,
                Mode::Tree | Mode::Problems | Mode::Find | Mode::Terminal
            ) {
                self.set_mode(Mode::Normal);
            }
            return;
        }
        self.leave_editing_modes();
        self.save_active_view();
        let slot = self.views[v];
        if slot.doc_id != self.doc_id
            && let Some(i) = self.hidden.iter().position(|d| d.id == slot.doc_id)
        {
            let doc = self.hidden.remove(i);
            self.swap_in(doc);
        }
        self.active_view = v;
        self.cursor = slot.cursor;
        self.desired_col = slot.desired_col;
        self.scroll = slot.scroll;
        self.clamp_cursor();
        self.refresh_view_height();
        if matches!(
            self.mode,
            Mode::Tree | Mode::Problems | Mode::Find | Mode::Terminal
        ) {
            self.set_mode(Mode::Normal);
        }
    }

    /// Ctrl-arrows: move to the neighbouring view; past the left edge is the
    /// file tree, below the bottom edge the problems panel, then the
    /// terminal panel.
    pub(super) fn focus_direction(&mut self, dir: Direction) {
        match (self.mode, dir) {
            (Mode::Terminal, Direction::Up) if self.problems.visible => {
                self.set_mode(Mode::Problems);
                return;
            }
            (Mode::Problems, Direction::Down) if self.terminal.visible => {
                self.set_mode(Mode::Terminal);
                return;
            }
            (Mode::Tree, Direction::Right) | (Mode::Problems | Mode::Terminal, Direction::Up) => {
                self.set_mode(Mode::Normal);
                return;
            }
            (Mode::Tree | Mode::Problems | Mode::Terminal, _) => return,
            _ => {}
        }
        let at = self.cursor_cell();
        match self
            .layout
            .neighbor(self.text_area, self.active_view, dir, at)
        {
            Some(v) => self.focus_view(v),
            None if dir == Direction::Left && self.tree.visible => self.set_mode(Mode::Tree),
            None if dir == Direction::Down && self.problems.visible => {
                self.set_mode(Mode::Problems)
            }
            None if dir == Direction::Down && self.terminal.visible => {
                self.set_mode(Mode::Terminal)
            }
            None => {}
        }
    }

    /// Roughly where the cursor is on screen (for picking a neighbour level with it).
    fn cursor_cell(&self) -> (u16, u16) {
        let area = self
            .views()
            .into_iter()
            .find(|v| v.active)
            .map(|v| v.text)
            .unwrap_or_default();
        let row = if self.cursor.line < self.scroll {
            0
        } else {
            self.buffer
                .folds()
                .visible_count(self.scroll, self.cursor.line)
                .saturating_sub(1) as u16
        };
        (
            area.x + (self.cursor.col as u16).min(area.width.saturating_sub(1)),
            area.y + row.min(area.height.saturating_sub(1)),
        )
    }

    /// Scroll the active view by `n` lines, keeping the cursor on screen.
    pub(super) fn scroll_view(&mut self, n: isize) {
        // By visible lines: a closed fold is one.
        self.scroll = self.visible_step(self.scroll, n);
        let h = self.view_height.max(1);
        let bottom = self.visible_step(self.scroll, h as isize - 1);
        let line = if self.cursor.line < self.scroll {
            self.scroll
        } else if self.cursor.line > bottom {
            bottom
        } else {
            self.cursor.line
        };
        if line != self.cursor.line {
            self.cursor.line = line;
            self.cursor.col = self.desired_col;
            self.clamp_cursor();
        }
    }

    /// Insert / visual / prompt modes don't survive a change of view.
    fn leave_editing_modes(&mut self) {
        self.commit_pending_undo();
        if !matches!(
            self.mode,
            Mode::Normal | Mode::Tree | Mode::Problems | Mode::Find | Mode::Terminal
        ) {
            self.set_mode(Mode::Normal);
        }
    }

    /// Swap `doc` in as the active document; the current one goes to the
    /// background unless it's an untouched scratch buffer no view shows.
    pub(super) fn swap_in(&mut self, mut doc: Document) {
        self.commit_pending_undo();
        std::mem::swap(&mut self.doc_id, &mut doc.id);
        std::mem::swap(&mut self.buffer, &mut doc.buffer);
        std::mem::swap(&mut self.cursor, &mut doc.cursor);
        std::mem::swap(&mut self.desired_col, &mut doc.desired_col);
        std::mem::swap(&mut self.scroll, &mut doc.scroll);
        std::mem::swap(&mut self.undo_stack, &mut doc.undo_stack);
        std::mem::swap(&mut self.redo_stack, &mut doc.redo_stack);
        let scratch = doc.buffer.path().is_none() && !doc.buffer.is_dirty();
        if !scratch || self.shown_elsewhere(doc.id) {
            self.hidden.push(doc);
        }
        self.clamp_cursor();
    }
}

impl Editor {
    /// One step of resize mode. In the tree or problems panel, that panel
    /// changes size; elsewhere the active split does.
    pub(crate) fn resize(&mut self, dir: Direction) {
        let grow = matches!(dir, Direction::Right | Direction::Up);
        let delta: i32 = if grow { 1 } else { -1 };
        let horizontal = matches!(dir, Direction::Left | Direction::Right);
        let done = match self.mode {
            Mode::Tree | Mode::Find if horizontal => {
                // The text area starts where the sidebar ends.
                let w = (i32::from(self.text_area.x) + delta).max(1) as u16;
                self.tree_width = Some(w);
                format!("tree width {w}")
            }
            Mode::Terminal if !horizontal => {
                let h = (self.terminal.rows as i32 + 1 + delta).max(3) as u16;
                self.terminal.size = Some(h);
                format!("terminal height {h}")
            }
            Mode::Problems if !horizontal => {
                let h = (self.problems.height as i32 + 1 + delta).max(2) as u16;
                self.problems_size = Some(h);
                format!("problems height {h}")
            }
            _ => {
                let axis = if horizontal {
                    SplitDir::Vertical
                } else {
                    SplitDir::Horizontal
                };
                if !self
                    .layout
                    .resize(self.text_area, self.active_view, axis, delta)
                {
                    let way = if horizontal {
                        "side by side"
                    } else {
                        "stacked"
                    };
                    return self.info(format!("no {way} split to resize · {RESIZE_HINT}"));
                }
                let area = self
                    .views()
                    .into_iter()
                    .find(|v| v.active)
                    .map(|v| v.area)
                    .unwrap_or_default();
                format!("split {}×{}", area.width, area.height)
            }
        };
        self.info(format!("{done} · {RESIZE_HINT}"));
    }
}

/// Shown while resize mode is on.
pub(crate) const RESIZE_HINT: &str = "resize: ←→ width, ↑↓ height, Esc done";

fn text_area(area: Area, header: bool) -> Area {
    if header {
        Area::new(
            area.x,
            area.y + 1,
            area.width,
            area.height.saturating_sub(1),
        )
    } else {
        area
    }
}
