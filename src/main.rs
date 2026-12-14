mod app;
mod commands;
mod files;
mod git;
mod help;
mod keymap;
mod terminal_keys;
mod todo;
mod watch;

use std::path::PathBuf;

use anyhow::{Context, Result};
use rim_core::{Action, Buffer, Config, Editor, FileTree};

fn main() -> Result<()> {
    let path = std::env::args_os().nth(1).map(PathBuf::from);
    let cwd = std::env::current_dir()?;

    let (config, config_err) = match Config::load(&cwd) {
        Ok((c, _)) => (c, None),
        Err(e) => (Config::default(), Some(e)),
    };
    // `rim some/dir` opens the tree on that directory, like `nvim .`.
    let dir_arg = path.as_deref().filter(|p| p.is_dir()).map(|p| cwd.join(p));
    let file = path.filter(|p| !p.is_dir());
    let buffer = match &file {
        Some(p) => Buffer::open(p).with_context(|| format!("opening {}", p.display()))?,
        None => Buffer::empty(),
    };
    // Resolve against cwd first: a relative `src/lib.rs` would otherwise walk
    // up to an empty path and cargo would fail to spawn.
    let file_dir = match &dir_arg {
        Some(d) => Some(d.clone()),
        None => file
            .as_deref()
            .and_then(|p| cwd.join(p).parent().map(PathBuf::from)),
    };
    let project_root = file_dir
        .and_then(|d| rim_rust::find_project_root(&d))
        .or_else(|| rim_rust::find_project_root(&cwd));

    let mut editor = Editor::new(buffer, config);
    // An explicit directory wins; otherwise the project (workspace) root.
    let tree_root = dir_arg
        .clone()
        .or_else(|| project_root.clone())
        .unwrap_or_else(|| cwd.clone());
    editor.tree = FileTree::new(std::path::absolute(&tree_root).unwrap_or(tree_root));
    if dir_arg.is_some() {
        editor.apply(Action::FocusTree);
    }
    if let Some(root) = &project_root {
        match rim_core::NoteStore::load(root) {
            Ok(store) => editor.set_note_store(store),
            Err(e) => editor.error(format!("notes not loaded: {e}")),
        }
    }
    if let Some(e) = config_err {
        editor.error(format!("config error (using defaults): {e}"));
    }

    let mut terminal = rim_term::init();
    let result = app::App::new(editor, project_root).run(&mut terminal);
    rim_term::restore();
    result
}
