//! `:new`, `:mv`, `:cp`, `:rm` (the tree's a / r / c / d): file operations
//! on disk, then the editor is told so open files follow. Relative paths
//! are under the tree root. Nothing is overwritten; deleting goes to the
//! trash.

use std::io;
use std::path::{Path, PathBuf};

use rim_core::{Action, Editor, Mode};

/// `path` as typed, made absolute under the tree root.
fn resolve(editor: &Editor, path: &str) -> PathBuf {
    let p = Path::new(path.trim_end_matches('/'));
    let p = if p.is_absolute() {
        p.to_path_buf()
    } else {
        editor.tree.root.join(p)
    };
    std::path::absolute(&p).unwrap_or(p)
}

/// `path` for messages: relative to the tree root when inside it.
fn show(editor: &Editor, path: &Path) -> String {
    path.strip_prefix(&editor.tree.root)
        .unwrap_or(path)
        .display()
        .to_string()
}

/// `:new <path>`: an empty file (opened), or a directory if it ends in `/`.
/// Missing parent directories are created.
pub fn new_path(editor: &mut Editor, path: &str) {
    let target = resolve(editor, path);
    let name = show(editor, &target);
    if target.exists() {
        return editor.error(format!("{name} already exists"));
    }
    let dir = path.ends_with('/');
    let made = if dir {
        std::fs::create_dir_all(&target)
    } else {
        target
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::File::create_new(&target).map(drop))
    };
    if let Err(e) = made {
        return editor.error(format!("can't create {name}: {e}"));
    }
    editor.path_created(&target);
    if dir {
        editor.info(format!("created {name}/"));
    } else {
        editor.apply(Action::OpenFile(target));
        editor.apply(Action::SetMode(Mode::Normal));
        editor.info(format!("created {name}"));
    }
}

/// Where `from` goes for `:mv from to` / `:cp from to`: into `to` if that's
/// an existing directory, else `to` itself. `None` (with an error shown)
/// if that's taken or makes no sense.
fn destination(editor: &mut Editor, from: &str, to: &str) -> Option<(PathBuf, PathBuf)> {
    let src = resolve(editor, from);
    let mut dst = resolve(editor, to);
    if !src.exists() {
        editor.error(format!("{} doesn't exist", show(editor, &src)));
        return None;
    }
    if dst.is_dir() && dst != src {
        dst = dst.join(src.file_name().unwrap_or_default());
    }
    if dst == src {
        editor.error("source and destination are the same");
        return None;
    }
    if dst.starts_with(&src) {
        editor.error("can't put a directory inside itself");
        return None;
    }
    if dst.exists() {
        editor.error(format!("{} already exists", show(editor, &dst)));
        return None;
    }
    if let Some(parent) = dst.parent()
        && let Err(e) = std::fs::create_dir_all(parent)
    {
        editor.error(format!("can't create {}: {e}", show(editor, parent)));
        return None;
    }
    Some((src, dst))
}

/// `:mv <from> <to>`: rename or move. Open files follow, unsaved changes
/// included.
pub fn move_path(editor: &mut Editor, from: &str, to: &str) {
    let Some((src, dst)) = destination(editor, from, to) else {
        return;
    };
    if let Err(e) = std::fs::rename(&src, &dst) {
        return editor.error(format!("can't move {}: {e}", show(editor, &src)));
    }
    editor.paths_moved(&src, &dst);
    let msg = format!("moved {} → {}", show(editor, &src), show(editor, &dst));
    editor.info(msg);
}

/// `:cp <from> <to>`: copy a file or a whole directory.
pub fn copy_path(editor: &mut Editor, from: &str, to: &str) {
    let Some((src, dst)) = destination(editor, from, to) else {
        return;
    };
    if let Err(e) = copy_all(&src, &dst) {
        return editor.error(format!("can't copy {}: {e}", show(editor, &src)));
    }
    editor.path_created(&dst);
    let msg = format!("copied {} → {}", show(editor, &src), show(editor, &dst));
    editor.info(msg);
}

fn copy_all(src: &Path, dst: &Path) -> io::Result<()> {
    if !src.is_dir() {
        return std::fs::copy(src, dst).map(drop);
    }
    std::fs::create_dir(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        copy_all(&entry.path(), &dst.join(entry.file_name()))?;
    }
    Ok(())
}

/// `:rm <path>`: move a file or directory to the trash. Refused if an open
/// file in it has unsaved changes.
pub fn remove_path(editor: &mut Editor, path: &str) {
    let target = resolve(editor, path);
    let name = show(editor, &target);
    if !target.exists() {
        return editor.error(format!("{name} doesn't exist"));
    }
    if target == editor.tree.root {
        return editor.error("won't delete the project root");
    }
    if let Some(dirty) = editor.dirty_under(&target) {
        let dirty = show(editor, &dirty);
        return editor.error(format!(
            "{dirty} has unsaved changes: save or undo them first"
        ));
    }
    if let Err(e) = trash::delete(&target) {
        return editor.error(format!("can't move {name} to the trash: {e}"));
    }
    let open = editor.paths_removed(&target);
    editor.info(if open > 0 {
        format!("{name} moved to the trash (its open buffer is now unnamed)")
    } else {
        format!("{name} moved to the trash")
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rim_core::FileTree;

    fn editor_in(name: &str) -> (Editor, PathBuf) {
        let root = std::env::temp_dir().join(format!("rim-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/a.rs"), "fn a() {}\n").unwrap();
        let mut editor = Editor::new(rim_core::Buffer::empty(), rim_core::Config::default());
        editor.tree = FileTree::new(root.clone());
        (editor, root)
    }

    #[test]
    fn new_move_copy() {
        let (mut ed, root) = editor_in("ops");
        new_path(&mut ed, "src/m/");
        assert!(root.join("src/m").is_dir());
        new_path(&mut ed, "src/m/b.rs");
        assert!(root.join("src/m/b.rs").is_file());
        // The new file is open; moving its directory takes it along.
        assert_eq!(ed.buffer.path(), Some(root.join("src/m/b.rs").as_path()));
        move_path(&mut ed, "src/m", "src/n");
        assert_eq!(ed.buffer.path(), Some(root.join("src/n/b.rs").as_path()));
        assert!(root.join("src/n/b.rs").is_file());
        // Moving onto a directory moves into it; nothing is overwritten.
        move_path(&mut ed, "src/a.rs", "src/n");
        assert!(root.join("src/n/a.rs").is_file());
        copy_path(&mut ed, "src/n", "src/o");
        assert!(root.join("src/o/a.rs").is_file() && root.join("src/n/a.rs").is_file());
        copy_path(&mut ed, "src/n/a.rs", "src/o/a.rs");
        assert!(ed.message.as_ref().unwrap().text.contains("already exists"));
        move_path(&mut ed, "src", "src/x");
        assert!(ed.message.as_ref().unwrap().text.contains("inside itself"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
