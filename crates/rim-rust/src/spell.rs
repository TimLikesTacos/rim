//! Spell checking the prose in a file: comments in Rust, TOML and YAML,
//! and Markdown text outside code. String literals are left alone (too
//! much test data and format syntax to be worth the noise). Code
//! names inside that prose (`snake_case`, `CamelCase`, `paths::like`,
//! anything in backticks) are skipped.
//!
//! The dictionary is SCOWL's en_US (Hunspell format, see `dict/`), plus a
//! short list of programmer words and the user's own word list
//! (`~/.config/rim/words.txt`, filled by `zg`). It loads in the background
//! at startup; until then nothing is flagged.

use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

use rim_core::{HighlightKind, HighlightSpan, Misspelling};
use ropey::Rope;
use spellbook::Dictionary;

use crate::highlight::Language;

const AFF: &str = include_str!("../dict/en_US.aff");
const DIC: &str = include_str!("../dict/en_US.dic");
const CODE_WORDS: &str = include_str!("../dict/code-words.dic");

/// Most suggestions offered for one word (picked with a digit).
pub const MAX_SUGGESTIONS: usize = 9;

pub struct Speller {
    dict: Option<Dictionary>,
    loading: Option<Receiver<Result<Dictionary, String>>>,
    /// Word -> correct, so each distinct word is looked up once.
    cache: HashMap<String, bool>,
    /// Where `zg` adds words.
    user_words: Option<PathBuf>,
}

impl Speller {
    /// Start loading the dictionary on a background thread.
    pub fn load_in_background() -> Self {
        let user_words = user_words_path();
        let path = user_words.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(load(path));
        });
        Self {
            dict: None,
            loading: Some(rx),
            cache: HashMap::new(),
            user_words,
        }
    }

    /// A speller with the dictionary loaded now (tests), without the
    /// user's words.
    pub fn load_now() -> Self {
        Self {
            dict: load(None).ok(),
            loading: None,
            cache: HashMap::new(),
            user_words: None,
        }
    }

    /// Take the dictionary once it has loaded. `Some(Ok(()))` exactly once,
    /// when it just became ready; `Some(Err)` if it failed to load.
    pub fn poll(&mut self) -> Option<Result<(), String>> {
        let rx = self.loading.as_ref()?;
        let result = rx.try_recv().ok()?;
        self.loading = None;
        Some(result.map(|d| self.dict = Some(d)))
    }

    pub fn is_ready(&self) -> bool {
        self.dict.is_some()
    }

    /// The misspelled words of a document, given its highlights (sorted by
    /// line, as the highlighter makes them).
    pub fn check(
        &mut self,
        lang: Language,
        text: &Rope,
        highlights: &[HighlightSpan],
    ) -> Vec<Misspelling> {
        let Some(dict) = &self.dict else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut spans = highlights.iter().peekable();
        for (line_idx, line) in text.lines().enumerate() {
            let mut line_spans = Vec::new();
            while let Some(s) = spans.next_if(|s| s.line <= line_idx) {
                if s.line == line_idx {
                    line_spans.push(*s);
                }
            }
            let ranges = prose_ranges(lang, &line_spans, line.len_chars());
            if ranges.is_empty() {
                continue;
            }
            let chars: Vec<char> = line.chars().collect();
            for (start, end) in ranges {
                for (a, b) in words(&chars, start, end.min(chars.len())) {
                    let word: String = chars[a..b]
                        .iter()
                        .map(|&c| if c == '’' { '\'' } else { c })
                        .collect();
                    let ok = *self.cache.entry(word).or_insert_with_key(|w| dict.check(w));
                    if !ok {
                        out.push(Misspelling {
                            line: line_idx,
                            start_col: a,
                            end_col: b,
                        });
                    }
                }
            }
        }
        out
    }

    /// Corrections for `word`, best first.
    pub fn suggest(&self, word: &str) -> Vec<String> {
        let Some(dict) = &self.dict else {
            return Vec::new();
        };
        let mut out = Vec::new();
        dict.suggest(&word.replace('’', "'"), &mut out);
        out.truncate(MAX_SUGGESTIONS);
        out
    }

    /// Accept `word` from now on, and remember it in the user's word list.
    pub fn add(&mut self, word: &str) -> Result<PathBuf, String> {
        let word = word.trim().to_lowercase();
        if word.is_empty() || word.contains(['/', '\n']) {
            return Err(format!("can't add '{word}'"));
        }
        let path = self
            .user_words
            .clone()
            .ok_or("no config directory (HOME isn't set)")?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .and_then(|mut f| writeln!(f, "{word}"))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if let Some(dict) = &mut self.dict {
            let _ = dict.add(&word);
        }
        self.cache.clear();
        Ok(path)
    }
}

