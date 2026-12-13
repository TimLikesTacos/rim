//! Syntax highlighting with tree-sitter: Rust, plus the TOML, YAML and
//! Markdown files that live next to it.
//!
//! Each grammar's bundled highlights query is run over the syntax tree and
//! each capture name is mapped onto a [`HighlightKind`]. Captures nest (a
//! string inside an attribute, a `'` inside a lifetime), so they are "painted"
//! onto a per-byte buffer in priority order and the result is cut into
//! per-line, char-column spans.
//!
//! The tree is kept between calls and reparsed incrementally: the edit is
//! found by diffing the previous text against the new one (common prefix and
//! suffix), which is cheap with ropey and needs nothing from the caller.
//!
//! Markdown has two grammars: the block one (headings, lists, code blocks)
//! is parsed incrementally like the others; the inline one (emphasis, code
//! spans, links) is parsed over just the block tree's `inline` nodes.

use std::collections::HashMap;
use std::path::Path;

use rim_core::{HighlightKind, HighlightSpan};
use ropey::Rope;
use streaming_iterator::StreamingIterator;
use tree_sitter::{InputEdit, Node, Parser, Point, Query, QueryCursor, Range, Tree};

/// Patterns appended to the bundled query. For the same node the latest
/// pattern wins (as in neovim), so these override it.
const RUST_EXTRA_QUERY: &str = r#"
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

/// Keys of `key = value` are keys (the bundled query colours every bare
/// key as a type; table headers keep that).
const TOML_EXTRA_QUERY: &str = r#"
(pair (bare_key) @property)
(pair (quoted_key) @property)
"#;

/// Whole headings, markers included, in the heading colour.
const MARKDOWN_EXTRA_QUERY: &str = r#"
(atx_heading) @text.title
(atx_heading
  [(atx_h1_marker) (atx_h2_marker) (atx_h3_marker)
   (atx_h4_marker) (atx_h5_marker) (atx_h6_marker)] @text.title)
(setext_heading) @text.title
"#;

/// A language rim highlights.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    Rust,
    Toml,
    Yaml,
    Markdown,
}

impl Language {
    /// The language of a file, by name; `None` = shown plain.
    pub fn for_path(path: &Path) -> Option<Self> {
        let name = path.file_name()?.to_str()?;
        if matches!(name, "Cargo.lock" | "rust-toolchain") {
            return Some(Self::Toml);
        }
        match path.extension()?.to_str()? {
            "rs" => Some(Self::Rust),
            "toml" => Some(Self::Toml),
            "yaml" | "yml" => Some(Self::Yaml),
            "md" | "markdown" => Some(Self::Markdown),
            _ => None,
        }
    }

    fn grammar(self) -> (tree_sitter::Language, String) {
        let (lang, query, extra) = match self {
            Self::Rust => (
                tree_sitter_rust::LANGUAGE,
                tree_sitter_rust::HIGHLIGHTS_QUERY,
                RUST_EXTRA_QUERY,
            ),
            Self::Toml => (
                tree_sitter_toml_ng::LANGUAGE,
                tree_sitter_toml_ng::HIGHLIGHTS_QUERY,
                TOML_EXTRA_QUERY,
            ),
            Self::Yaml => (
                tree_sitter_yaml::LANGUAGE,
                tree_sitter_yaml::HIGHLIGHTS_QUERY,
                "",
            ),
            Self::Markdown => (
                tree_sitter_md::LANGUAGE,
                tree_sitter_md::HIGHLIGHT_QUERY_BLOCK,
                MARKDOWN_EXTRA_QUERY,
            ),
        };
        (lang.into(), format!("{query}\n{extra}"))
    }
}

/// A parser and its highlights query, with capture index -> kind.
struct Grammar {
    parser: Parser,
    query: Query,
    /// Capture index -> kind (`None` = not highlighted).
    kinds: Vec<Option<HighlightKind>>,
}

