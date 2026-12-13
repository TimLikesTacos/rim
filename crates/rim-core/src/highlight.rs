/// Semantic highlight category. The terminal crate maps these to colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HighlightKind {
    Keyword,
    Type,
    Function,
    Macro,
    String,
    Number,
    Comment,
    Lifetime,
    Attribute,
    Constant,
    Variable,
    Module,
    Operator,
    Punctuation,
    /// A key in a config file (TOML, YAML).
    Key,
    /// A Markdown heading.
    Heading,
    /// Markdown `*emphasis*` and `**strong**`.
    Emphasis,
    Strong,
    /// Markdown link text and URLs.
    Link,
}

/// A highlighted run of characters on a single line.
/// Columns are char indices (not bytes), `end_col` is exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HighlightSpan {
    pub line: usize,
    pub start_col: usize,
    pub end_col: usize,
    pub kind: HighlightKind,
}

/// A misspelled word on one line. Columns are char indices, `end_col`
/// exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Misspelling {
    pub line: usize,
    pub start_col: usize,
    pub end_col: usize,
}
