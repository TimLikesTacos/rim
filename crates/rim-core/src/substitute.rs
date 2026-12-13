//! `:s/old/new/flags`: sed-style substitution over a range of lines.
//!
//! `[range]s/pattern/replacement/[flags]`
//! - range: none (the cursor's line), `%` (every line), or `A` / `A,B`
//!   where each address is a line number, `.` (cursor line) or `$` (last).
//! - pattern: a Rust regex (`regex` crate syntax, not vim's).
//! - replacement: `\1`..`\9` and `&` insert groups / the whole match;
//!   `\n`, `\t`, `\&`, `\\` and an escaped delimiter mean what they say.
//! - flags: `g` every match on a line (else the first), `i` ignore case.
//! - Any punctuation can be the delimiter: `s#a/b#c#`.

/// A line address in a range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineRef {
    /// `.`: the cursor's line.
    Current,
    /// `$`: the last line.
    Last,
    /// A line number, zero-based (`:s` takes one-based numbers).
    Number(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Substitute {
    pub start: LineRef,
    pub end: LineRef,
    pub pattern: String,
    /// In `regex` crate syntax (`${1}`, `$$`), already translated.
    pub replacement: String,
    pub global: bool,
    pub ignore_case: bool,
}

/// Parse a command line. None if it isn't a substitution at all (so other
/// commands like `:sp` or `:search` are left alone); an error if it is one
/// but malformed.
pub fn parse(input: &str) -> Option<Result<Substitute, String>> {
    let (start, end, rest) = parse_range(input.trim_start())?;
    let rest = rest.strip_prefix('s')?;
    let delim = rest.chars().next()?;
    if delim.is_alphanumeric() || delim.is_whitespace() || delim == '\\' || delim == '"' {
        return None;
    }
    Some(parse_body(&rest[delim.len_utf8()..], delim, start, end))
}

fn parse_body(body: &str, delim: char, start: LineRef, end: LineRef) -> Result<Substitute, String> {
    let (pattern, rest) = split_field(body, delim, true);
    let (replacement, flags) = match rest {
        Some(rest) => {
            let (r, f) = split_field(rest, delim, false);
            (r, f.unwrap_or_default())
        }
        None => (String::new(), ""),
    };
    if pattern.is_empty() {
        return Err("substitute: empty pattern".into());
    }
    let (mut global, mut ignore_case) = (false, false);
    for f in flags.trim().chars() {
        match f {
            'g' => global = true,
            'i' => ignore_case = true,
            other => return Err(format!("substitute: unknown flag '{other}' (use g, i)")),
        }
    }
    Ok(Substitute {
        start,
        end,
        pattern,
        replacement: translate_replacement(&replacement),
        global,
        ignore_case,
    })
}

/// Text up to the next unescaped `delim`, and what follows it (None if the
/// delimiter never came). `\delim` becomes `delim`; other escapes are kept
/// for the next stage (`keep_escapes`: the regex sees them as written).
fn split_field(s: &str, delim: char, keep_escapes: bool) -> (String, Option<&str>) {
    let mut out = String::new();
    let mut chars = s.char_indices();
    while let Some((i, c)) = chars.next() {
        if c == delim {
            return (out, Some(&s[i + c.len_utf8()..]));
        }
        if c == '\\' {
            match chars.next() {
                Some((_, d)) if d == delim => out.push(d),
                Some((_, d)) => {
                    if keep_escapes || d != delim {
                        out.push('\\');
                    }
                    out.push(d);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    (out, None)
}

/// sed/vim replacement syntax -> `regex` crate syntax.
fn translate_replacement(r: &str) -> String {
    let mut out = String::new();
    let mut chars = r.chars();
    while let Some(c) = chars.next() {
        match c {
            '&' => out.push_str("${0}"),
            '$' => out.push_str("$$"),
            '\\' => match chars.next() {
                Some(d @ '0'..='9') => out.push_str(&format!("${{{d}}}")),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('$') => out.push_str("$$"),
                Some(d) => out.push(d), // `\&`, `\\`, anything else: literal
                None => out.push('\\'),
            },
            c => out.push(c),
        }
    }
    out
}

/// The range in front of `s`, and the rest. None if what follows can't be
/// a substitution's range (e.g. a bare number is `:42`, not this).
fn parse_range(s: &str) -> Option<(LineRef, LineRef, &str)> {
    if let Some(rest) = s.strip_prefix('%') {
        return Some((LineRef::Number(0), LineRef::Last, rest));
    }
    let Some((a, rest)) = parse_addr(s) else {
        return Some((LineRef::Current, LineRef::Current, s));
    };
    if let Some(rest) = rest.strip_prefix(',') {
        let (b, rest) = parse_addr(rest)?;
        return Some((a, b, rest));
    }
    Some((a, a, rest))
}

fn parse_addr(s: &str) -> Option<(LineRef, &str)> {
    if let Some(rest) = s.strip_prefix('.') {
        return Some((LineRef::Current, rest));
    }
    if let Some(rest) = s.strip_prefix('$') {
        return Some((LineRef::Last, rest));
    }
    let digits = s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits == 0 {
        return None;
    }
    let n: usize = s[..digits].parse().ok()?;
    Some((LineRef::Number(n.saturating_sub(1)), &s[digits..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(s: &str) -> Substitute {
        parse(s).expect("is a substitution").expect("parses")
    }

    #[test]
    fn ranges_and_flags() {
        let s = ok("s/foo/bar/");
        assert_eq!((s.start, s.end), (LineRef::Current, LineRef::Current));
        assert_eq!((s.pattern.as_str(), s.replacement.as_str()), ("foo", "bar"));
        assert!(!s.global && !s.ignore_case);

        let s = ok("%s/a/b/gi");
        assert_eq!((s.start, s.end), (LineRef::Number(0), LineRef::Last));
        assert!(s.global && s.ignore_case);

        let s = ok("3,$s/a/b");
        assert_eq!((s.start, s.end), (LineRef::Number(2), LineRef::Last));
        let s = ok(".,10s/a//g");
        assert_eq!(
            (s.start, s.end, s.replacement.as_str()),
            (LineRef::Current, LineRef::Number(9), "")
        );
        assert_eq!(ok("5s/a/b/").start, LineRef::Number(4));
    }

    #[test]
    fn not_a_substitution() {
        for s in ["sp", "split", "search foo", "s", "42", "set x", "w"] {
            assert!(parse(s).is_none(), "{s}");
        }
    }

    #[test]
    fn errors() {
        assert!(parse("s/a/b/x").unwrap().is_err());
        assert!(parse("s//b/").unwrap().is_err());
    }

    #[test]
    fn escapes_and_replacement_syntax() {
        // Escaped delimiter, other delimiters, regex escapes kept.
        assert_eq!(ok(r"s/a\/b/c/").pattern, "a/b");
        assert_eq!(ok("s#a/b#c/d#").replacement, "c/d");
        assert_eq!(ok(r"s/\d+/N/").pattern, r"\d+");
        // Groups, whole match, literal & and $, newline.
        assert_eq!(ok(r"s/(a)(b)/\2\1/").replacement, "${2}${1}");
        assert_eq!(ok(r"s/x/[&] \& $5\n/").replacement, "[${0}] & $$5\n");
    }
}
