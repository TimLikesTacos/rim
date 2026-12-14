//! Notes on lines (`Space n`, `:note`, `]n` / `[n`, `:notes`). The notes
//! themselves and their file are in [`crate::note`]; this is the editor's
//! side: which buffer gets which notes, and keeping the file up to date.

use super::Editor;
use crate::buffer::{Buffer, Position};
use crate::location::{Location, LocationList};
use crate::mode::Mode;
use crate::note::NoteStore;

impl Editor {
    /// Use `store` for notes (the app loads it for the project) and give
    /// every open file its notes.
    pub fn set_note_store(&mut self, store: NoteStore) {
        self.note_store = Some(store);
        let mut buffers: Vec<&mut Buffer> = std::iter::once(&mut self.buffer)
            .chain(self.hidden.iter_mut().map(|d| &mut d.buffer))
            .collect();
        for b in &mut buffers {
            if let (Some(store), Some(path)) = (&self.note_store, b.path()) {
                *b.notes_mut() = store.notes_for(path, b.text());
            }
        }
    }

    /// Give a just-opened buffer its notes.
    pub(super) fn attach_notes(&self, buffer: &mut Buffer) {
        if let (Some(store), Some(path)) = (&self.note_store, buffer.path()) {
            *buffer.notes_mut() = store.notes_for(path, buffer.text());
        }
    }

    /// Write the active buffer's notes (with their lines as they are now)
    /// to the notes file. Loud if that fails.
    pub(super) fn store_notes(&mut self) {
        let (Some(store), Some(path)) = (&mut self.note_store, self.buffer.path()) else {
            return;
        };
        if let Err(e) = store.update(path, self.buffer.notes(), self.buffer.text()) {
            self.error(e);
        }
    }

    /// [`Self::store_notes`] for every open file.
    pub(super) fn store_all_notes(&mut self) {
        let Some(store) = &mut self.note_store else {
            return;
        };
        let mut errors = Vec::new();
        for b in std::iter::once(&self.buffer).chain(self.hidden.iter().map(|d| &d.buffer)) {
            if let Some(path) = b.path()
                && let Err(e) = store.update(path, b.notes(), b.text())
            {
                errors.push(e);
            }
        }
        if let Some(e) = errors.into_iter().next() {
            self.error(e);
        }
    }

    /// `Space n`: type the cursor line's note, starting from what's there.
    pub(super) fn edit_note(&mut self) {
        if self.buffer.path().is_none() {
            return self.error("save the file first: notes are kept per file");
        }
        let text = self
            .buffer
            .notes()
            .at(self.cursor.line)
            .map(|n| n.text.clone())
            .unwrap_or_default();
        self.set_mode(Mode::Command);
        self.command_line = format!("note {text}");
    }

    /// `:note <text>`: on the cursor line; empty removes the note.
    pub(super) fn set_note(&mut self, text: &str) {
        if self.buffer.path().is_none() {
            return self.error("save the file first: notes are kept per file");
        }
        if self.note_store.is_none() {
            return self.error("notes need a project (a Cargo.toml or git repository)");
        }
        let line = self.cursor.line;
        let had = self.buffer.notes().at(line).is_some();
        self.buffer.notes_mut().set(line, text);
        let now = self.buffer.notes().at(line).is_some();
        self.info(match (had, now) {
            (_, true) => format!("note on line {}", line + 1),
            (true, false) => format!("note on line {} removed", line + 1),
            (false, false) => "no note to remove".to_string(),
        });
        self.store_notes();
    }

    /// `]n` / `[n`.
    pub(super) fn goto_note(&mut self, forward: bool) {
        let notes = self.buffer.notes();
        let line = self.cursor.line;
        let target = if forward {
            notes.next_after(line)
        } else {
            notes.prev_before(line)
        };
        let Some(note) = target.map(|n| (n.line, n.text.clone())) else {
            return self.info("no notes in this file (Space n adds one)");
        };
        self.cursor = self.reachable(Position::new(note.0, 0));
        self.desired_col = 0;
        self.info(format!("note: {}", note.1));
    }

