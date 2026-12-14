//! Edits computed elsewhere (rust-analyzer rename) and applied to files.

use std::path::PathBuf;

use crate::buffer::{Buffer, Position};

/// Replace `start..end` (char columns, exclusive end) with `new_text`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TextEdit {
    pub start: Position,
    pub end: Position,
    pub new_text: String,
}

/// Edits for one file. Edit positions all refer to the original text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEdit {
    pub path: PathBuf,
    pub edits: Vec<TextEdit>,
}

/// Apply edits that all refer to the original text: last one first, so
/// earlier positions stay valid.
pub fn apply(buffer: &mut Buffer, edits: &[TextEdit]) {
    let mut edits: Vec<&TextEdit> = edits.iter().collect();
    edits.sort_by_key(|e| std::cmp::Reverse(e.start));
    for e in edits {
        buffer.delete(e.start, e.end);
        buffer.insert(e.start, &e.new_text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applies_back_to_front() {
        let mut b = Buffer::from_text("let foo = 1;\nprintln!(\"{}\", foo);");
        let e = |l, s, n| TextEdit {
            start: Position::new(l, s),
            end: Position::new(l, s + 3),
            new_text: n,
        };
        apply(&mut b, &[e(0, 4, "total".into()), e(1, 15, "total".into())]);
        assert_eq!(
            b.text().to_string(),
            "let total = 1;\nprintln!(\"{}\", total);"
        );
    }
}