impl Grammar {
    fn new(lang: Language, language: &tree_sitter::Language, query: &str) -> Self {
        let mut parser = Parser::new();
        parser
            .set_language(language)
            .expect("grammar is ABI compatible with tree-sitter");
        let query = Query::new(language, query).expect("highlight query is valid");
        let kinds = query
            .capture_names()
            .iter()
            .map(|n| kind_for(lang, n))
            .collect();
        Self {
            parser,
            query,
            kinds,
        }
    }
}

/// Produces highlight spans for one buffer.
/// Callers cache on `Buffer::version()` and only re-run on change.
pub struct Highlighter {
    grammar: Grammar,
    /// Markdown's inline grammar, run over the block tree's `inline` nodes.
    inline: Option<Inline>,
    /// The tree and the text it was parsed from, for incremental reparsing.
    previous: Option<(Tree, Rope)>,
}

impl Default for Highlighter {
    fn default() -> Self {
        Self::new()
    }
}

/// Markdown's inline grammar, and what it found in each piece of inline
/// text last time: re-parsing only the paragraphs that changed keeps big
/// files fast to edit.
struct Inline {
    grammar: Grammar,
    /// (text, ranges relative to its start) -> captures, relative too.
    cache: HashMap<InlineKey, Vec<Capture>>,
}

type InlineKey = (std::string::String, Vec<(usize, usize)>);

/// One captured node: its bytes and what to paint them as.
#[derive(Clone, Copy)]
struct Capture {
    start: usize,
    end: usize,
    kind: HighlightKind,
    pattern: usize,
}

impl Highlighter {
    /// A Rust highlighter.
    pub fn new() -> Self {
        Self::for_language(Language::Rust)
    }

    pub fn for_language(lang: Language) -> Self {
        let (language, query) = lang.grammar();
        let inline = (lang == Language::Markdown).then(|| Inline {
            grammar: Grammar::new(
                lang,
                &tree_sitter_md::INLINE_LANGUAGE.into(),
                tree_sitter_md::HIGHLIGHT_QUERY_INLINE,
            ),
            cache: HashMap::new(),
        });
        Self {
            grammar: Grammar::new(lang, &language, &query),
            inline,
            previous: None,
        }
    }

    /// Spans for the whole buffer, sorted by (line, start_col), non-overlapping.
    pub fn highlight(&mut self, text: &Rope) -> Vec<HighlightSpan> {
        let Some(tree) = self.parse(text) else {
            return Vec::new();
        };
        let mut captures = Vec::new();
        collect(&self.grammar, &tree, text, 0, &mut captures);
        if let Some(inline) = &mut self.inline {
            let offset = self.grammar.query.pattern_count();
            inline.highlight(&tree, text, offset, &mut captures);
        }
        let painted = paint(captures, text.len_bytes());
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
        parse_rope(&mut self.grammar.parser, text, old_tree.as_ref())
    }
}

impl Inline {
    /// Add the inline captures of every paragraph / heading / table cell of
    /// the block `tree`. Each is parsed on its own (as tree-sitter-md
    /// does), so an unclosed `*` can't pair up with one in the next
    /// paragraph.
    fn highlight(&mut self, tree: &Tree, text: &Rope, offset: usize, out: &mut Vec<Capture>) {
        let mut cache = HashMap::new();
        for ranges in inline_ranges(tree) {
            let base = ranges[0].start_byte;
            let end = ranges[ranges.len() - 1].end_byte;
            let key: InlineKey = (
                text.byte_slice(base..end).to_string(),
                ranges
                    .iter()
                    .map(|r| (r.start_byte - base, r.end_byte - base))
                    .collect(),
            );
            let found = match cache.get(&key).or_else(|| self.cache.get(&key)) {
                Some(found) => found.clone(),
                None => self.parse(&ranges, text, offset, base),
            };
            out.extend(found.iter().map(|c| Capture {
                start: c.start + base,
                end: c.end + base,
                ..*c
            }));
            cache.insert(key, found);
        }
        self.cache = cache;
    }

