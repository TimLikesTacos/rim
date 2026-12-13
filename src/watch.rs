//! Watch mode: notice when project sources change on disk (from rim or any
//! other tool) so the app can re-run check / clippy / test.

use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{self, Receiver};

use notify::{EventKind, RecursiveMode, Watcher as _};

pub struct Watcher {
    /// Kept alive: dropping it stops watching.
    _inner: notify::RecommendedWatcher,
    rx: Receiver<()>,
}

impl Watcher {
    pub fn new(root: &Path) -> notify::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let root_owned: PathBuf = root.to_path_buf();
        let mut inner = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let Ok(event) = res else { return };
            if matches!(event.kind, EventKind::Access(_) | EventKind::Other) {
                return;
            }
            if event.paths.iter().any(|p| relevant(&root_owned, p)) {
                let _ = tx.send(());
            }
        })?;
        inner.watch(root, RecursiveMode::Recursive)?;
        Ok(Self { _inner: inner, rx })
    }

    /// True if anything relevant changed since the last call.
    pub fn changed(&self) -> bool {
        self.rx.try_iter().count() > 0
    }
}

/// Rust sources and manifests, outside build output and hidden dirs.
fn relevant(root: &Path, path: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(root) else {
        return false;
    };
    let hidden_or_build = rel.components().any(|c| match c {
        Component::Normal(s) => s == "target" || s.to_string_lossy().starts_with('.'),
        _ => false,
    });
    if hidden_or_build {
        return false;
    }
    let name = rel
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    rel.extension().is_some_and(|e| e == "rs") || name == "Cargo.toml" || name == "Cargo.lock"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relevance() {
        let root = Path::new("/p");
        assert!(relevant(root, Path::new("/p/src/main.rs")));
        assert!(relevant(root, Path::new("/p/crates/x/Cargo.toml")));
        assert!(!relevant(root, Path::new("/p/target/debug/build/x.rs")));
        assert!(!relevant(root, Path::new("/p/.git/index")));
        assert!(!relevant(root, Path::new("/p/TODO.md")));
        assert!(!relevant(root, Path::new("/elsewhere/a.rs")));
    }
}
