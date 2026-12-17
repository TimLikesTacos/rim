//! The one built-in dark theme. Deliberately not configurable.

use ratatui::style::{Color, Modifier, Style};
use rim_core::{DiagnosticSource, HighlightKind, Mode, Severity};

const FG: Color = Color::Rgb(0xab, 0xb2, 0xbf);
const GRAY: Color = Color::Rgb(0x5c, 0x63, 0x70);
const RED: Color = Color::Rgb(0xe0, 0x6c, 0x75);
const ORANGE: Color = Color::Rgb(0xd1, 0x9a, 0x66);
const YELLOW: Color = Color::Rgb(0xe5, 0xc0, 0x7b);
const GREEN: Color = Color::Rgb(0x98, 0xc3, 0x79);
const CYAN: Color = Color::Rgb(0x56, 0xb6, 0xc2);
const BLUE: Color = Color::Rgb(0x61, 0xaf, 0xef);
const MAGENTA: Color = Color::Rgb(0xc6, 0x78, 0xdd);
const BAR_BG: Color = Color::Rgb(0x28, 0x2c, 0x34);
const SELECTION_BG: Color = Color::Rgb(0x3e, 0x44, 0x51);

/// Diagnostic colours. Clippy has its own colour regardless of severity so
/// it is always distinguishable from the compiler.
pub const ERROR: Color = RED;
pub const WARNING: Color = YELLOW;
pub const CLIPPY: Color = CYAN;
pub const NOTE: Color = BLUE;
/// Failing tests.
pub const TEST: Color = MAGENTA;
/// Misspelled words (a softer blue than notes).
pub const SPELLING: Color = Color::Rgb(0x8a, 0xa4, 0xf0);

pub fn highlight(kind: HighlightKind) -> Style {
    let s = Style::default();
    match kind {
        HighlightKind::Keyword => s.fg(MAGENTA),
        HighlightKind::Type => s.fg(YELLOW),
        HighlightKind::Function => s.fg(BLUE),
        HighlightKind::Macro => s.fg(CYAN),
        HighlightKind::String => s.fg(GREEN),
        HighlightKind::Number | HighlightKind::Constant => s.fg(ORANGE),
        HighlightKind::Comment => s.fg(GRAY).add_modifier(Modifier::ITALIC),
        HighlightKind::Lifetime => s.fg(ORANGE).add_modifier(Modifier::ITALIC),
        HighlightKind::Attribute => s.fg(YELLOW).add_modifier(Modifier::ITALIC),
        HighlightKind::Variable => s.fg(FG),
        HighlightKind::Module => s.fg(RED),
        HighlightKind::Operator => s.fg(CYAN),
        HighlightKind::Punctuation => s.fg(Color::Rgb(0x82, 0x89, 0x97)),
        HighlightKind::Key => s.fg(RED),
        HighlightKind::Heading => s.fg(BLUE).add_modifier(Modifier::BOLD),
        HighlightKind::Emphasis => s.add_modifier(Modifier::ITALIC),
        HighlightKind::Strong => s.add_modifier(Modifier::BOLD),
        HighlightKind::Link => s.fg(CYAN).add_modifier(Modifier::UNDERLINED),
    }
}

pub fn diagnostic_color(source: DiagnosticSource, severity: Severity) -> Color {
    match (source, severity) {
        (DiagnosticSource::Clippy, _) => CLIPPY,
        (DiagnosticSource::Test, _) => TEST,
        // YAML errors only show in YAML files: no clash with rustc's colours.
        (_, Severity::Error) => ERROR,
        (_, Severity::Warning) => WARNING,
        _ => NOTE,
    }
}

/// Underline for a diagnostic range in the text.
pub fn diagnostic_underline(color: Color) -> Style {
    Style::default()
        .add_modifier(Modifier::UNDERLINED)
        .underline_color(color)
}

/// Dimmed end-of-line diagnostic message.
pub fn diagnostic_eol(color: Color) -> Style {
    Style::default()
        .fg(color)
        .add_modifier(Modifier::DIM | Modifier::ITALIC)
}

/// A note on a line (`Space n`), after the text.
/// Inlay hints (inferred types): there, but clearly not text.
pub fn inlay() -> Style {
    Style::default().fg(GRAY).add_modifier(Modifier::ITALIC)
}

pub fn note() -> Style {
    Style::default().fg(GREEN).add_modifier(Modifier::ITALIC)
}

/// Gutter mark of a noted line (when no diagnostic takes the spot).
pub fn note_sign() -> Style {
    Style::default().fg(GREEN).add_modifier(Modifier::BOLD)
}

pub fn gutter_sign(color: Color) -> Style {
    Style::default().fg(color).add_modifier(Modifier::BOLD)
}

pub fn line_number() -> Style {
    Style::default().fg(GRAY)
}

pub fn line_number_current() -> Style {
    Style::default().fg(YELLOW)
}

/// The `~` shown on rows past the end of the buffer.
pub fn tilde() -> Style {
    Style::default().fg(GRAY)
}

/// The bracket under the cursor and its partner.
pub fn bracket_match() -> Style {
    Style::default()
        .bg(SELECTION_BG)
        .fg(YELLOW)
        .add_modifier(Modifier::BOLD)
}

pub fn selection() -> Style {
    Style::default().bg(SELECTION_BG)
}

/// The `⋯ 12 lines` marker after a closed fold's header.
pub fn fold_marker() -> Style {
    Style::default().fg(GRAY).bg(BAR_BG)
}

// ------------------------------------------------------------- file tree

pub fn tree_dir() -> Style {
    Style::default().fg(BLUE)
}

pub fn tree_file() -> Style {
    Style::default().fg(FG)
}