    /// Captures in one piece of inline text, relative to `base`.
    fn parse(&mut self, ranges: &[Range], text: &Rope, offset: usize, base: usize) -> Vec<Capture> {
        let mut found = Vec::new();
        if self.grammar.parser.set_included_ranges(ranges).is_ok()
            && let Some(tree) = parse_rope(&mut self.grammar.parser, text, None)
        {
            collect(&self.grammar, &tree, text, offset, &mut found);
        }
        for c in &mut found {
            c.start = c.start.saturating_sub(base);
            c.end = c.end.saturating_sub(base);
        }
        found
    }
}

fn parse_rope(parser: &mut Parser, text: &Rope, old_tree: Option<&Tree>) -> Option<Tree> {
    let mut read = |byte: usize, _: Point| -> &[u8] {
        if byte >= text.len_bytes() {
            return &[];
        }
        let (chunk, chunk_start, _, _) = text.chunk_at_byte(byte);
        &chunk.as_bytes()[byte - chunk_start..]
    };
    parser.parse_with_options(&mut read, old_tree, None)
}

/// The text of each `inline` node (and table cell) of a Markdown block
/// tree, in order, as ranges for the inline parser: the node minus its
/// named children (block quote markers and indentation that continue the
/// block on following lines).
fn inline_ranges(tree: &Tree) -> Vec<Vec<Range>> {
    let mut out = Vec::new();
    let mut cursor = tree.walk();
    let mut descend = true;
    loop {
        let node = cursor.node();
        if descend && matches!(node.kind(), "inline" | "pipe_table_cell") {
            let mut range = node.range();
            let mut ranges = Vec::new();
            let mut children = node.walk();
            for child in node.named_children(&mut children) {
                ranges.push(Range {
                    end_byte: child.start_byte(),
                    end_point: child.start_position(),
                    ..range
                });
                range.start_byte = child.end_byte();
                range.start_point = child.end_position();
            }
            ranges.push(range);
            ranges.retain(|r| r.start_byte < r.end_byte);
            if !ranges.is_empty() {
                out.push(ranges);
            }
            descend = false;
        }
        if descend && cursor.goto_first_child() {
            continue;
        }
        if cursor.goto_next_sibling() {
            descend = true;
            continue;
        }
        if !cursor.goto_parent() {
            return out;
        }
        descend = false;
    }
}

/// Run `grammar`'s query over `tree`, adding what it captures. Pattern
/// indices are shifted by `pattern_offset` so a later query wins ties.
fn collect(
    grammar: &Grammar,
    tree: &Tree,
    text: &Rope,
    pattern_offset: usize,
    captures: &mut Vec<Capture>,
) {
    let mut cursor = QueryCursor::new();
    let node_text = |node: Node| {
        text.byte_slice(node.byte_range())
            .chunks()
            .map(str::as_bytes)
    };
    let mut matches = cursor.matches(&grammar.query, tree.root_node(), node_text);
    while let Some(m) = matches.next() {
        for c in m.captures() {
            let Some(kind) = grammar.kinds[c.index as usize] else {
                continue;
            };
            let Some(kind) = refine(kind, c.node) else {
                continue;
            };
            captures.push(Capture {
                start: c.node.start_byte(),
                end: c.node.end_byte(),
                kind,
                pattern: pattern_offset + m.pattern_index,
            });
        }
    }
}

/// One entry per byte of the text: the kind that byte is highlighted as.
fn paint(mut captures: Vec<Capture>, len: usize) -> Vec<Option<HighlightKind>> {
    // Paint low priority first so the winner is painted last:
    // opaque kinds over everything inside them, then inner (smaller)
    // nodes over outer ones, then later patterns over earlier ones.
    captures.sort_by(|a, b| {
        tier(a.kind)
            .cmp(&tier(b.kind))
            .then((b.end - b.start).cmp(&(a.end - a.start)))
            .then(a.pattern.cmp(&b.pattern))
    });
    let mut painted = vec![None; len];
    for c in captures {
        let end = c.end.min(painted.len());
        if c.start < end {
            painted[c.start..end].fill(Some(c.kind));
        }
    }
    painted
}

