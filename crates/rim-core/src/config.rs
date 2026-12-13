//! Config is deliberately tiny. Everything has a sane default; a missing
//! file is fine. Lookup order (first found wins, no merging):
//!   1. `./rim.toml` (project-local, next to Cargo.toml)
//!   2. `$XDG_CONFIG_HOME/rim/config.toml` or `~/.config/rim/config.toml`

use std::path::{Path, PathBuf};

use serde::Deserialize;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub editor: EditorConfig,
    pub rust: RustConfig,
    pub todo: TodoConfig,
}

/// `:todo` (rim dev notes, see `TODO.md`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TodoConfig {
    /// Which file you were in, as recorded with each note.
    pub context: TodoContext,
}

/// How a `:todo` note records the file being edited. `TODO.md` is
/// committed, so the default keeps machine details (home folder, project
/// names) out of it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TodoContext {
    /// Relative to the file's project (git) root: `src/main.rs`.
    #[default]
    Relative,
    /// The absolute path.
    Full,
    /// Nothing.
    None,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EditorConfig {
    pub tab_width: usize,
    pub line_numbers: bool,
    pub relative_line_numbers: bool,
}

impl Default for EditorConfig {
    fn default() -> Self {
        Self {
            tab_width: 4,
            line_numbers: true,
            relative_line_numbers: false,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RustConfig {
    /// Run `cargo check` (and clippy, if enabled) every time a file is saved.
    pub check_on_save: bool,
    /// Format `.rs` files with rustfmt before saving them.
    pub format_on_save: bool,
    pub compiler: CompilerConfig,
    pub clippy: ClippyConfig,
}

impl Default for RustConfig {
    fn default() -> Self {
        Self {
            check_on_save: true,
            format_on_save: true,
            compiler: CompilerConfig::default(),
            clippy: ClippyConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CompilerConfig {
    /// Show compiler warnings at all. Errors are always shown.
    pub warnings: bool,
    /// Warning codes to hide, e.g. `["dead_code", "unused_imports"]`.
    pub ignore: Vec<String>,
}

impl Default for CompilerConfig {
    fn default() -> Self {
        Self {
            warnings: true,
            ignore: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClippyConfig {
    pub enabled: bool,
    /// Enable the `clippy::pedantic` group.
    pub pedantic: bool,
    /// Lints to hide, e.g. `["needless_return", "too_many_arguments"]` (with or without `clippy::`).
    pub ignore: Vec<String>,
}

impl Default for ClippyConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            pedantic: false,
            ignore: Vec::new(),
        }
    }
}

impl Config {
    pub fn parse(s: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(s)
    }

    /// Load config using the lookup order above. Returns the config and the
    /// path it came from (None = defaults). A broken file is an error, not a
    /// silent fallback, so typos don't get swallowed.
    pub fn load(cwd: &Path) -> Result<(Self, Option<PathBuf>), String> {
        for path in Self::candidates(cwd) {
            if path.is_file() {
                let text = std::fs::read_to_string(&path)
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                let cfg = Self::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
                return Ok((cfg, Some(path)));
            }
        }
        Ok((Self::default(), None))
    }

    fn candidates(cwd: &Path) -> Vec<PathBuf> {
        let mut out = vec![cwd.join("rim.toml")];
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
        if let Some(base) = base {
            out.push(base.join("rim").join("config.toml"));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_is_default() {
        let c = Config::parse("").unwrap();
        assert_eq!(c.editor.tab_width, 4);
        assert!(c.rust.clippy.enabled);
    }

    #[test]
    fn partial_override() {
        let c = Config::parse(
            "[rust.clippy]\nenabled = false\n[rust.compiler]\nignore = [\"dead_code\"]",
        )
        .unwrap();
        assert!(!c.rust.clippy.enabled);
        assert_eq!(c.rust.compiler.ignore, vec!["dead_code"]);
        assert!(c.rust.check_on_save);
    }

    #[test]
    fn format_on_save() {
        assert!(Config::parse("").unwrap().rust.format_on_save);
        let c = Config::parse("[rust]\nformat_on_save = false").unwrap();
        assert!(!c.rust.format_on_save);
    }

    #[test]
    fn todo_context() {
        assert_eq!(
            Config::parse("").unwrap().todo.context,
            TodoContext::Relative
        );
        let c = Config::parse("[todo]\ncontext = \"none\"").unwrap();
        assert_eq!(c.todo.context, TodoContext::None);
        assert!(Config::parse("[todo]\ncontext = \"absolute\"").is_err());
    }

    #[test]
    fn typo_is_error() {
        assert!(Config::parse("[rust]\ncheck_on_sav = true").is_err());
    }
}
