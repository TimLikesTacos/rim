//! Folding brace blocks (`za` / `zc` / `zo`).
//!
//! A fold hides the lines between a line that opens a block (`{`, `(` or
//! `[`) and the line holding its closer: the header and the closing line
//! stay visible, so `fn main() {` folds into one row above its `}`.
//!
//! Folds live on the [`Buffer`](crate::Buffer) and move with its edits. An
//! edit inside a fold opens it, and after every edit folds are checked
//! against the brackets again, so a fold never outlives its block.

use ropey::Rope;

/// A closed fold. `header` is the line with the opener; lines
/// `header + 1 ..= last` are hidden; `last + 1` has the closer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Fold {
    pub header: usize,
    pub last: usize,
}

impl Fold {
    /// The line with the closing bracket.
    pub fn close(&self) -> usize {
        self.last + 1
    }

    pub fn hides(&self, line: usize) -> bool {
        self.header < line && line <= self.last
    }

    /// Number of hidden lines.
    pub fn len(&self) -> usize {
        self.last - self.header
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The closed folds of a buffer, sorted. Folds may nest (closing an inner
/// block, then its outer one): the outer one hides the inner one, which is
/// still closed when the outer one opens.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Folds {
    folds: Vec<Fold>,
}

impl Folds {
    pub fn is_empty(&self) -> bool {
        self.folds.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Fold> {
        self.folds.iter()
    }

    pub fn clear(&mut self) {
        self.folds.clear();
    }

    pub fn add(&mut self, fold: Fold) {
        if fold.is_empty() || self.folds.contains(&fold) {
            return;
        }
        self.folds.push(fold);
        self.folds.sort();
    }

    /// Remove the folds whose header is `line`; whether there were any.
    pub fn open_at(&mut self, line: usize) -> bool {
        let before = self.folds.len();
        self.folds.retain(|f| f.header != line);
        before != self.folds.len()
    }

    /// Open every fold that hides `line`, so it shows.
    pub fn reveal(&mut self, line: usize) {
        self.folds.retain(|f| !f.hides(line));
    }

    /// The outermost closed fold whose header is `line`.
    pub fn at(&self, line: usize) -> Option<Fold> {
        self.folds
            .iter()
            .filter(|f| f.header == line)
            .max_by_key(|f| f.last)
            .copied()
    }

    /// Is `line` hidden inside a closed fold?
    pub fn is_hidden(&self, line: usize) -> bool {
        self.folds.iter().any(|f| f.hides(line))
    }

    /// The fold `line` shows as: the outermost fold headed by it, unless
    /// that header itself is hidden.
    pub fn shown_fold(&self, line: usize) -> Option<Fold> {
        if self.is_hidden(line) {
            return None;
        }
        self.at(line)
    }

    /// `line` if visible, else the first visible line after the folds that
    /// hide it.
    pub fn skip_down(&self, mut line: usize) -> usize {
        while let Some(end) = self
            .folds
            .iter()
            .filter(|f| f.hides(line))
            .map(|f| f.last)
            .max()
        {
            line = end + 1;
        }
        line
    }

    /// `line` if visible, else the header of the outermost fold hiding it.
    pub fn skip_up(&self, mut line: usize) -> usize {
        while let Some(h) = self
            .folds
            .iter()
            .filter(|f| f.hides(line))
            .map(|f| f.header)
            .min()
        {
            line = h;
        }
        line
    }

    /// The next visible line after `line` (may be past the end of the buffer).
    pub fn next_visible(&self, line: usize) -> usize {
        self.skip_down(line + 1)
    }

    /// The previous visible line before `line`, or `None` at the top.
    pub fn prev_visible(&self, line: usize) -> Option<usize> {
        line.checked_sub(1).map(|l| self.skip_up(l))
    }

    /// Visible lines from `from` (snapped to a visible line) to the end of a
    /// buffer of `line_count` lines.
    pub fn visible_lines(&self, from: usize, line_count: usize) -> VisibleLines<'_> {
        VisibleLines {
            folds: self,
            next: self.skip_up(from),
            end: line_count,
        }
    }

    /// Number of visible lines in `a..=b` (`a <= b`).
    pub fn visible_count(&self, a: usize, b: usize) -> usize {
        if self.folds.is_empty() {
            return b + 1 - a;
        }
        let mut n = 0;
        let mut l = self.skip_down(a);
        while l <= b {
            n += 1;
            l = self.next_visible(l);
        }
        n
    }

    /// How many rows apart lines `a` and `b` are on screen (for relative
    /// line numbers).
    pub fn row_distance(&self, a: usize, b: usize) -> usize {
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        self.visible_count(a, b).saturating_sub(1)
    }

    // ------------------------------------------------- following edits

    /// Line `line` changed but no lines were added or removed.
    pub(crate) fn edit_line(&mut self, line: usize) {
        self.folds.retain(|f| !f.hides(line));
    }

    /// `n` new lines were inserted before old line `at`.
    pub(crate) fn insert_lines(&mut self, at: usize, n: usize) {
        self.folds.retain(|f| !(f.header < at && at <= f.close()));
        for f in &mut self.folds {
            if f.header >= at {
                f.header += n;
                f.last += n;
            }
        }
    }

    /// Lines `first..=last` were removed.
    pub(crate) fn remove_lines(&mut self, first: usize, last: usize) {
        let n = last - first + 1;
        self.folds.retain(|f| f.close() < first || f.header > last);
        for f in &mut self.folds {
            if f.header > last {
                f.header -= n;
                f.last -= n;
            }
        }
    }

    /// Old lines `first..=last` became the `last - first + 1 + delta` lines
    /// starting at `first` (an edit spanning line breaks). Folds touching
    /// them open.
    pub(crate) fn replace_lines(&mut self, first: usize, last: usize, delta: isize) {
        self.folds.retain(|f| f.close() < first || f.header > last);
        for f in &mut self.folds {
            if f.header > last {
                f.header = f.header.saturating_add_signed(delta);
                f.last = f.last.saturating_add_signed(delta);
            }
        }
    }

    /// Drop folds that no longer match a block of `text` (after an edit
    /// changed the brackets, or undo swapped the whole text).
    pub(crate) fn validate(&mut self, text: &Rope) {
        if self.folds.is_empty() {
            return;
        }
        let blocks = blocks(text);
        self.folds
            .retain(|f| blocks.binary_search(&(f.header, f.close())).is_ok());
    }
}

pub struct VisibleLines<'a> {
    folds: &'a Folds,
    next: usize,
    end: usize,
}

impl Iterator for VisibleLines<'_> {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        if self.next >= self.end {
            return None;
        }
        let line = self.next;
        self.next = self.folds.next_visible(line);
        Some(line)
    }
}

