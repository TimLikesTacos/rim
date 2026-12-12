//! The file tree sidebar: a flat list of visible rows over the project
//! directory. Directories load lazily when expanded. Respects `.gitignore`;
//! dotfiles are shown, `.git` never is.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeEntry {
    pub path: PathBuf,
    /// 0 for children of the root.
    pub depth: usize,
    pub is_dir: bool,
    pub expanded: bool,
}

impl TreeEntry {
    pub fn name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

#[derive(Debug, Default)]
pub struct FileTree {
    pub root: PathBuf,
    /// Visible rows, in display order.
    pub entries: Vec<TreeEntry>,
    pub selected: usize,
    /// First visible row.
    pub scroll: usize,
    pub visible: bool,
    loaded: bool,
}

impl FileTree {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            ..Self::default()
        }
    }

    /// Load the top level if it hasn't been yet.
    pub fn ensure_loaded(&mut self) {
        if !self.loaded {
            self.entries = list_dir(&self.root, 0);
            self.loaded = true;
        }
    }

    pub fn selected_entry(&self) -> Option<&TreeEntry> {
        self.entries.get(self.selected)
    }

    pub fn move_by(&mut self, delta: isize) {
        if self.entries.is_empty() {
            return;
        }
        let max = self.entries.len() - 1;
        self.selected = self.selected.saturating_add_signed(delta).min(max);
    }

    pub fn select_first(&mut self) {
        self.selected = 0;
    }

    pub fn select_last(&mut self) {
        self.selected = self.entries.len().saturating_sub(1);
    }

    pub fn expand(&mut self, i: usize) {
        let Some(e) = self.entries.get_mut(i) else {
            return;
        };
        if !e.is_dir || e.expanded {
            return;
        }
        e.expanded = true;
        let children = list_dir(&e.path, e.depth + 1);
        self.entries.splice(i + 1..i + 1, children);
    }

    pub fn collapse(&mut self, i: usize) {
        let Some(e) = self.entries.get_mut(i) else {
            return;
        };
        if !e.is_dir || !e.expanded {
            return;
        }
        e.expanded = false;
        let depth = e.depth;
        let end = self.subtree_end(i, depth);
        self.entries.drain(i + 1..end);
        if self.selected > i && self.selected < end {
            self.selected = i;
        } else if self.selected >= end {
            self.selected -= end - (i + 1);
        }
    }

    pub fn toggle(&mut self, i: usize) {
        match self.entries.get(i) {
            Some(e) if e.expanded => self.collapse(i),
            Some(_) => self.expand(i),
            None => {}
        }
    }

    /// `h`: collapse the selected dir, or jump to the parent dir.
    pub fn collapse_or_parent(&mut self) {
        let i = self.selected;
        let Some(e) = self.entries.get(i) else { return };
        if e.is_dir && e.expanded {
            self.collapse(i);
        } else if e.depth > 0 {
            let depth = e.depth;
            if let Some(p) = self.entries[..i].iter().rposition(|p| p.depth < depth) {
                self.selected = p;
            }
        }
    }

    /// Expand every ancestor of `path` and select it (if it's under the root).
    pub fn reveal(&mut self, path: &Path) {
        self.ensure_loaded();
        let Ok(rel) = path.strip_prefix(&self.root) else {
            return;
        };
        let mut cur = self.root.clone();
        let mut from = 0;
        for part in rel.components() {
            cur.push(part);
            let Some(i) = self.entries[from..]
                .iter()
                .position(|e| e.path == cur)
                .map(|i| i + from)
            else {
                return; // hidden by .gitignore, or not on disk yet
            };
            self.selected = i;
            self.expand(i);
            from = i + 1;
        }
    }

    /// Re-read the disk, keeping expanded dirs and the selection where possible.
    pub fn refresh(&mut self) {
        let expanded: HashSet<PathBuf> = self
            .entries
            .iter()
            .filter(|e| e.expanded)
            .map(|e| e.path.clone())
            .collect();
        let selected = self.selected_entry().map(|e| e.path.clone());
        self.entries = list_dir(&self.root, 0);
        self.loaded = true;
        let mut i = 0;
        while i < self.entries.len() {
            if expanded.contains(&self.entries[i].path) {
                self.expand(i);
            }
            i += 1;
        }
        self.selected = selected
            .and_then(|p| self.entries.iter().position(|e| e.path == p))
            .unwrap_or(0)
            .min(self.entries.len().saturating_sub(1));
    }

    /// Keep the selection inside a window of `height` rows.
    pub fn scroll_to_selected(&mut self, height: usize) {
        let h = height.max(1);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + h {
            self.scroll = self.selected + 1 - h;
        }
    }

    /// Index one past the last descendant of entry `i`.
    fn subtree_end(&self, i: usize, depth: usize) -> usize {
        self.entries[i + 1..]
            .iter()
            .position(|e| e.depth <= depth)
            .map_or(self.entries.len(), |n| i + 1 + n)
    }
}