/// `$XDG_CONFIG_HOME/rim/words.txt`, else `~/.config/rim/words.txt`
/// (next to the global config).
pub fn user_words_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("rim").join("words.txt"))
}

fn load(user_words: Option<PathBuf>) -> Result<Dictionary, String> {
    let mut dict = Dictionary::new(AFF, DIC).map_err(|e| format!("dictionary: {e}"))?;
    let lines = |s: &str| {
        s.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(String::from)
            .collect::<Vec<_>>()
    };
    for w in lines(CODE_WORDS) {
        let _ = dict.add(&w);
    }
    if let Some(text) = user_words.and_then(|p| std::fs::read_to_string(p).ok()) {
        for w in lines(&text) {
            // Plain words only: a `/` would be read as affix flags.
            let _ = dict.add(w.split('/').next().unwrap_or_default());
        }
    }
    Ok(dict)
}

/// The char ranges of one line (of `len` chars) that hold prose, given
/// the highlight spans on that line.
fn prose_ranges(lang: Language, spans: &[HighlightSpan], len: usize) -> Vec<(usize, usize)> {
    let take = |kinds: &[HighlightKind]| {
        spans
            .iter()
            .filter(|s| kinds.contains(&s.kind))
            .map(|s| (s.start_col, s.end_col))
            .collect()
    };
    match lang {
        Language::Rust | Language::Toml | Language::Yaml => take(&[HighlightKind::Comment]),
        // Everything but code and links.
        Language::Markdown => {
            let mut out = Vec::new();
            let mut at = 0;
            for s in spans
                .iter()
                .filter(|s| matches!(s.kind, HighlightKind::String | HighlightKind::Link))
            {
                if s.start_col > at {
                    out.push((at, s.start_col));
                }
                at = at.max(s.end_col);
            }
            if at < len {
                out.push((at, len));
            }
            out
        }
    }
}

/// Chars that make a token code rather than prose.
fn is_code_char(c: char) -> bool {
    c.is_ascii_digit() || "{}<>[]_=/\\|@#$%^&+~`".contains(c)
}

/// The words worth checking in `chars[start..end]`, as char ranges.
/// Skips text in backticks and tokens that look like code.
fn words(chars: &[char], start: usize, end: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = start;
    let mut in_ticks = false;
    while i < end {
        let c = chars[i];
        if c == '`' {
            in_ticks = !in_ticks;
            i += 1;
            continue;
        }
        if in_ticks || c.is_whitespace() {
            i += 1;
            continue;
        }
        // A whitespace-separated token (stopping at a backtick).
        let t0 = i;
        while i < end && !chars[i].is_whitespace() && chars[i] != '`' {
            i += 1;
        }
        token_words(chars, t0, i, &mut out);
    }
    out
}