/// The fold for the block at `line`: the block opened on `line` that
/// closes last, else the innermost block around `line` (including its
/// closing line). Only blocks with at least one line inside count.
pub fn block_at(text: &Rope, line: usize) -> Option<Fold> {
    let blocks: Vec<(usize, usize)> = blocks(text)
        .into_iter()
        .filter(|&(open, close)| close > open + 1)
        .collect();
    let opened_here = blocks
        .iter()
        .filter(|&&(open, _)| open == line)
        .max_by_key(|&&(_, close)| close);
    let around = || {
        blocks
            .iter()
            .filter(|&&(open, close)| open < line && line <= close)
            .max_by_key(|&&(open, close)| (open, std::cmp::Reverse(close)))
    };
    opened_here.or_else(around).map(|&(open, close)| Fold {
        header: open,
        last: close - 1,
    })
}

/// Every foldable block of `text` (at least one line inside).
pub fn all_blocks(text: &Rope) -> Vec<Fold> {
    blocks(text)
        .into_iter()
        .filter(|&(open, close)| close > open + 1)
        .map(|(open, close)| Fold {
            header: open,
            last: close - 1,
        })
        .collect()
}

/// Bracket pairs spanning lines, as sorted `(open line, close line)`.
pub(crate) fn blocks(text: &Rope) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = pairs(text)
        .into_iter()
        .filter(|(open, close)| close.line > open.line)
        .map(|(open, close)| (open.line, close.line))
        .collect();
    out.sort_unstable();
    out
}