/// Map a capture name from a query onto our (smaller) set of kinds.
fn kind_for(lang: Language, capture: &str) -> Option<HighlightKind> {
    use HighlightKind::*;
    let kind = match capture {
        "keyword" | "variable.builtin" => Keyword,
        "type" | "type.builtin" | "constructor" => Type,
        "function" | "function.method" => Function,
        "function.macro" => Macro,
        "string" | "escape" | "string.escape" | "text.literal" => String,
        "comment" | "comment.documentation" => Comment,
        "label" | "lifetime" => Lifetime,
        "attribute" => Attribute,
        // Booleans and numbers share a capture in Rust; `refine` splits them.
        "constant" | "constant.builtin" | "boolean" => Constant,
        "number" | "string.special" => Number,
        "property" if lang != Language::Rust => Key,
        "property" | "variable.parameter" => Variable,
        "module" => Module,
        "operator" | "punctuation.special" => Operator,
        "punctuation.bracket" | "punctuation.delimiter" => Punctuation,
        "text.title" => Heading,
        "text.emphasis" => Emphasis,
        "text.strong" => Strong,
        "text.uri" | "text.reference" => Link,
        _ => return None,
    };
    Some(kind)
}

/// Adjust a capture's kind by the node it captured; `None` drops it.
fn refine(kind: HighlightKind, node: Node) -> Option<HighlightKind> {
    match node.kind() {
        "integer_literal" | "float_literal" => Some(HighlightKind::Number),
        // The TOML query captures whole `key = value` pairs as properties
        // (meaning the key); keys are captured on their own.
        "pair" => None,
        _ => Some(kind),
    }
}

