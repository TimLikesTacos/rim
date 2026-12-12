use rim_core::HighlightSpan;
use ropey::Rope;

/// Produces highlight spans for a Rust buffer.
/// Callers cache on `Buffer::version()` and only re-run on change.
#[derive(Default)]
pub struct Highlighter {}

impl Highlighter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Spans for the whole buffer, sorted by (line, start_col), non-overlapping.
    pub fn highlight(&mut self, _text: &Rope) -> Vec<HighlightSpan> {
        // TODO(rust agent): tree-sitter-rust.
        Vec::new()
    }
}
