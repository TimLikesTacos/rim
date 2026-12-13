//! Project text search (`:search`): literal, smart-case, one result per
//! matching line.
//!
//! Not Rust-specific, but it lives here with the other background jobs
//! (cargo checks) rather than in rim-core, which stays free of threads and
//! whole-project I/O. Walks the project with `ignore` (so `.gitignore`d
//! files like `target/` are skipped, as in the file tree), skips binary and
//! huge files, and searches open buffers' unsaved text instead of the disk.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

use rim_core::{Location, LocationList, Position};

/// Stop after this many matching lines.
pub const MAX_RESULTS: usize = 1000;
/// Files bigger than this are skipped (minified bundles, data dumps).
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
/// Long lines are cut in the list (they're shown on one row anyway).
const MAX_TEXT_CHARS: usize = 300;

/// A finished search, sent back from [`spawn_search`].
#[derive(Debug)]
pub struct SearchResult {
    /// The id passed to [`spawn_search`], to drop results of stale searches.
    pub id: u64,
    pub list: LocationList,
}

/// Search in a background thread; the result is sent on `tx`.
/// `open` is the text of open buffers (path, text), which wins over the disk.
pub fn spawn_search(
    id: u64,
    root: PathBuf,
    query: String,
    open: Vec<(PathBuf, String)>,
    tx: Sender<SearchResult>,
) {
    std::thread::spawn(move || {
        let list = search(&root, &query, &open, MAX_RESULTS);
        let _ = tx.send(SearchResult { id, list });
    });
}

/// Every line under `root` containing `query`, by file then line, at most
/// `cap` of them. Case-insensitive unless `query` has an uppercase letter.
pub fn search(root: &Path, query: &str, open: &[(PathBuf, String)], cap: usize) -> LocationList {
    let mut list = LocationList {
        title: format!("search: {query}"),
        ..LocationList::default()
    };
    if query.is_empty() {
        return list;
    }
    let matcher = Matcher::new(query);
    let open: HashMap<&Path, &str> = open
        .iter()
        .filter(|(p, _)| p.starts_with(root))
        .map(|(p, t)| (p.as_path(), t.as_str()))
        .collect();

    let walker = ignore::WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .filter_entry(|e| e.file_name() != ".git")
        .build();
    let mut files: Vec<PathBuf> = walker
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .map(ignore::DirEntry::into_path)
        .collect();
    // Open files that aren't on disk yet count too.
    for p in open.keys() {
        if !files.iter().any(|f| f == p) {
            files.push(p.to_path_buf());
        }
    }
    files.sort();

    for path in files {
        let disk;
        let text = match open.get(path.as_path()) {
            Some(t) => *t,
            None => match read_text(&path) {
                Some(t) => {
                    disk = t;
                    &disk
                }
                None => continue,
            },
        };
        for (line, col, text) in matcher.find_lines(text) {
            if list.items.len() >= cap {
                list.title = format!("search: {query} (first {cap})");
                return list;
            }
            let mut loc = Location::on_line(
                path.clone(),
                Position::new(line, col),
                text,
                matcher.needle.chars().count(),
            );
            if loc.text.chars().count() > MAX_TEXT_CHARS {
                loc.text = loc.text.chars().take(MAX_TEXT_CHARS).collect();
            }
            list.items.push(loc);
        }
    }
    list
}

/// A file's text, or None if it's too big, binary or not UTF-8.
fn read_text(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > MAX_FILE_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if bytes[..bytes.len().min(8192)].contains(&0) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

/// Literal smart-case matcher.
struct Matcher {
    needle: String,
    ignore_case: bool,
}

impl Matcher {
    fn new(query: &str) -> Self {
        let ignore_case = !query.chars().any(char::is_uppercase);
        let needle = if ignore_case {
            query.chars().map(fold).collect()
        } else {
            query.to_string()
        };
        Self {
            needle,
            ignore_case,
        }
    }

    /// (line, char col of the first match, the line's text) per matching line.
    fn find_lines<'t>(&self, text: &'t str) -> Vec<(usize, usize, &'t str)> {
        let mut out = Vec::new();
        // Folding is char-for-char, so char columns stay the same.
        let folded;
        let haystack = if self.ignore_case {
            folded = text.chars().map(fold).collect::<String>();
            &folded
        } else {
            text
        };
        if !haystack.contains(&self.needle) {
            return out;
        }
        for (i, (line, orig)) in haystack.lines().zip(text.lines()).enumerate() {
            if let Some(b) = line.find(&self.needle) {
                let col = line[..b].chars().count();
                out.push((i, col, orig));
            }
        }
        out
    }
}

/// Lowercase one char as one char (so columns line up with the original).
fn fold(c: char) -> char {
    if c.is_ascii() {
        c.to_ascii_lowercase()
    } else {
        let mut l = c.to_lowercase();
        match (l.next(), l.next()) {
            (Some(x), None) => x,
            _ => c,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rim-search-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("target")).unwrap();
        std::fs::write(dir.join(".gitignore"), "target/\n").unwrap();
        std::fs::write(
            dir.join("src/main.rs"),
            "fn main() {\n    let Foo = foo();\n}\nfn foo() {}\n",
        )
        .unwrap();
        std::fs::write(dir.join("src/lib.rs"), "// FOO here\n").unwrap();
        std::fs::write(dir.join("target/out.rs"), "foo foo foo\n").unwrap();
        std::fs::write(dir.join("blob.bin"), b"foo\0\x01\x02").unwrap();
        dir
    }

    fn found(list: &LocationList, root: &Path) -> Vec<String> {
        list.items
            .iter()
            .map(|l| {
                let rel = l.path.strip_prefix(root).unwrap().display();
                format!("{rel}:{}:{} {}", l.pos.line, l.pos.col, l.text)
            })
            .collect()
    }

    #[test]
    fn smart_case_respects_gitignore_and_skips_binary() {
        let root = project("case");
        let list = search(&root, "foo", &[], 100);
        assert_eq!(list.title, "search: foo");
        assert_eq!(
            found(&list, &root),
            vec![
                "src/lib.rs:0:3 // FOO here",
                "src/main.rs:1:8 let Foo = foo();",
                "src/main.rs:3:3 fn foo() {}",
            ]
        );
        // An uppercase letter makes it case-sensitive.
        let list = search(&root, "Foo", &[], 100);
        assert_eq!(
            found(&list, &root),
            vec!["src/main.rs:1:8 let Foo = foo();"]
        );
    }

    #[test]
    fn cap_limits_results() {
        let root = project("cap");
        let list = search(&root, "foo", &[], 2);
        assert_eq!(list.items.len(), 2);
        assert_eq!(list.title, "search: foo (first 2)");
    }

    #[test]
    fn open_buffer_text_wins() {
        let root = project("open");
        let open = vec![
            (root.join("src/lib.rs"), "nothing\nfoo bar".to_string()),
            (root.join("src/new.rs"), "unsaved foo".to_string()),
        ];
        let list = search(&root, "foo", &open, 100);
        assert_eq!(
            found(&list, &root),
            vec![
                "src/lib.rs:1:0 foo bar",
                "src/main.rs:1:8 let Foo = foo();",
                "src/main.rs:3:3 fn foo() {}",
                "src/new.rs:0:8 unsaved foo",
            ]
        );
    }

    #[test]
    fn columns_count_chars() {
        let m = Matcher::new("x");
        assert_eq!(m.find_lines("日本 x"), vec![(0, 3, "日本 x")]);
    }
}
