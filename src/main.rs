mod app;
mod commands;
mod keymap;

use std::path::PathBuf;

use anyhow::{Context, Result};
use rim_core::{Buffer, Config, Editor};

fn main() -> Result<()> {
    let path = std::env::args_os().nth(1).map(PathBuf::from);
    let cwd = std::env::current_dir()?;

    let (config, config_err) = match Config::load(&cwd) {
        Ok((c, _)) => (c, None),
        Err(e) => (Config::default(), Some(e)),
    };
    let buffer = match &path {
        Some(p) => Buffer::open(p).with_context(|| format!("opening {}", p.display()))?,
        None => Buffer::empty(),
    };
    let project_root =
        rim_rust::find_project_root(path.as_deref().and_then(|p| p.parent()).unwrap_or(&cwd))
            .or_else(|| rim_rust::find_project_root(&cwd));

    let mut editor = Editor::new(buffer, config);
    if let Some(e) = config_err {
        editor.error(format!("config error (using defaults): {e}"));
    }

    let mut terminal = rim_term::init();
    let result = app::App::new(editor, project_root).run(&mut terminal);
    rim_term::restore();
    result
}
