//! Syntax highlighting with tree-sitter-rust.
//!
//! The grammar's bundled `HIGHLIGHTS_QUERY` is run over the syntax tree and
//! each capture name is mapped onto a [`HighlightKind`]. Captures nest (a
//! string inside an attribute, a `'` inside a lifetime), so they are "painted"
//! onto a per-byte buffer in priority order and the result is cut into
//! per-line, char-column spans.
//!
//! The tree is kept between calls and reparsed incrementally: the edit is
//! found by diffing the previous text against the new one (common prefix and
//! suffix), which is cheap with ropey and needs nothing from the caller.

use rim_core::{HighlightKind, HighlightSpan};
use ropey::Rope;
use streaming_iterator::StreamingIterator;
use tree_sitter::{InputEdit, Node, Parser, Point, Query, QueryCursor, Tree};

/// Patterns appended to the bundled query. For the same node the latest
/// pattern wins (as in neovim), so these override it.
const EXTRA_QUERY: &str = r#"
; Calls of uppercase names are tuple structs / enum variants, not functions.
((call_expression function: (identifier) @constructor)
 (#match? @constructor "^[A-Z]"))
((call_expression function: (scoped_identifier name: (identifier) @constructor))
 (#match? @constructor "^[A-Z]"))

; The bundled constant pattern has a typo in its regex and never matches.
((identifier) @constant
 (#match? @constant "^[A-Z][A-Z\\d_]+$"))

(lifetime) @lifetime

(mod_item name: (identifier) @module)
((scoped_identifier path: (identifier) @module)
 (#match? @module "^[a-z_]"))
((scoped_type_identifier path: (identifier) @module)
 (#match? @module "^[a-z_]"))
((scoped_use_list path: (identifier) @module)
 (#match? @module "^[a-z_]"))

(macro_definition name: (identifier) @function.macro)
"#;

/// Produces highlight spans for a Rust buffer.
/// Callers cache on `Buffer::version()` and only re-run on change.
pub struct Highlighter {
    parser: Parser,
    query: Query,
    /// Capture index -> kind (`None` = not highlighted).
    kinds: Vec<Option<HighlightKind>>,
    /// The tree and the text it was parsed from, for incremental reparsing.
    previous: Option<(Tree, Rope)>,
}

impl Default for Highlighter {
    fn default() -> Self {
        Self::new()
    }
}

impl Highlighter {
    pub fn new() -> Self {
        let language = tree_sitter::Language::new(tree_sitter_rust::LANGUAGE);
        let mut parser = Parser::new();
        parser
            .set_language(&language)
            .expect("tree-sitter-rust is ABI compatible with tree-sitter");
        let source = format!("{}\n{EXTRA_QUERY}", tree_sitter_rust::HIGHLIGHTS_QUERY);
        let query = Query::new(&language, &source).expect("highlight query is valid");
        let kinds = query.capture_names().iter().map(|n| kind_for(n)).collect();
        Self {
            parser,
            query,
            kinds,
            previous: None,
        }
    }

    /// Spans for the whole buffer, sorted by (line, start_col), non-overlapping.
    pub fn highlight(&mut self, text: &Rope) -> Vec<HighlightSpan> {
        let Some(tree) = self.parse(text) else {
            return Vec::new();
        };
        let painted = self.paint(&tree, text);
        self.previous = Some((tree, text.clone()));
        spans_from_paint(text, &painted)
    }

    /// Parse `text`, reusing the previous tree when there is one.
    fn parse(&mut self, text: &Rope) -> Option<Tree> {
        let old_tree = match self.previous.take() {
            Some((mut tree, old_text)) => {
                if let Some(edit) = diff_edit(&old_text, text) {
                    tree.edit(&edit);
                }
                Some(tree)
            }
            None => None,
        };
        let mut read = |byte: usize, _: Point| -> &[u8] {
            if byte >= text.len_bytes() {
                return &[];
            }
            let (chunk, chunk_start, _, _) = text.chunk_at_byte(byte);
            &chunk.as_bytes()[byte - chunk_start..]
        };
        self.parser
            .parse_with_options(&mut read, old_tree.as_ref(), None)
    }

    /// One entry per byte of `text`: the kind that byte is highlighted as.
    fn paint(&self, tree: &Tree, text: &Rope) -> Vec<Option<HighlightKind>> {
        struct Capture {
            start: usize,
            end: usize,
            kind: HighlightKind,
            pattern: usize,
        }

        let mut captures = Vec::new();
        let mut cursor = QueryCursor::new();
        let node_text = |node: Node| {
            text.byte_slice(node.byte_range())
                .chunks()
                .map(str::as_bytes)
        };
        let mut matches = cursor.matches(&self.query, tree.root_node(), node_text);
        while let Some(m) = matches.next() {
            for c in m.captures() {
                let Some(kind) = self.kinds[c.index as usize] else {
                    continue;
                };
                let kind = refine(kind, c.node);
                captures.push(Capture {
                    start: c.node.start_byte(),
                    end: c.node.end_byte(),
                    kind,
                    pattern: m.pattern_index,
                });
            }
        }

        // Paint low priority first so the winner is painted last:
        // opaque kinds over everything inside them, then inner (smaller)
        // nodes over outer ones, then later patterns over earlier ones.
        captures.sort_by(|a, b| {
            tier(a.kind)
                .cmp(&tier(b.kind))
                .then((b.end - b.start).cmp(&(a.end - a.start)))
                .then(a.pattern.cmp(&b.pattern))
        });
        let mut painted = vec![None; text.len_bytes()];
        for c in captures {
            let end = c.end.min(painted.len());
            if c.start < end {
                painted[c.start..end].fill(Some(c.kind));
            }
        }
        painted
    }
}

/// Map a capture name from the query onto our (smaller) set of kinds.
fn kind_for(capture: &str) -> Option<HighlightKind> {
    use HighlightKind::*;
    let kind = match capture {
        "keyword" | "variable.builtin" => Keyword,
        "type" | "type.builtin" | "constructor" => Type,
        "function" | "function.method" => Function,
        "function.macro" => Macro,
        "string" | "escape" => String,
        "comment" | "comment.documentation" => Comment,
        "label" | "lifetime" => Lifetime,
        "attribute" => Attribute,
        // Booleans and numbers share a capture; `refine` splits them.
        "constant" | "constant.builtin" => Constant,
        "property" | "variable.parameter" => Variable,
        "module" => Module,
        "operator" => Operator,
        "punctuation.bracket" | "punctuation.delimiter" => Punctuation,
        _ => return None,
    };
    Some(kind)
}

fn refine(kind: HighlightKind, node: Node) -> HighlightKind {
    match node.kind() {
        "integer_literal" | "float_literal" => HighlightKind::Number,
        _ => kind,
    }
}

/// Painting order. Higher tiers are painted later and so cover whatever is
/// nested inside them: an attribute is one colour except for strings in it,
/// and a lifetime's `'` is not an operator.
fn tier(kind: HighlightKind) -> u8 {
    match kind {
        HighlightKind::Comment | HighlightKind::String => 2,
        HighlightKind::Attribute | HighlightKind::Lifetime => 1,
        _ => 0,
    }
}

/// Cut the per-byte paint into per-line spans with char columns.
fn spans_from_paint(text: &Rope, painted: &[Option<HighlightKind>]) -> Vec<HighlightSpan> {
    let mut spans = Vec::new();
    for (line, line_text) in text.lines().enumerate() {
        let mut byte = text.line_to_byte(line);
        let mut current: Option<HighlightSpan> = None;
        for (col, ch) in line_text.chars().enumerate() {
            let kind = if ch == '\n' || ch == '\r' {
                None
            } else {
                painted.get(byte).copied().flatten()
            };
            byte += ch.len_utf8();
            match (&mut current, kind) {
                (Some(span), Some(k)) if span.kind == k => span.end_col = col + 1,
                _ => {
                    spans.extend(current.take());
                    current = kind.map(|kind| HighlightSpan {
                        line,
                        start_col: col,
                        end_col: col + 1,
                        kind,
                    });
                }
            }
        }
        spans.extend(current);
    }
    spans
}

/// The single edit that turns `old` into `new`: everything between their
/// common prefix and common suffix. `None` if they are identical.
fn diff_edit(old: &Rope, new: &Rope) -> Option<InputEdit> {
    let prefix = old
        .bytes()
        .zip(new.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    if prefix == old.len_bytes() && prefix == new.len_bytes() {
        return None;
    }
    let max_suffix = old.len_bytes().min(new.len_bytes()) - prefix;
    let mut old_rev = old.bytes_at(old.len_bytes());
    let mut new_rev = new.bytes_at(new.len_bytes());
    let mut suffix = 0;
    while suffix < max_suffix {
        match (old_rev.prev(), new_rev.prev()) {
            (Some(a), Some(b)) if a == b => suffix += 1,
            _ => break,
        }
    }
    let old_end = old.len_bytes() - suffix;
    let new_end = new.len_bytes() - suffix;
    Some(InputEdit {
        start_byte: prefix,
        old_end_byte: old_end,
        new_end_byte: new_end,
        start_position: point(new, prefix),
        old_end_position: point(old, old_end),
        new_end_position: point(new, new_end),
    })
}

/// Tree-sitter position (row, byte column) of a byte offset.
fn point(text: &Rope, byte: usize) -> Point {
    let row = text.byte_to_line(byte);
    Point::new(row, byte - text.line_to_byte(row))
}

#[cfg(test)]
mod tests {
    use super::*;
    use HighlightKind::*;

    /// (text, kind) for every span, for readable assertions.
    fn spans(src: &str) -> Vec<(std::string::String, HighlightKind)> {
        let rope = Rope::from_str(src);
        Highlighter::new()
            .highlight(&rope)
            .into_iter()
            .map(|s| {
                let line = rope.line(s.line);
                (line.slice(s.start_col..s.end_col).to_string(), s.kind)
            })
            .collect()
    }

    fn kind_of(src: &str, needle: &str) -> Option<HighlightKind> {
        spans(src)
            .into_iter()
            .find(|(t, _)| t == needle)
            .map(|(_, k)| k)
    }

    fn assert_well_formed(rope: &Rope, spans: &[HighlightSpan]) {
        for w in spans.windows(2) {
            let (a, b) = (w[0], w[1]);
            assert!(
                (a.line, a.end_col) <= (b.line, b.start_col),
                "overlap or unsorted: {a:?} {b:?}"
            );
        }
        for s in spans {
            assert!(s.start_col < s.end_col);
            let line = rope.line(s.line);
            let len = line.len_chars() - line.chars().filter(|c| *c == '\n').count();
            assert!(s.end_col <= len, "{s:?} past end of line");
        }
    }

    const SAMPLE: &str = r##"//! Crate docs.
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub struct Point<'a> {
    name: &'a str,
}

const MAX_LEN: usize = 0x10;

/* block
   comment */
fn greet<'a>(who: &'a str, n: f64) -> Option<String> {
    let s = "héllo wörld 日本";
    let r = r#"raw
multi"#;
    println!("{s} {who} {}", n * 2.5);
    let mut m = HashMap::new();
    m.insert(MAX_LEN, true);
    io::stdout();
    Some(format!("{}", s.len()))
}
"##;

    #[test]
    fn realistic_kinds() {
        let s = SAMPLE;
        assert_eq!(kind_of(s, "//! Crate docs."), Some(Comment));
        assert_eq!(kind_of(s, "use"), Some(Keyword));
        assert_eq!(kind_of(s, "std"), Some(Module));
        assert_eq!(kind_of(s, "HashMap"), Some(Type));
        assert_eq!(kind_of(s, "#[derive(Debug, Clone)]"), Some(Attribute));
        assert_eq!(kind_of(s, "pub"), Some(Keyword));
        assert_eq!(kind_of(s, "'a"), Some(Lifetime));
        assert_eq!(kind_of(s, "str"), Some(Type));
        assert_eq!(kind_of(s, "MAX_LEN"), Some(Constant));
        assert_eq!(kind_of(s, "0x10"), Some(Number));
        assert_eq!(kind_of(s, "2.5"), Some(Number));
        assert_eq!(kind_of(s, "true"), Some(Constant));
        assert_eq!(kind_of(s, "/* block"), Some(Comment));
        assert_eq!(kind_of(s, "   comment */"), Some(Comment));
        assert_eq!(kind_of(s, "greet"), Some(Function));
        assert_eq!(kind_of(s, "who"), Some(Variable));
        assert_eq!(kind_of(s, "\"héllo wörld 日本\""), Some(String));
        assert_eq!(kind_of(s, "r#\"raw"), Some(String));
        assert_eq!(kind_of(s, "multi\"#"), Some(String));
        assert_eq!(kind_of(s, "println!"), Some(Macro));
        assert_eq!(kind_of(s, "\"{s} {who} {}\""), Some(String));
        assert_eq!(kind_of(s, "insert"), Some(Function));
        assert_eq!(kind_of(s, "new"), Some(Function));
        assert_eq!(kind_of(s, "io"), Some(Module));
        assert_eq!(kind_of(s, "Some"), Some(Type));
        assert_eq!(kind_of(s, "::"), Some(Punctuation));
        assert_eq!(kind_of(s, "&"), Some(Operator));
    }

    #[test]
    fn char_columns_after_unicode() {
        let src = "fn f() { let s = \"日本\"; g(1); }\n";
        let rope = Rope::from_str(src);
        let spans = Highlighter::new().highlight(&rope);
        assert_well_formed(&rope, &spans);
        let one = spans.iter().find(|s| s.kind == Number).unwrap();
        // `1` is at char index 25 but byte index 29.
        assert_eq!(src.chars().nth(one.start_col), Some('1'));
        assert_eq!((one.start_col, one.end_col), (25, 26));
    }

    #[test]
    fn sorted_and_non_overlapping() {
        let rope = Rope::from_str(SAMPLE);
        let spans = Highlighter::new().highlight(&rope);
        assert!(!spans.is_empty());
        assert_well_formed(&rope, &spans);
    }

    #[test]
    fn strings_inside_attributes_stay_strings() {
        let src = "#[cfg(feature = \"x\")]\nfn f() {}\n";
        assert_eq!(kind_of(src, "#[cfg(feature = "), Some(Attribute));
        assert_eq!(kind_of(src, "\"x\""), Some(String));
    }

    #[test]
    fn crlf_and_empty_input() {
        assert!(spans("").is_empty());
        let src = "fn f() {}\r\n// hi\r\n";
        let rope = Rope::from_str(src);
        let spans = Highlighter::new().highlight(&rope);
        assert_well_formed(&rope, &spans);
        assert!(
            spans
                .iter()
                .any(|s| s.kind == Comment && (s.start_col, s.end_col) == (0, 5))
        );
    }

    #[test]
    fn incremental_matches_full_reparse() {
        let edits: &[&str] = &[
            SAMPLE,
            &SAMPLE.replace("greet", "greet_everyone"),
            &SAMPLE.replace("/* block", "/* blöck"),
            // Unterminated comment swallows the rest of the file.
            &SAMPLE.replace("comment */", "comment"),
            &SAMPLE.replace("let s", "let ünï"),
            "",
            "fn main() {}\n",
        ];
        let mut incremental = Highlighter::new();
        for src in edits {
            let rope = Rope::from_str(src);
            let got = incremental.highlight(&rope);
            let want = Highlighter::new().highlight(&rope);
            assert_eq!(got, want, "mismatch for:\n{src}");
        }
    }

    #[test]
    fn diff_edit_finds_middle() {
        let old = Rope::from_str("abc\ndef\n");
        let new = Rope::from_str("abc\ndXYef\n");
        let e = diff_edit(&old, &new).unwrap();
        assert_eq!((e.start_byte, e.old_end_byte, e.new_end_byte), (5, 5, 7));
        assert_eq!(e.start_position, Point::new(1, 1));
        assert_eq!(e.new_end_position, Point::new(1, 3));
        assert!(diff_edit(&old, &old.clone()).is_none());
    }
}
