//! Per-line diagnostic decorations: gutter sign, underlines, end-of-line text.

use ratatui::style::{Color, Style};
use rim_core::{Diagnostic, DiagnosticSource, Severity};

use crate::theme;

/// Lower is more important: severity first, then compiler, test, clippy.
fn rank(d: &Diagnostic) -> (Severity, u8) {
    let source = match d.source {
        DiagnosticSource::Compiler => 0,
        DiagnosticSource::Test => 1,
        DiagnosticSource::Clippy => 2,
        DiagnosticSource::Yaml => 3,
    };
    (d.severity, source)
}

fn color(d: &Diagnostic) -> Color {
    theme::diagnostic_color(d.source, d.severity)
}

/// The most important diagnostic that starts on `line` (first one wins ties).
fn best_on_line<'a>(diags: &[&'a Diagnostic], line: usize) -> Option<&'a Diagnostic> {
    diags
        .iter()
        .copied()
        .filter(|d| d.start.line == line)
        .min_by_key(|d| rank(d))
}

/// Gutter sign for `line`: compiler error `E`, compiler warning `W`,
/// other compiler notes `i`, anything from clippy `C`, failing test `T`.
pub fn sign(diags: &[&Diagnostic], line: usize) -> Option<(char, Style)> {
    let d = best_on_line(diags, line)?;
    let c = match (d.source, d.severity) {
        (DiagnosticSource::Clippy, _) => 'C',
        (DiagnosticSource::Test, _) => 'T',
        (DiagnosticSource::Compiler | DiagnosticSource::Yaml, Severity::Error) => 'E',
        (DiagnosticSource::Compiler | DiagnosticSource::Yaml, Severity::Warning) => 'W',
        (DiagnosticSource::Compiler | DiagnosticSource::Yaml, _) => 'i',
    };
    Some((c, theme::gutter_sign(color(d))))
}

/// Underlined char ranges (`start..end`, exclusive) on `line`, ordered from
/// least to most important, so applying them in order lets the most
/// important win. Multi-line diagnostics underline every line they cover;
/// empty ranges underline one char so they stay visible.
pub fn underlines(
    diags: &[&Diagnostic],
    line: usize,
    line_len: usize,
) -> Vec<(usize, usize, Color)> {
    let mut covering: Vec<&Diagnostic> = diags
        .iter()
        .copied()
        .filter(|d| d.start.line <= line && line <= d.end.line)
        .collect();
    covering.sort_by_key(|d| std::cmp::Reverse(rank(d)));
    covering
        .into_iter()
        .map(|d| {
            let start = if d.start.line == line { d.start.col } else { 0 };
            let end = if d.end.line == line {
                d.end.col
            } else {
                line_len
            };
            (start, end.max(start + 1), color(d))
        })
        .collect()
}

/// End-of-line text for `line`: the most important message starting there
/// (first line of it only), prefixed with `rustc:` or `clippy:`.
pub fn eol_message(diags: &[&Diagnostic], line: usize) -> Option<(String, Style)> {
    let d = best_on_line(diags, line)?;
    let prefix = d.source.label();
    let msg = d.message.lines().next().unwrap_or("");
    Some((format!("{prefix}: {msg}"), theme::diagnostic_eol(color(d))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rim_core::Position;

    fn diag(line: usize, sev: Severity, source: DiagnosticSource, msg: &str) -> Diagnostic {
        Diagnostic {
            path: "/x.rs".into(),
            start: Position::new(line, 2),
            end: Position::new(line, 5),
            severity: sev,
            source,
            code: None,
            message: msg.into(),
        }
    }

    #[test]
    fn sign_priority() {
        use DiagnosticSource::*;
        let cw = diag(0, Severity::Warning, Clippy, "c");
        let rw = diag(0, Severity::Warning, Compiler, "r");
        let ce = diag(0, Severity::Error, Clippy, "ce");
        let re = diag(0, Severity::Error, Compiler, "e");
        // Compiler beats clippy at equal severity, regardless of order.
        assert_eq!(sign(&[&cw, &rw], 0).unwrap().0, 'W');
        assert_eq!(sign(&[&ce, &re], 0).unwrap().0, 'E');
        // Higher severity wins across sources.
        assert_eq!(sign(&[&rw, &ce], 0).unwrap().0, 'C');
        assert_eq!(sign(&[&cw], 0).unwrap().0, 'C');
        assert!(sign(&[&cw], 1).is_none());
    }

    #[test]
    fn eol_prefix_and_first_line() {
        let c = diag(
            3,
            Severity::Warning,
            DiagnosticSource::Clippy,
            "needless\nmore",
        );
        assert_eq!(eol_message(&[&c], 3).unwrap().0, "clippy: needless");
        let r = diag(3, Severity::Warning, DiagnosticSource::Compiler, "unused");
        assert_eq!(eol_message(&[&c, &r], 3).unwrap().0, "rustc: unused");
    }

    #[test]
    fn multiline_underline() {
        let mut d = diag(1, Severity::Error, DiagnosticSource::Compiler, "x");
        d.end = Position::new(3, 4);
        let ds = [&d];
        assert_eq!(underlines(&ds, 1, 10), vec![(2, 10, theme::ERROR)]);
        assert_eq!(underlines(&ds, 2, 7), vec![(0, 7, theme::ERROR)]);
        assert_eq!(underlines(&ds, 3, 9), vec![(0, 4, theme::ERROR)]);
        assert!(underlines(&ds, 4, 9).is_empty());
    }

    #[test]
    fn underline_order_most_important_last() {
        let c = diag(0, Severity::Warning, DiagnosticSource::Clippy, "c");
        let e = diag(0, Severity::Error, DiagnosticSource::Compiler, "e");
        let u = underlines(&[&e, &c], 0, 10);
        assert_eq!(u.last().unwrap().2, theme::ERROR);
    }
}