    /// `:notes`: every note in the project in the bottom panel. Open files
    /// show their notes where they are now, unsaved edits included.
    pub(super) fn list_notes(&mut self) {
        let Some(store) = &self.note_store else {
            return self.error("notes need a project (a Cargo.toml or git repository)");
        };
        let open: Vec<&Buffer> = std::iter::once(&self.buffer)
            .chain(self.hidden.iter().map(|d| &d.buffer))
            .filter(|b| b.path().is_some())
            .collect();
        let is_open = |p: &std::path::Path| open.iter().any(|b| b.path() == Some(p));
        let mut items: Vec<Location> = store
            .all()
            .into_iter()
            .filter(|(path, ..)| !is_open(path))
            .map(|(path, line, text)| location(path, line, text))
            .collect();
        for b in &open {
            let path = b.path().expect("filtered").to_path_buf();
            items.extend(
                b.notes()
                    .iter()
                    .map(|n| location(path.clone(), n.line, n.text.clone())),
            );
        }
        items.sort_by(|a, b| (&a.path, a.pos.line).cmp(&(&b.path, b.pos.line)));
        self.show_locations(LocationList {
            title: "notes".into(),
            items,
            selected: 0,
        });
    }
}

fn location(path: std::path::PathBuf, line: usize, text: String) -> Location {
    Location {
        path,
        pos: Position::new(line, 0),
        text,
        highlight: None,
    }
}

#[cfg(test)]
mod tests {
    use crate::action::{Action, Motion};
    use crate::buffer::{Buffer, Position};
    use crate::config::Config;
    use crate::editor::Editor;
    use crate::mode::Mode;
    use crate::note::NoteStore;

    #[test]
    fn note_follows_edits_and_persists() {
        let dir = std::env::temp_dir().join(format!("rim-ed-notes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.rs"), dir.join("b.rs"));
        std::fs::write(&a, "fn one() {}\nfn two() {}\nfn three() {}\n").unwrap();
        std::fs::write(&b, "fn b() {}\n").unwrap();

        let mut e = Editor::new(Buffer::open(&a).unwrap(), Config::default());
        e.set_note_store(NoteStore::load(&dir).unwrap());
        e.apply(Action::Move(Motion::Down));
        e.apply(Action::SetNote("why two?".into()));
        let file = std::fs::read_to_string(NoteStore::file_for(&dir)).unwrap();
        assert!(
            file.contains("- a.rs:2: why two?\n  > fn two() {}\n"),
            "{file}"
        );

        // Space n starts `:note` with the text to edit.
        e.apply(Action::EditNote);
        assert_eq!(
            (e.mode, e.command_line.as_str()),
            (Mode::Command, "note why two?")
        );
        e.set_mode(Mode::Normal);

        // A line opened above moves the note down; undo moves it back.
        e.apply(Action::Move(Motion::FileStart));
        e.apply(Action::OpenLineAbove);
        e.set_mode(Mode::Normal);
        assert_eq!(e.buffer.notes().iter().next().unwrap().line, 2);
        e.apply(Action::Undo);
        assert_eq!(e.buffer.notes().iter().next().unwrap().line, 1);

        // ]n goes to it from anywhere (wrapping).
        e.apply(Action::Move(Motion::FileEnd));
        e.apply(Action::NextNote);
        assert_eq!(e.cursor, Position::new(1, 0));

        // Another file and back: the note is still there, and `:notes`
        // lists it.
        e.apply(Action::OpenFile(b.clone()));
        assert!(e.buffer.notes().is_empty());
        e.apply(Action::ListNotes);
        let list = e.locations.as_ref().unwrap();
        assert_eq!(list.items.len(), 1);
        assert_eq!(
            (list.items[0].pos.line, list.items[0].text.as_str()),
            (1, "why two?")
        );

        // A fresh editor (rim restarted) finds it in the file.
        let mut e2 = Editor::new(Buffer::open(&a).unwrap(), Config::default());
        e2.set_note_store(NoteStore::load(&dir).unwrap());
        assert_eq!(e2.buffer.notes().at(1).unwrap().text, "why two?");
        // Empty text removes it, and the file forgets it.
        e2.cursor = Position::new(1, 0);
        e2.apply(Action::SetNote(String::new()));
        let file = std::fs::read_to_string(NoteStore::file_for(&dir)).unwrap();
        assert!(!file.contains("why two?"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
