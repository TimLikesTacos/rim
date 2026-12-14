//! Keeping open files in step with file operations (the tree's add /
//! rename / copy / delete, `:mv`, `:rm`, ...). The operations themselves
//! happen outside the editor; these update what it has open.

use std::path::{Path, PathBuf};

use super::Editor;
use crate::action::TreeFileOp;
use crate::buffer::Buffer;
use crate::mode::Mode;

impl Editor {
    pub(super) fn buffers_mut(&mut self) -> impl Iterator<Item = &mut Buffer> {
        std::iter::once(&mut self.buffer).chain(self.hidden.iter_mut().map(|d| &mut d.buffer))
    }

    /// An open file at or under `path` with unsaved changes, if any.
    pub fn dirty_under(&self, path: &Path) -> Option<PathBuf> {
        self.buffers()
            .filter(|b| b.is_dirty())
            .filter_map(Buffer::path)
            .find(|p| p.starts_with(path))
            .map(Path::to_path_buf)
    }

    /// `from` (a file or directory) was moved to `to`: open files under it,
    /// and their notes, follow.
    pub fn paths_moved(&mut self, from: &Path, to: &Path) {
        for b in self.buffers_mut() {
            if let Some(rest) = b.path().and_then(|p| p.strip_prefix(from).ok()) {
                let new = if rest.as_os_str().is_empty() {
                    to.to_path_buf()
                } else {
                    to.join(rest)
                };
                b.set_path(Some(new));
            }
        }
        if let Some(store) = &mut self.note_store
            && let Err(e) = store.moved(from, to)
        {
            self.error(e);
        }
        // Checks re-run on save and put them back at the new place.
        self.diagnostics.retain(|d| !d.path.starts_with(from));
        self.tree.refresh();
        self.tree.reveal(to);
    }

    /// `path` (a file or directory) was deleted. Open files under it stay
    /// open, unnamed, so nothing on screen is lost; an untouched unnamed
    /// buffer goes away when you switch from it. Returns how many there were.
    pub fn paths_removed(&mut self, path: &Path) -> usize {
        let mut orphaned = 0;
        for b in self.buffers_mut() {
            if b.path().is_some_and(|p| p.starts_with(path)) {
                b.set_path(None);
                orphaned += 1;
            }
        }
        if let Some(store) = &mut self.note_store
            && let Err(e) = store.removed(path)
        {
            self.error(e);
        }
        self.diagnostics.retain(|d| !d.path.starts_with(path));
        self.tree.refresh();
        orphaned
    }

    /// A file or directory was created: show it in the tree.
    pub fn path_created(&mut self, path: &Path) {
        self.tree.refresh();
        self.tree.reveal(path);
    }

    /// Fill in the command line for a file operation on the tree's
    /// selection. Paths are relative to the tree root.
    pub(super) fn tree_file_op(&mut self, op: TreeFileOp) {
        let selected = self.tree.selected_entry().cloned();
        let rel = |p: &Path| {
            p.strip_prefix(&self.tree.root)
                .unwrap_or(p)
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/")
        };
        let text = match (op, &selected) {
            (TreeFileOp::Add, _) => {
                // Inside the selected directory, else next to the selected file.
                let dir = match &selected {
                    Some(e) if e.is_dir => Some(e.path.clone()),
                    Some(e) => e.path.parent().map(Path::to_path_buf),
                    None => None,
                };
                match dir.map(|d| rel(&d)).filter(|d| !d.is_empty()) {
                    Some(d) => format!("new {d}/"),
                    None => "new ".to_string(),
                }
            }
            (_, None) => return self.error("nothing selected"),
            (TreeFileOp::Rename, Some(e)) => format!("mv {0} {0}", rel(&e.path)),
            (TreeFileOp::Copy, Some(e)) => format!("cp {0} {0}", rel(&e.path)),
            (TreeFileOp::Delete, Some(e)) => format!("rm {}", rel(&e.path)),
        };
        self.set_mode(Mode::Command);
        self.command_line = text;
    }
}
