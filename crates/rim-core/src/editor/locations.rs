//! The active location list (search results, references): showing it in
//! the bottom panel and stepping through it.
//!
//! The list takes the problems panel's place while it exists, and the
//! panel's keys (j/k/Enter, mouse clicks: the `Problems*` actions) act on it.
//! Esc / q in the panel drop the list, showing problems again. `]q` / `[q`
//! step through it from the text.

use super::Editor;
use crate::location::LocationList;
use crate::mode::Mode;

impl Editor {
    /// `Action::ShowLocations`: make `list` the active one, show it and
    /// focus the panel (unless busy typing or selecting).
    pub(super) fn show_locations(&mut self, mut list: LocationList) {
        if list.items.is_empty() {
            self.info(format!("{}: no results", list.title));
            return;
        }
        let n = list.items.len();
        self.info(format!(
            "{}: {n} result{}",
            list.title,
            if n == 1 { "" } else { "s" }
        ));
        list.selected = list.selected.min(n - 1);
        self.locations = Some(list);
        self.locations_scroll = 0;
        self.problems.visible = true;
        if matches!(self.mode, Mode::Normal | Mode::Problems) {
            self.set_mode(Mode::Problems);
        }
    }

    /// Drop the active list; the panel shows problems again.
    pub(super) fn close_locations(&mut self) {
        self.locations = None;
        self.locations_scroll = 0;
    }

    /// Move the panel's selection by `n` (no jump).
    pub(super) fn locations_move(&mut self, n: isize) {
        if let Some(l) = &mut self.locations {
            l.selected = l
                .selected
                .saturating_add_signed(n)
                .min(l.items.len().saturating_sub(1));
        }
    }

    /// Select row `i` (clamped).
    pub(super) fn locations_select(&mut self, i: usize) {
        if let Some(l) = &mut self.locations {
            l.selected = i.min(l.items.len().saturating_sub(1));
        }
    }

    /// Enter in the panel: jump to the selected location.
    pub(super) fn open_selected_location(&mut self) {
        if let Some(i) = self.locations.as_ref().map(|l| l.selected) {
            self.goto_location_index(i);
        }
    }

    /// `]q` / `[q`: jump to the next / previous location (wrapping). If the
    /// cursor isn't on the selected one yet, jump there first.
    pub(super) fn location_step(&mut self, forward: bool) {
        let Some(list) = &self.locations else {
            return self.info("no location list (:search <text>)");
        };
        let n = list.items.len();
        let sel = list.selected.min(n.saturating_sub(1));
        let here = list.items.get(sel).is_some_and(|l| {
            self.buffer.path() == Some(l.path.as_path()) && self.reachable(l.pos) == self.cursor
        });
        let i = match (here, forward) {
            (false, _) => sel,
            (true, true) => (sel + 1) % n,
            (true, false) => (sel + n - 1) % n,
        };
        self.goto_location_index(i);
    }

    /// Select location `i` and put the cursor there (in normal mode).
    fn goto_location_index(&mut self, i: usize) {
        let Some(list) = &mut self.locations else {
            return;
        };
        let Some(loc) = list.items.get(i).cloned() else {
            return;
        };
        list.selected = i;
        let n = list.items.len();
        self.open_file(&loc.path);
        if self.buffer.path() != Some(loc.path.as_path()) {
            return; // couldn't open it; open_file said why
        }
        self.set_mode(Mode::Normal);
        self.cursor = self.reachable(loc.pos);
        self.desired_col = self.cursor.col;
        self.info(format!("[{}/{n}] {}", i + 1, loc.text));
    }

    /// Keep the selected location inside the panel's window.
    pub(super) fn clamp_locations_scroll(&mut self) {
        let Some(l) = &self.locations else { return };
        let (len, sel) = (l.items.len(), l.selected);
        let h = self.problems.height.max(1);
        if sel < self.locations_scroll {
            self.locations_scroll = sel;
        } else if sel >= self.locations_scroll + h {
            self.locations_scroll = sel + 1 - h;
        }
        self.locations_scroll = self.locations_scroll.min(len.saturating_sub(h));
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::buffer::{Buffer, Position};
    use crate::location::{Location, LocationList};
    use crate::{Action, Config, Editor, Mode};

    fn files() -> (PathBuf, PathBuf) {
        // A folder per call: tests run in parallel and rewrite these files.
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("rim-core-loc-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.rs"), dir.join("b.rs"));
        std::fs::write(&a, "fn a() {}\nlet foo = 1;\n").unwrap();
        std::fs::write(&b, "foo();\n").unwrap();
        (a, b)
    }

