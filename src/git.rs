//! The current git branch, read straight from `.git/HEAD` (no git process).

use std::path::{Path, PathBuf};

/// Branch name, or a short commit id when detached; None outside a repo.
pub fn branch(start: &Path) -> Option<String> {
    let head = std::fs::read_to_string(git_dir(start)?.join("HEAD")).ok()?;
    let head = head.trim();
    match head.strip_prefix("ref: ") {
        Some(r) => Some(r.strip_prefix("refs/heads/").unwrap_or(r).to_string()),
        None => Some(head.chars().take(7).collect()),
    }
}

/// The `.git` directory for `start`, following `gitdir:` files (worktrees,
/// submodules).
fn git_dir(start: &Path) -> Option<PathBuf> {
    for dir in start.ancestors() {
        let dot_git = dir.join(".git");
        if dot_git.is_dir() {
            return Some(dot_git);
        }
        if dot_git.is_file() {
            let text = std::fs::read_to_string(&dot_git).ok()?;
            let target = Path::new(text.trim().strip_prefix("gitdir:")?.trim());
            return Some(if target.is_absolute() {
                target.to_path_buf()
            } else {
                dir.join(target)
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_detached_and_worktree() {
        let root = std::env::temp_dir().join(format!("rim-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("repo/.git")).unwrap();
        std::fs::create_dir_all(root.join("repo/src")).unwrap();
        std::fs::write(root.join("repo/.git/HEAD"), "ref: refs/heads/feature/x\n").unwrap();
        assert_eq!(branch(&root.join("repo/src")).as_deref(), Some("feature/x"));

        std::fs::write(root.join("repo/.git/HEAD"), "0123456789abcdef\n").unwrap();
        assert_eq!(branch(&root.join("repo")).as_deref(), Some("0123456"));

        std::fs::create_dir_all(root.join("wt")).unwrap();
        std::fs::create_dir_all(root.join("repo/.git/worktrees/wt")).unwrap();
        std::fs::write(
            root.join("repo/.git/worktrees/wt/HEAD"),
            "ref: refs/heads/wt-branch\n",
        )
        .unwrap();
        std::fs::write(root.join("wt/.git"), "gitdir: ../repo/.git/worktrees/wt\n").unwrap();
        assert_eq!(branch(&root.join("wt")).as_deref(), Some("wt-branch"));

        assert_eq!(branch(Path::new("/")), None);
        std::fs::remove_dir_all(root).unwrap();
    }
}