fn token_words(chars: &[char], start: usize, end: usize, out: &mut Vec<(usize, usize)>) {
    let token = &chars[start..end];
    if token.iter().any(|&c| is_code_char(c)) {
        return;
    }
    // `foo()` / `foo(x)` is a call.
    if token
        .windows(2)
        .any(|w| w[0].is_alphabetic() && w[1] == '(')
    {
        return;
    }
    // Trim surrounding punctuation: quotes, brackets, `.,;:!?*`.
    let is_wordy = |c: &char| c.is_alphabetic();
    let Some(a) = token.iter().position(is_wordy) else {
        return;
    };
    let b = token.iter().rposition(is_wordy).map_or(a, |b| b + 1);
    let core = &token[a..b];
    // Left inside: `.`/`:` (paths, `e.g`, URLs) or other symbols: code.
    if core
        .iter()
        .any(|&c| !(c.is_alphabetic() || matches!(c, '\'' | '’' | '-')))
    {
        return;
    }
    // Hyphenated words are checked part by part.
    let mut p = 0;
    for part in core.split(|&c| c == '-') {
        let (s, e) = (start + a + p, start + a + p + part.len());
        p += part.len() + 1;
        let trimmed_start = part.iter().take_while(|c| !c.is_alphabetic()).count();
        let trimmed_end = part.iter().rev().take_while(|c| !c.is_alphabetic()).count();
        if trimmed_start + trimmed_end >= part.len() {
            continue;
        }
        let (s, e) = (s + trimmed_start, e - trimmed_end);
        let word = &chars[s..e];
        // Short words are mostly key names and abbreviations; other
        // scripts (CJK...) aren't English.
        if word.len() < 3 || word.iter().any(|&c| c as u32 >= 0x250) {
            continue;
        }
        // Acronyms (`LSP`) and camelCase / PascalCase names are code.
        if word.iter().skip(1).any(|c| c.is_uppercase()) {
            continue;
        }
        out.push((s, e));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Highlighter;

    fn found(lang: Language, src: &str) -> Vec<String> {
        let rope = Rope::from_str(src);
        let spans = Highlighter::for_language(lang).highlight(&rope);
        let mut s = Speller::load_now();
        s.check(lang, &rope, &spans)
            .into_iter()
            .map(|m| {
                rope.line(m.line)
                    .chars()
                    .skip(m.start_col)
                    .take(m.end_col - m.start_col)
                    .collect()
            })
            .collect()
    }

    fn token(s: &str) -> Vec<String> {
        let chars: Vec<char> = s.chars().collect();
        words(&chars, 0, chars.len())
            .into_iter()
            .map(|(a, b)| chars[a..b].iter().collect())
            .collect()
    }

    #[test]
    fn code_like_tokens_are_skipped() {
        assert_eq!(
            token("Call `foo_bar` on (the) buf_len, HashMap and std::fs"),
            ["Call", "the", "and"]
        );
        assert_eq!(token("see foo() or x.len, e.g. this"), ["see", "this"]);
        assert_eq!(
            token("it's a well-known 'quote' LSP"),
            ["it's", "well", "known", "quote"]
        );
        assert_eq!(
            token("https://x.y {name} 42nd 日本語"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn rust_comments_not_strings() {
        let src = "// Thiss is a coment about HashMap.\nfn speling_ok() {\n    let s = \"helo {name}\";\n}\n";
        assert_eq!(found(Language::Rust, src), ["Thiss", "coment"]);
    }

    #[test]
    fn programmer_words_pass() {
        let src = "/// Parses the TOML config with serde, then tokenizes; async-safe.\nfn x() {}\n";
        assert_eq!(found(Language::Rust, src), Vec::<String>::new());
    }

    #[test]
    fn markdown_outside_code() {
        let src = "# Titel\n\nSome txet with `cdoe` and [a lnk](https://exmple.com).\n\n```rust\nlet speling = 1;\n```\n";
        assert_eq!(found(Language::Markdown, src), ["Titel", "txet"]);
    }

    #[test]
    fn toml_comments_only() {
        let src = "# bulid settings\nname = \"wrogn\"\n";
        assert_eq!(found(Language::Toml, src), ["bulid"]);
    }

    #[test]
    fn suggestions() {
        let s = Speller::load_now();
        let sug = s.suggest("coment");
        assert!(sug.iter().any(|w| w == "comment"), "{sug:?}");
        assert!(sug.len() <= MAX_SUGGESTIONS);
    }
}