/// Matched bracket pairs as char indices `(open, close)`, sorted by the
/// opener. Brackets in strings and comments don't count.
pub fn bracket_pairs(text: &Rope) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = pairs(text)
        .into_iter()
        .map(|(open, close)| (open.idx, close.idx))
        .collect();
    out.sort_unstable();
    out
}

/// A bracket in code: where it is.
#[derive(Debug, Clone, Copy)]
struct At {
    /// Char index in the text.
    idx: usize,
    line: usize,
}

/// Matched brackets, in closing order. Unbalanced input: a closer drops
/// the openers above its own kind.
fn pairs(text: &Rope) -> Vec<(At, At)> {
    let mut out = Vec::new();
    let mut stack: Vec<(char, At)> = Vec::new();
    for (c, at) in code_brackets(text) {
        let want = match c {
            '}' => '{',
            ')' => '(',
            ']' => '[',
            _ => {
                stack.push((c, at));
                continue;
            }
        };
        if let Some(i) = stack.iter().rposition(|&(o, _)| o == want) {
            out.push((stack[i].1, at));
            stack.truncate(i);
        }
    }
    out
}

/// A char iterator that knows how many chars it has handed out.
#[derive(Clone)]
struct Counted<'a> {
    chars: std::iter::Peekable<ropey::iter::Chars<'a>>,
    taken: usize,
}

impl Counted<'_> {
    fn peek(&mut self) -> Option<&char> {
        self.chars.peek()
    }
}

impl Iterator for Counted<'_> {
    type Item = char;
    fn next(&mut self) -> Option<char> {
        let c = self.chars.next()?;
        self.taken += 1;
        Some(c)
    }
}