/// The file shown in the editor.
pub fn tree_current() -> Style {
    Style::default().fg(GREEN).add_modifier(Modifier::BOLD)
}

/// Selected row while the tree has focus.
pub fn tree_selected_focused() -> Style {
    Style::default()
        .bg(SELECTION_BG)
        .add_modifier(Modifier::BOLD)
}

/// Selected row while the editor has focus.
pub fn tree_selected_unfocused() -> Style {
    Style::default().bg(BAR_BG)
}

/// Query line of the fuzzy finder.
pub fn find_prompt() -> Style {
    Style::default().fg(CYAN).add_modifier(Modifier::BOLD)
}

pub fn find_count() -> Style {
    Style::default().fg(GRAY)
}

/// Chars of a result that matched the query.
pub fn find_match() -> Style {
    Style::default().fg(YELLOW).add_modifier(Modifier::BOLD)
}

/// File name bar on top of each split.
pub fn view_header() -> Style {
    Style::default().bg(BAR_BG).fg(GRAY)
}

pub fn view_header_active() -> Style {
    Style::default()
        .bg(SELECTION_BG)
        .fg(FG)
        .add_modifier(Modifier::BOLD)
}

// ------------------------------------------------------------------ popups

pub fn popup() -> Style {
    Style::default().bg(BAR_BG).fg(FG)
}

/// The highlighted row of the completion list.
pub fn completion_selected() -> Style {
    Style::default()
        .bg(SELECTION_BG)
        .fg(FG)
        .add_modifier(Modifier::BOLD)
}

/// The kind column (`fn`, `field`, ...) of the completion list.
pub fn completion_kind() -> Style {
    Style::default().fg(MAGENTA)
}

/// The type / signature column of the completion list.
pub fn completion_detail() -> Style {
    Style::default().fg(GRAY).remove_modifier(Modifier::BOLD)
}

pub fn popup_border() -> Style {
    Style::default().bg(BAR_BG).fg(GRAY)
}

pub fn popup_title() -> Style {
    Style::default()
        .bg(BAR_BG)
        .fg(CYAN)
        .add_modifier(Modifier::BOLD)
}

/// Code inside hover docs.
/// A Markdown heading in hover docs.
pub fn popup_heading() -> Style {
    Style::default()
        .bg(BAR_BG)
        .fg(BLUE)
        .add_modifier(Modifier::BOLD)
}

/// The matched text in a location list row (search hit, reference).
pub fn location_match() -> Style {
    Style::default().fg(YELLOW).add_modifier(Modifier::BOLD)
}

/// Link text in hover docs (the URL itself is dropped).
pub fn popup_link(base: Style) -> Style {
    base.fg(CYAN).add_modifier(Modifier::UNDERLINED)
}

pub fn popup_code() -> Style {
    Style::default().bg(BAR_BG).fg(YELLOW)
}

pub fn tree_border() -> Style {
    Style::default().fg(GRAY)
}

/// Colours standing in for "default" when a terminal cell is inverted.
pub const TERMINAL_FG: Color = FG;
pub const TERMINAL_BG: Color = Color::Rgb(0x28, 0x2c, 0x34);

/// The shown session's tab in the terminal panel header.
pub fn terminal_tab_active() -> Style {
    Style::default()
        .bg(GREEN)
        .fg(BAR_BG)
        .add_modifier(Modifier::BOLD)
}

pub fn status_bar() -> Style {
    Style::default().bg(BAR_BG).fg(FG)
}

pub fn status_mode(mode: Mode) -> Style {
    let bg = match mode {
        Mode::Normal => BLUE,
        Mode::Insert => GREEN,
        Mode::Command | Mode::Search => YELLOW,
        Mode::Tree | Mode::Find | Mode::Problems => CYAN,
        Mode::Terminal => GREEN,
        // Visual and any future visual-like modes.
        _ => MAGENTA,
    };
    Style::default()
        .bg(bg)
        .fg(Color::Black)
        .add_modifier(Modifier::BOLD)
}

/// Source label in the status line (`rustc` / `clippy`).
pub fn status_source(source: DiagnosticSource) -> Style {
    let fg = match source {
        DiagnosticSource::Compiler | DiagnosticSource::Yaml | DiagnosticSource::Rustfmt => FG,
        DiagnosticSource::Clippy => CLIPPY,
        DiagnosticSource::Test => TEST,
    };
    status_bar().fg(fg)
}

/// Passed-tests count in the status line.
pub fn status_pass() -> Style {
    status_bar().fg(GREEN)
}

/// Git branch in the status line.
pub fn status_branch() -> Style {
    status_bar().fg(MAGENTA)
}

/// The watch-mode indicator in the status line.
pub fn status_watch() -> Style {
    status_bar().fg(CYAN)
}

// ---------------------------------------------------------- problems panel

pub fn problems_header() -> Style {
    Style::default()
        .bg(BAR_BG)
        .fg(FG)
        .add_modifier(Modifier::BOLD)
}

pub fn problems_path() -> Style {
    Style::default().fg(GRAY)
}

pub fn problems_message() -> Style {
    Style::default().fg(FG)
}

pub fn problems_clean() -> Style {
    Style::default().fg(GREEN)
}

pub fn problems_hint() -> Style {
    Style::default().fg(GRAY)
}

pub fn status_count(severity: Severity) -> Style {
    let fg = match severity {
        Severity::Error => ERROR,
        _ => WARNING,
    };
    status_bar().fg(fg)
}

pub fn status_separator() -> Style {
    status_bar().fg(GRAY)
}

pub fn message_error() -> Style {
    Style::default().fg(RED)
}
