//! The terminal's output: stdout, with underline colours written so that
//! terminals without them can't misread them.
//!
//! crossterm writes an underline colour as `ESC[58;2;r;g;bm`. A terminal
//! (or ConPTY, between WSL and Windows Terminal) that doesn't know SGR 58
//! reads that as a list of separate attributes, and the lone `2` turns on
//! *dim*. Ratatui doesn't know, so the dimness leaks over the following text
//! and line numbers until something resets it. The colon form
//! `ESC[58:2::r:g:bm` (ITU T.416, what SGR 58 was defined with) is one
//! parameter: understood by terminals that support underline colours,
//! skipped as a whole by the rest.

use std::io::{self, Write};

/// Buffers a frame and writes it to stdout, fixed up, on `flush` (ratatui
/// flushes after every draw), so a sequence split across writes is still
/// seen whole.
#[derive(Default)]
pub struct Out {
    buf: Vec<u8>,
}

impl Write for Out {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut stdout = io::stdout().lock();
        stdout.write_all(&colon_underline_colors(&self.buf))?;
        self.buf.clear();
        stdout.flush()
    }
}

/// Rewrite `ESC[58;2;r;g;bm` as `ESC[58:2::r:g:bm` and `ESC[58;5;nm` as
/// `ESC[58:5:nm`. Everything else is copied as is.
fn colon_underline_colors(bytes: &[u8]) -> Vec<u8> {
    const START: &[u8] = b"\x1b[58;";
    let mut out = Vec::with_capacity(bytes.len());
    let mut rest = bytes;
    while let Some(i) = find(rest, START) {
        out.extend_from_slice(&rest[..i]);
        let params = &rest[i + START.len()..];
        let end = params
            .iter()
            .position(|b| !(b.is_ascii_digit() || *b == b';'));
        let fields: Option<Vec<&[u8]>> = end
            .filter(|&e| params[e] == b'm')
            .map(|e| params[..e].split(|b| *b == b';').collect());
        let colon = match fields.as_deref() {
            Some([b"2", r, g, b]) => Some([&b"2:"[..], b":", r, b":", g, b":", b].concat()),
            Some([b"5", n]) => Some([&b"5:"[..], n].concat()),
            _ => None,
        };
        match (colon, end) {
            (Some(c), Some(e)) => {
                out.extend_from_slice(b"\x1b[58:");
                out.extend_from_slice(&c);
                out.push(b'm');
                rest = &params[e + 1..];
            }
            // Not one we know: copy the start and carry on after it.
            _ => {
                out.extend_from_slice(START);
                rest = params;
            }
        }
    }
    out.extend_from_slice(rest);
    out
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fix(s: &str) -> String {
        String::from_utf8(colon_underline_colors(s.as_bytes())).unwrap()
    }

    #[test]
    fn underline_colors_use_colons() {
        assert_eq!(
            fix("a\x1b[4m\x1b[58;2;138;164;240mword\x1b[59m b"),
            "a\x1b[4m\x1b[58:2::138:164:240mword\x1b[59m b"
        );
        assert_eq!(fix("\x1b[58;5;9mx"), "\x1b[58:5:9mx");
        // Two in a row, and other colours untouched.
        assert_eq!(
            fix("\x1b[38;2;1;2;3m\x1b[58;2;1;2;3m\x1b[58;2;4;5;6m"),
            "\x1b[38;2;1;2;3m\x1b[58:2::1:2:3m\x1b[58:2::4:5:6m"
        );
    }

    #[test]
    fn leaves_anything_else_alone() {
        for s in [
            "",
            "plain",
            "\x1b[58;",
            "\x1b[58;2;1;2m",
            "\x1b[58;7m",
            "\x1b[58;2;1;2;3",
        ] {
            assert_eq!(fix(s), s);
        }
    }
}