/// Painting order. Higher tiers are painted later and so cover whatever is
/// nested inside them: an attribute is one colour except for strings in it,
/// and a lifetime's `'` is not an operator. Config keys are strings to
/// the grammar, so they share the strings' tier to be able to win.
fn tier(kind: HighlightKind) -> u8 {
    match kind {
        HighlightKind::Comment | HighlightKind::String | HighlightKind::Key => 2,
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
        spans_in(Language::Rust, src)
    }

    fn spans_in(lang: Language, src: &str) -> Vec<(std::string::String, HighlightKind)> {
        let rope = Rope::from_str(src);
        Highlighter::for_language(lang)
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

    fn kind_in(lang: Language, src: &str, needle: &str) -> Option<HighlightKind> {
        spans_in(lang, src)
            .into_iter()
            .find(|(t, _)| t == needle)
            .map(|(_, k)| k)
    }

    #[test]
    fn language_by_file_name() {
        let l = |p: &str| Language::for_path(Path::new(p));
        assert_eq!(l("src/main.rs"), Some(Language::Rust));
        assert_eq!(l("Cargo.toml"), Some(Language::Toml));
        assert_eq!(l("/x/Cargo.lock"), Some(Language::Toml));
        assert_eq!(l("rust-toolchain"), Some(Language::Toml));
        assert_eq!(l(".github/workflows/ci.yml"), Some(Language::Yaml));
        assert_eq!(l("a.yaml"), Some(Language::Yaml));
        assert_eq!(l("README.md"), Some(Language::Markdown));
        assert_eq!(l("flake.lock"), None);
        assert_eq!(l("Makefile"), None);
        assert_eq!(l("notes.txt"), None);
    }

    #[test]
    fn toml_kinds() {
        let src = r#"# deps
[package]
name = "rim"
version = "0.1.0"
edition.workspace = true
opt-level = 3
date = 1979-05-27

[[bin]]
features = ["a", "b"]
"#;
        let rope = Rope::from_str(src);
        assert_well_formed(
            &rope,
            &Highlighter::for_language(Language::Toml).highlight(&rope),
        );
        let k = |n| kind_in(Language::Toml, src, n);
        assert_eq!(k("# deps"), Some(Comment));
        assert_eq!(k("package"), Some(Type));
        assert_eq!(k("bin"), Some(Type));
        assert_eq!(k("name"), Some(Key));
        assert_eq!(k("edition"), Some(Key));
        assert_eq!(k("workspace"), Some(Key));
        assert_eq!(k("opt-level"), Some(Key));
        assert_eq!(k("\"rim\""), Some(String));
        assert_eq!(k("true"), Some(Constant));
        assert_eq!(k("3"), Some(Number));
        assert_eq!(k("1979-05-27"), Some(Number));
        assert_eq!(k("="), Some(Operator));
        assert_eq!(k("[["), Some(Punctuation));
    }

    #[test]
    fn yaml_kinds() {
        let src = "# CI\nname: build\non:\n  push:\n    branches: [main, \"dev\"]\njobs:\n  test:\n    timeout: 30\n    fail: false\n    x: null\n    steps:\n      - run: cargo test\n";
        let rope = Rope::from_str(src);
        assert_well_formed(
            &rope,
            &Highlighter::for_language(Language::Yaml).highlight(&rope),
        );
        let k = |n| kind_in(Language::Yaml, src, n);
        assert_eq!(k("# CI"), Some(Comment));
        assert_eq!(k("name"), Some(Key));
        assert_eq!(k("branches"), Some(Key));
        assert_eq!(k("run"), Some(Key));
        assert_eq!(k("build"), Some(String));
        assert_eq!(k("\"dev\""), Some(String));
        assert_eq!(k("cargo test"), Some(String));
        assert_eq!(k("30"), Some(Number));
        assert_eq!(k("false"), Some(Constant));
        assert_eq!(k("null"), Some(Constant));
        assert_eq!(k("-"), Some(Punctuation));
    }

    #[test]
    fn markdown_kinds() {
        let src = "# rim\n\nSome *soft* and **bold** text, `code` and [a link](https://x.y).\n\n## Usage\n\n- item one\n- item two\n\n> quoted *em*\n\n```rust\nfn main() {}\n```\n";
        let rope = Rope::from_str(src);
        let spans = Highlighter::for_language(Language::Markdown).highlight(&rope);
        assert_well_formed(&rope, &spans);
        let k = |n| kind_in(Language::Markdown, src, n);
        assert_eq!(k("# rim"), Some(Heading));
        assert_eq!(k("## Usage"), Some(Heading));
        assert_eq!(k("soft"), Some(Emphasis));
        assert_eq!(k("bold"), Some(Strong));
        assert_eq!(k("`code`"), Some(String));
        assert_eq!(k("a link"), Some(Link));
        assert_eq!(k("https://x.y"), Some(Link));
        assert_eq!(k("- "), Some(Operator));
        assert_eq!(k("em"), Some(Emphasis));
        assert_eq!(k("fn main() {}"), Some(String));
        // Plain paragraph text stays plain.
        assert!(spans.iter().all(|s| s.line != 2 || s.start_col > 0));
    }

    #[test]
    fn markdown_incremental_matches_full_reparse() {
        let base = "# T\n\nsome *text*\n\n- a\n- b\n";
        let edits = [
            base.to_string(),
            base.replace("*text*", "*te"),
            base.replace("# T", "## Title"),
            format!("{base}\n```\ncode\n"),
            // Same paragraph twice (cached inline results are reused),
            // then text inserted before both (they move).
            format!("{base}\nsome *text*\n"),
            format!("> *q*\n> more\n\n{base}\nsome *text*\n"),
            std::string::String::new(),
        ];
        let mut incremental = Highlighter::for_language(Language::Markdown);
        for src in &edits {
            let rope = Rope::from_str(src);
            let got = incremental.highlight(&rope);
            let want = Highlighter::for_language(Language::Markdown).highlight(&rope);
            assert_eq!(got, want, "mismatch for:\n{src}");
        }
    }
}