    fn loc(path: &std::path::Path, line: usize, col: usize) -> Location {
        Location {
            path: path.to_path_buf(),
            pos: Position::new(line, col),
            text: "foo".into(),
            highlight: None,
        }
    }

    fn setup() -> (Editor, PathBuf, PathBuf) {
        let (a, b) = files();
        let mut e = Editor::new(Buffer::open(&a).unwrap(), Config::default());
        e.apply(Action::ShowLocations(LocationList {
            title: "search: foo".into(),
            items: vec![loc(&a, 1, 4), loc(&b, 0, 0), loc(&a, 0, 50)],
            selected: 0,
        }));
        (e, a, b)
    }

    #[test]
    fn show_focuses_panel_and_empty_list_is_just_a_message() {
        let (mut e, ..) = setup();
        assert!(e.problems.visible);
        assert_eq!(e.mode, Mode::Problems);
        assert_eq!(e.message.as_ref().unwrap().text, "search: foo: 3 results");

        e.apply(Action::ShowLocations(LocationList {
            title: "search: zzz".into(),
            ..LocationList::default()
        }));
        assert_eq!(e.message.as_ref().unwrap().text, "search: zzz: no results");
        assert_eq!(e.locations.as_ref().unwrap().items.len(), 3);
    }

    #[test]
    fn next_and_prev_step_and_wrap() {
        let (mut e, a, b) = setup();
        e.apply(Action::SetMode(Mode::Normal));
        // First ]q goes to the selected entry itself.
        e.apply(Action::LocationNext);
        assert_eq!(e.buffer.path(), Some(a.as_path()));
        assert_eq!(e.cursor, Position::new(1, 4));
        e.apply(Action::LocationNext);
        assert_eq!(e.buffer.path(), Some(b.as_path()));
        assert_eq!(e.cursor, Position::new(0, 0));
        assert_eq!(e.message.as_ref().unwrap().text, "[2/3] foo");
        // Past the end of the line: clamped, and still counts as "here".
        e.apply(Action::LocationNext);
        assert_eq!(e.cursor, Position::new(0, 8));
        e.apply(Action::LocationNext);
        assert_eq!(e.locations.as_ref().unwrap().selected, 0);
        e.apply(Action::LocationPrev);
        assert_eq!(e.locations.as_ref().unwrap().selected, 2);
        // Moving away and pressing [q returns to the selected one first.
        e.apply(Action::Move(crate::Motion::FileEnd));
        e.apply(Action::LocationPrev);
        assert_eq!(e.locations.as_ref().unwrap().selected, 2);
        assert_eq!(e.cursor, Position::new(0, 8));
    }

    #[test]
    fn panel_keys_act_on_the_list() {
        let (mut e, _, b) = setup();
        e.apply(Action::ProblemsMove(1));
        assert_eq!(e.locations.as_ref().unwrap().selected, 1);
        e.apply(Action::ProblemsLast);
        assert_eq!(e.locations.as_ref().unwrap().selected, 2);
        e.apply(Action::ProblemsFirst);
        e.apply(Action::ProblemsSelect(1));
        e.apply(Action::ProblemsOpen);
        assert_eq!(e.mode, Mode::Normal);
        assert_eq!(e.buffer.path(), Some(b.as_path()));

        // Esc in the panel drops the list but stays in the panel; Esc again
        // goes back to the text.
        e.apply(Action::ToggleProblems);
        assert_eq!(e.mode, Mode::Problems);
        e.apply(Action::CloseLocations);
        assert!(e.locations.is_none());
        assert_eq!(e.mode, Mode::Problems);
        e.apply(Action::CloseLocations);
        assert_eq!(e.mode, Mode::Normal);
        assert!(e.problems.visible);
    }

    #[test]
    fn q_in_panel_closes_list_then_panel() {
        let (mut e, ..) = setup();
        e.apply(Action::ToggleProblems);
        assert!(e.locations.is_none());
        assert!(e.problems.visible);
        e.apply(Action::ToggleProblems);
        assert!(!e.problems.visible);
        assert_eq!(e.mode, Mode::Normal);
    }

    #[test]
    fn scroll_follows_selection() {
        let (mut e, a, _) = setup();
        e.problems.height = 2;
        let items = (0..10).map(|i| loc(&a, i, 0)).collect();
        e.apply(Action::ShowLocations(LocationList {
            title: "t".into(),
            items,
            selected: 0,
        }));
        e.apply(Action::ProblemsMove(5));
        assert_eq!(e.locations_scroll, 4);
        e.apply(Action::ProblemsFirst);
        assert_eq!(e.locations_scroll, 0);
    }
}