/// Direct children of `dir`: directories first, then files, by name.
fn list_dir(dir: &Path, depth: usize) -> Vec<TreeEntry> {
    let walker = ignore::WalkBuilder::new(dir)
        .max_depth(Some(1))
        .hidden(false)
        .require_git(false)
        .filter_entry(|e| e.file_name() != ".git")
        .build();
    let mut out: Vec<TreeEntry> = walker
        .filter_map(Result::ok)
        .filter(|e| e.depth() == 1)
        .map(|e| TreeEntry {
            is_dir: e.file_type().is_some_and(|t| t.is_dir()),
            path: e.into_path(),
            depth,
            expanded: false,
        })
        .collect();
    out.sort_by_cached_key(|e| (!e.is_dir, e.name().to_lowercase()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A throwaway project directory.
    fn project() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rim-tree-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        for f in [
            "src/main.rs",
            "src/ui/mod.rs",
            "target/debug/x",
            "Cargo.toml",
            ".gitignore",
            "README.md",
        ] {
            let p = dir.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, "").unwrap();
        }
        std::fs::write(dir.join(".gitignore"), "/target\n").unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        dir
    }

    fn names(t: &FileTree) -> Vec<String> {
        t.entries
            .iter()
            .map(|e| format!("{}{}", "  ".repeat(e.depth), e.name()))
            .collect()
    }

    #[test]
    fn lists_dirs_first_and_respects_gitignore() {
        let dir = project();
        let mut t = FileTree::new(dir.clone());
        t.ensure_loaded();
        assert_eq!(
            names(&t),
            vec!["src", ".gitignore", "Cargo.toml", "README.md"]
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn expand_collapse_reveal() {
        let dir = project();
        let mut t = FileTree::new(dir.clone());
        t.reveal(&dir.join("src/ui/mod.rs"));
        assert_eq!(
            names(&t),
            vec![
                "src",
                "  ui",
                "    mod.rs",
                "  main.rs",
                ".gitignore",
                "Cargo.toml",
                "README.md"
            ]
        );
        assert_eq!(t.selected_entry().unwrap().name(), "mod.rs");

        t.collapse_or_parent(); // file -> parent dir
        assert_eq!(t.selected_entry().unwrap().name(), "ui");
        t.collapse_or_parent(); // collapse ui
        assert_eq!(
            names(&t),
            vec![
                "src",
                "  ui",
                "  main.rs",
                ".gitignore",
                "Cargo.toml",
                "README.md"
            ]
        );

        t.selected = 4;
        t.collapse(0); // selection after the subtree shifts up
        assert_eq!(t.selected_entry().unwrap().name(), "Cargo.toml");

        t.expand(0);
        t.expand(1);
        std::fs::write(dir.join("src/new.rs"), "").unwrap();
        t.refresh();
        assert_eq!(
            names(&t),
            vec![
                "src",
                "  ui",
                "    mod.rs",
                "  main.rs",
                "  new.rs",
                ".gitignore",
                "Cargo.toml",
                "README.md"
            ]
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