/// Every bracket outside strings, char literals and comments, in order. A
/// rough lexer, Rust-flavoured; good enough for TOML/YAML/JSON too.
fn code_brackets(text: &Rope) -> Vec<(char, At)> {
    let mut out = Vec::new();
    let mut chars = Counted {
        chars: text.chars().peekable(),
        taken: 0,
    };
    let mut line = 0;
    let (mut prev2, mut prev) = ('\0', '\0');
    while let Some(c) = chars.next() {
        match c {
            '\n' => line += 1,
            '{' | '(' | '[' | '}' | ')' | ']' => out.push((
                c,
                At {
                    idx: chars.taken - 1,
                    line,
                },
            )),
            '/' if chars.peek() == Some(&'/') => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        line += 1;
                        break;
                    }
                }
                (prev2, prev) = ('\0', '\n');
                continue;
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut depth = 1;
                let mut last = '\0';
                for c in chars.by_ref() {
                    match (last, c) {
                        (_, '\n') => line += 1,
                        ('*', '/') => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        ('/', '*') => depth += 1,
                        _ => {}
                    }
                    // `*/*` must not count the middle `*` twice.
                    last = if matches!((last, c), ('*', '/') | ('/', '*')) {
                        '\0'
                    } else {
                        c
                    };
                }
            }
            '"' => {
                // Raw strings: r"..", r#".."#: count the hashes before it.
                // (`r##"` is rare enough to be read as a plain string.)
                let hashes = match (prev2, prev) {
                    (_, 'r') => Some(0),
                    ('r', '#') => Some(1),
                    _ => None,
                };
                let mut escaped = false;
                while let Some(c) = chars.next() {
                    if c == '\n' {
                        line += 1;
                    }
                    match hashes {
                        Some(n) => {
                            if c == '"' {
                                let mut k = 0;
                                while k < n && chars.peek() == Some(&'#') {
                                    chars.next();
                                    k += 1;
                                }
                                if k == n {
                                    break;
                                }
                            }
                        }
                        None => {
                            if escaped {
                                escaped = false;
                            } else if c == '\\' {
                                escaped = true;
                            } else if c == '"' {
                                break;
                            }
                        }
                    }
                }
            }
            // A char literal ('x', '\n', '\u{1F600}'), not a lifetime ('a).
            '\'' => {
                let mut ahead = chars.clone();
                match (ahead.next(), ahead.next()) {
                    (Some('\\'), _) => {
                        chars.next();
                        chars.next();
                        for c in chars.by_ref() {
                            if c == '\'' || c == '\n' {
                                if c == '\n' {
                                    line += 1;
                                }
                                break;
                            }
                        }
                    }
                    (Some(c), Some('\'')) if c != '\n' => {
                        chars.next();
                        chars.next();
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        (prev2, prev) = (prev, c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rope(s: &str) -> Rope {
        Rope::from_str(s)
    }

    #[test]
    fn finds_multiline_blocks_only() {
        let src = "fn a() {\n    let x = (1, 2);\n    call(\n        x,\n    );\n}\nfn b() {}\n";
        assert_eq!(blocks(&rope(src)), vec![(0, 5), (2, 4)]);
    }

    #[test]
    fn ignores_brackets_in_strings_comments_and_chars() {
        let src = "fn a() {\n    let s = \"{ (\";\n    // }\n    /* } */ let c = '}';\n    let r = r#\"}\"#;\n    let l: &'a str = \"\\\"}\";\n}\n";
        assert_eq!(blocks(&rope(src)), vec![(0, 6)]);
    }

    #[test]
    fn block_at_cursor() {
        let src = "impl A {\n    fn a() {\n        x();\n    }\n}\n";
        let r = rope(src);
        // On a header: that block.
        assert_eq!(block_at(&r, 1), Some(Fold { header: 1, last: 2 }));
        assert_eq!(block_at(&r, 0), Some(Fold { header: 0, last: 3 }));
        // Inside, or on the closing line: the innermost block around it.
        assert_eq!(block_at(&r, 2), Some(Fold { header: 1, last: 2 }));
        assert_eq!(block_at(&r, 3), Some(Fold { header: 1, last: 2 }));
        assert_eq!(block_at(&r, 4), Some(Fold { header: 0, last: 3 }));
        // `{` and `}` on adjacent lines: nothing to hide.
        assert_eq!(block_at(&rope("fn a() {\n}\n"), 0), None);
    }

    #[test]
    fn visibility() {
        let mut f = Folds::default();
        f.add(Fold { header: 2, last: 5 });
        f.add(Fold { header: 3, last: 4 });
        assert!(!f.is_hidden(2) && f.is_hidden(3) && f.is_hidden(5) && !f.is_hidden(6));
        assert_eq!(f.next_visible(2), 6);
        assert_eq!(f.prev_visible(6), Some(2));
        assert_eq!(f.skip_up(4), 2);
        assert_eq!(
            f.visible_lines(0, 9).collect::<Vec<_>>(),
            vec![0, 1, 2, 6, 7, 8]
        );
        assert_eq!(f.visible_count(0, 8), 6);
        assert_eq!(f.row_distance(7, 1), 3);
        // Opening the outer fold leaves the inner one closed.
        assert!(f.open_at(2));
        assert_eq!(
            f.visible_lines(0, 9).collect::<Vec<_>>(),
            vec![0, 1, 2, 3, 5, 6, 7, 8]
        );
    }

    #[test]
    fn edits_move_or_open_folds() {
        let fold = Fold { header: 4, last: 6 };
        let with = |edit: &dyn Fn(&mut Folds)| {
            let mut f = Folds::default();
            f.add(fold);
            edit(&mut f);
            f.iter().copied().collect::<Vec<_>>()
        };
        assert_eq!(
            with(&|f| f.insert_lines(1, 2)),
            vec![Fold { header: 6, last: 8 }]
        );
        assert_eq!(
            with(&|f| f.insert_lines(4, 1)),
            vec![Fold { header: 5, last: 7 }]
        );
        assert_eq!(with(&|f| f.insert_lines(5, 1)), vec![]);
        assert_eq!(with(&|f| f.insert_lines(8, 1)), vec![fold]);
        assert_eq!(
            with(&|f| f.remove_lines(0, 1)),
            vec![Fold { header: 2, last: 4 }]
        );
        assert_eq!(with(&|f| f.remove_lines(7, 7)), vec![]);
        assert_eq!(with(&|f| f.remove_lines(8, 9)), vec![fold]);
        assert_eq!(with(&|f| f.edit_line(4)), vec![fold]);
        assert_eq!(with(&|f| f.edit_line(5)), vec![]);
        assert_eq!(
            with(&|f| f.replace_lines(1, 2, -1)),
            vec![Fold { header: 3, last: 5 }]
        );
        assert_eq!(with(&|f| f.replace_lines(3, 4, -1)), vec![]);
    }
}
