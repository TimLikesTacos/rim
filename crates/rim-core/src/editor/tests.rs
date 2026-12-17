use std::path::PathBuf;

use super::*;
use crate::diagnostic::DiagnosticSource;

fn ed(s: &str) -> Editor {
    Editor::new(Buffer::from_text(s), Config::default())
}

fn text(e: &Editor) -> String {
    e.buffer.text().to_string()
}

fn typ(e: &mut Editor, s: &str) {
    for c in s.chars() {
        if c == '\n' {
            e.apply(Action::InsertNewline);
        } else {
            e.apply(Action::InsertChar(c));
        }
    }
}

fn rep(n: usize, a: Action) -> Action {
    Action::Repeat(n, Box::new(a))
}

#[test]
fn insert_typing() {
    let mut e = ed("");
    e.apply(Action::SetMode(Mode::Insert));
    typ(&mut e, "fn main\nx");
    assert_eq!(text(&e), "fn main\nx");
    assert_eq!(e.cursor, Position::new(1, 1));
    e.apply(Action::SetMode(Mode::Normal));
    assert_eq!(e.cursor, Position::new(1, 0));
}

#[test]
fn word_motions() {
    let mut e = ed("let foo = bar.baz();");
    e.apply(Action::Move(Motion::WordForward));
    assert_eq!(e.cursor.col, 4);
    e.apply(Action::Move(Motion::WordForward));
    assert_eq!(e.cursor.col, 8);
    e.apply(Action::Move(Motion::WordBackward));
    assert_eq!(e.cursor.col, 4);
}

#[test]
fn word_end_motion() {
    let mut e = ed("let foo = bar.baz();");
    e.apply(Action::Move(Motion::WordEnd));
    assert_eq!(e.cursor.col, 2);
    e.apply(Action::Move(Motion::WordEnd));
    assert_eq!(e.cursor.col, 6);
    e.apply(Action::Move(Motion::WordEnd));
    assert_eq!(e.cursor.col, 8);
    e.apply(Action::Move(Motion::WordEnd));
    assert_eq!(e.cursor.col, 12);
    e.apply(Action::Move(Motion::WordEnd));
    assert_eq!(e.cursor.col, 13);
}

#[test]
fn quit_guards_dirty() {
    let mut e = ed("x");
    e.apply(Action::DeleteForward);
    e.apply(Action::Quit { force: false });
    assert!(!e.should_quit());
    e.apply(Action::Quit { force: true });
    assert!(e.should_quit());
}

#[test]
fn vertical_keeps_desired_col() {
    let mut e = ed("long line here\nab\nanother long line");
    e.apply(Action::Move(Motion::LineEnd));
    e.apply(Action::Move(Motion::Down));
    assert_eq!(e.cursor, Position::new(1, 1));
    e.apply(Action::Move(Motion::Down));
    assert_eq!(e.cursor, Position::new(2, 16));
}

// ------------------------------------------------------------------ undo

#[test]
fn insert_session_is_one_undo_step() {
    let mut e = ed("fn x() {}\n");
    e.apply(Action::Move(Motion::LineEnd));
    e.apply(Action::SetMode(Mode::Insert));
    typ(&mut e, " // hi\nmore");
    e.apply(Action::SetMode(Mode::Normal));
    assert_eq!(text(&e), "fn x() { // hi\nmore}");
    e.apply(Action::Undo);
    assert_eq!(text(&e), "fn x() {}");
    assert_eq!(e.cursor, Position::new(0, 8));
    assert_eq!(e.mode, Mode::Normal);
    e.apply(Action::Redo);
    assert_eq!(text(&e), "fn x() { // hi\nmore}");
    e.apply(Action::Redo);
    assert_eq!(e.message.as_ref().unwrap().text, "already at newest change");
}

#[test]
fn normal_edits_undo_individually() {
    let mut e = ed("abc\ndef\nghi");
    e.apply(Action::DeleteForward);
    e.apply(Action::Move(Motion::Down));
    e.apply(Action::DeleteLine);
    assert_eq!(text(&e), "bc\nghi");
    e.apply(Action::Undo);
    assert_eq!(text(&e), "bc\ndef\nghi");
    assert_eq!(e.cursor.line, 1);
    e.apply(Action::Undo);
    assert_eq!(text(&e), "abc\ndef\nghi");
    assert_eq!(e.cursor, Position::new(0, 0));
    e.apply(Action::Undo);
    assert_eq!(e.message.as_ref().unwrap().text, "already at oldest change");
    // A new edit clears the redo stack.
    e.apply(Action::DeleteForward);
    e.apply(Action::Redo);
    assert_eq!(text(&e), "bc\ndef\nghi");
}

#[test]
fn open_line_and_typing_is_one_step() {
    let mut e = ed("a");
    e.apply(Action::OpenLineBelow);
    typ(&mut e, "b");
    e.apply(Action::SetMode(Mode::Normal));
    e.apply(Action::Undo);
    assert_eq!(text(&e), "a");
}

#[test]
fn repeat_undo() {
    let mut e = ed("abcd");
    for _ in 0..3 {
        e.apply(Action::DeleteForward);
    }
    e.apply(rep(2, Action::Undo));
    assert_eq!(text(&e), "bcd");
    e.apply(rep(5, Action::Redo));
    assert_eq!(text(&e), "d");
}

#[test]
fn moves_are_not_undo_steps() {
    let mut e = ed("ab\ncd");
    e.apply(Action::DeleteForward);
    e.apply(Action::Move(Motion::Down));
    e.apply(Action::Undo);
    assert_eq!(text(&e), "ab\ncd");
}

// -------------------------------------------------------- operators

#[test]
fn dd_then_p_pastes_line_below() {
    let mut e = ed("one\ntwo\nthree\n");
    e.apply(Action::DeleteLine);
    assert_eq!(text(&e), "two\nthree");
    e.apply(Action::PasteAfter);
    assert_eq!(text(&e), "two\none\nthree");
    assert_eq!(e.cursor, Position::new(1, 0));
    e.apply(Action::Move(Motion::FileEnd));
    e.apply(Action::PasteAfter);
    assert_eq!(text(&e), "two\none\nthree\none");
    e.apply(Action::Move(Motion::FileStart));
    e.apply(Action::PasteBefore);
    assert_eq!(text(&e), "one\ntwo\none\nthree\none");
}

#[test]
fn paste_below_last_line_without_trailing_newline() {
    let mut e = ed("a\nb");
    e.apply(Action::YankLine);
    e.apply(Action::Move(Motion::Down));
    e.apply(Action::PasteAfter);
    assert_eq!(text(&e), "a\nb\na");
    assert_eq!(e.cursor, Position::new(2, 0));
}

#[test]
fn count_dd_fills_register_with_all_lines() {
    let mut e = ed("1\n2\n3\n4\n");
    e.apply(rep(3, Action::DeleteLine));
    assert_eq!(text(&e), "4");
    assert_eq!(e.register.as_ref().unwrap().text, "1\n2\n3\n");
    e.apply(Action::PasteBefore);
    assert_eq!(text(&e), "1\n2\n3\n4");
    e.apply(Action::Undo);
    assert_eq!(text(&e), "4");
}

#[test]
fn delete_word_and_paste_charwise() {
    let mut e = ed("let foo = 1;");
    e.apply(Action::Delete(Motion::WordForward));
    assert_eq!(text(&e), "foo = 1;");
    assert_eq!(e.register.as_ref().unwrap().text, "let ");
    e.apply(Action::Move(Motion::LineEnd));
    e.apply(Action::PasteAfter);
    assert_eq!(text(&e), "foo = 1;let ");
    assert_eq!(e.cursor.col, 11);
}

#[test]
fn dw_on_last_word_stays_on_line() {
    let mut e = ed("ab cd\n    ef");
    e.apply(Action::Move(Motion::WordForward));
    e.apply(Action::Delete(Motion::WordForward));
    assert_eq!(text(&e), "ab \n    ef");
    let mut e = ed("ab cd");
    e.apply(Action::Move(Motion::WordForward));
    e.apply(Action::Delete(Motion::WordForward));
    assert_eq!(text(&e), "ab ");
}

#[test]
fn counted_x_fills_register() {
    let mut e = ed("abcdef");
    e.apply(rep(3, Action::DeleteForward));
    assert_eq!(text(&e), "def");
    assert_eq!(e.register.as_ref().unwrap().text, "abc");
    e.apply(rep(9, Action::DeleteForward));
    assert_eq!(text(&e), "");
}

#[test]
fn counted_motion_operator() {
    let mut e = ed("a b c d");
    e.apply(rep(2, Action::Delete(Motion::WordForward)));
    assert_eq!(text(&e), "c d");
    let mut e = ed("1\n2\n3\n4");
    e.apply(rep(2, Action::Delete(Motion::Down)));
    assert_eq!(text(&e), "4");
}

#[test]
fn delete_to_line_end_and_x_fill_register() {
    let mut e = ed("hello world");
    e.apply(Action::Move(Motion::WordForward));
    e.apply(Action::Delete(Motion::LineEnd));
    assert_eq!(text(&e), "hello ");
    assert_eq!(e.cursor.col, 5);
    e.apply(Action::Move(Motion::LineStart));
    e.apply(Action::DeleteForward);
    assert_eq!(e.register.as_ref().unwrap().text, "h");
    e.apply(Action::PasteAfter);
    assert_eq!(text(&e), "ehllo ");
}

#[test]
fn change_word_is_like_ce() {
    let mut e = ed("foo bar");
    e.apply(Action::Change(Motion::WordForward));
    assert_eq!(e.mode, Mode::Insert);
    assert_eq!(text(&e), " bar");
    typ(&mut e, "baz");
    e.apply(Action::SetMode(Mode::Normal));
    assert_eq!(text(&e), "baz bar");
    // The whole change is one undo step.
    e.apply(Action::Undo);
    assert_eq!(text(&e), "foo bar");
    // On the last char of a word only that char changes.
    e.apply(Action::Move(Motion::WordEnd));
    e.apply(Action::Change(Motion::WordForward));
    assert_eq!(text(&e), "fo bar");
}

#[test]
fn change_line_keeps_indent() {
    let mut e = ed("fn f() {\n    old();\n}");
    e.apply(Action::Move(Motion::Down));
    e.apply(Action::ChangeLine);
    assert_eq!(text(&e), "fn f() {\n    \n}");
    assert_eq!(e.cursor, Position::new(1, 4));
    assert_eq!(e.register.as_ref().unwrap().text, "    old();\n");
}

#[test]
fn yank_does_not_modify() {
    let mut e = ed("abc def");
    e.apply(Action::Move(Motion::WordForward));
    e.apply(Action::Yank(Motion::WordBackward));
    assert_eq!(text(&e), "abc def");
    assert_eq!(e.register.as_ref().unwrap().text, "abc ");
    assert_eq!(e.cursor.col, 0);
    assert!(!e.buffer.is_dirty());
    e.apply(Action::Undo);
    assert_eq!(e.message.as_ref().unwrap().text, "already at oldest change");
}

#[test]
fn paste_empty_register_is_error() {
    let mut e = ed("x");
    e.apply(Action::PasteAfter);
    assert_eq!(e.message.as_ref().unwrap().kind, MessageKind::Error);
}

#[test]
fn crlf_paste_uses_crlf() {
    let mut e = ed("a\r\nb\r\n");
    e.apply(Action::DeleteLine);
    assert_eq!(e.register.as_ref().unwrap().text, "a\n");
    e.apply(Action::PasteAfter);
    assert_eq!(text(&e), "b\r\na");
}

// ---------------------------------------------------------------- visual

#[test]
fn visual_charwise_selection_and_delete() {
    let mut e = ed("hello world");
    e.apply(Action::Move(Motion::WordForward));
    e.apply(Action::SetMode(Mode::Visual));
    e.apply(Action::Move(Motion::WordBackward));
    assert_eq!(
        e.selection(),
        Some((Position::new(0, 0), Position::new(0, 6)))
    );
    e.apply(Action::VisualDelete);
    assert_eq!(text(&e), "orld");
    assert_eq!(e.mode, Mode::Normal);
    assert_eq!(e.selection(), None);
    assert_eq!(e.register.as_ref().unwrap().text, "hello w");
}

#[test]
fn visual_line_yank_and_change() {
    let mut e = ed("a\n  b\nc\n");
    e.apply(Action::Move(Motion::Down));
    e.apply(Action::SetMode(Mode::VisualLine));
    e.apply(Action::Move(Motion::Down));
    assert_eq!(
        e.selection(),
        Some((Position::new(1, 0), Position::new(2, 0)))
    );
    e.apply(Action::VisualYank);
    assert_eq!(e.mode, Mode::Normal);
    assert_eq!(e.cursor.line, 1);
    let reg = e.register.clone().unwrap();
    assert!(reg.linewise);
    assert_eq!(reg.text, "  b\nc\n");

    e.apply(Action::SetMode(Mode::VisualLine));
    e.apply(Action::VisualChange);
    assert_eq!(e.mode, Mode::Insert);
    assert_eq!(text(&e), "a\n  \nc");
}

#[test]
fn switching_visual_kinds_keeps_anchor() {
    let mut e = ed("abc\ndef");
    e.apply(Action::Move(Motion::Right));
    e.apply(Action::SetMode(Mode::Visual));
    e.apply(Action::Move(Motion::Down));
    e.apply(Action::SetMode(Mode::VisualLine));
    assert_eq!(e.visual_anchor, Position::new(0, 1));
    e.apply(Action::VisualDelete);
    assert_eq!(text(&e), "");
}

#[test]
fn visual_delete_across_lines() {
    let mut e = ed("abc\ndef");
    e.apply(Action::Move(Motion::Right));
    e.apply(Action::SetMode(Mode::Visual));
    e.apply(Action::Move(Motion::Down));
    e.apply(Action::VisualDelete);
    assert_eq!(text(&e), "af");
    e.apply(Action::Undo);
    assert_eq!(text(&e), "abc\ndef");
}

// ----------------------------------------------------------------- counts

#[test]
fn counted_moves() {
    let mut e = ed("0\n1\n2\n3\n4\n5");
    e.apply(rep(3, Action::Move(Motion::Down)));
    assert_eq!(e.cursor.line, 3);
    e.apply(rep(0, Action::Move(Motion::Up)));
    assert_eq!(e.cursor.line, 2);
    e.apply(Action::Move(Motion::GotoLine(5)));
    assert_eq!(e.cursor.line, 5);
}

// ----------------------------------------------------------------- search

#[test]
fn search_forward_wraps_and_repeats() {
    let mut e = ed("foo bar\nbaz foo\nfoo");
    e.apply(Action::Search("foo".into()));
    assert_eq!(e.cursor, Position::new(1, 4));
    e.apply(Action::SearchNext);
    assert_eq!(e.cursor, Position::new(2, 0));
    e.apply(Action::SearchNext);
    assert_eq!(e.cursor, Position::new(0, 0));
    assert!(e.message.as_ref().unwrap().text.contains("BOTTOM"));
    e.apply(Action::SearchPrev);
    assert_eq!(e.cursor, Position::new(2, 0));
    e.apply(Action::SearchPrev);
    assert_eq!(e.cursor, Position::new(1, 4));
    e.apply(Action::Search(String::new()));
    assert_eq!(e.cursor, Position::new(2, 0));
}

#[test]
fn search_not_found_and_unicode() {
    let mut e = ed("héllo wörld");
    e.apply(Action::Search("zzz".into()));
    let msg = e.message.clone().unwrap();
    assert_eq!(msg.kind, MessageKind::Error);
    assert_eq!(msg.text, "pattern not found: zzz");
    e.apply(Action::Search("wö".into()));
    assert_eq!(e.cursor, Position::new(0, 6));
    assert_eq!(e.last_search.as_deref(), Some("wö"));
}

#[test]
fn search_next_without_pattern() {
    let mut e = ed("x");
    e.apply(Action::SearchNext);
    assert_eq!(e.message.as_ref().unwrap().kind, MessageKind::Error);
}

// ------------------------------------------------------------ diagnostics

fn diag(path: &str, line: usize, col: usize, sev: Severity, msg: &str) -> Diagnostic {
    Diagnostic {
        path: PathBuf::from(path),
        start: Position::new(line, col),
        end: Position::new(line, col + 1),
        severity: sev,
        source: DiagnosticSource::Compiler,
        code: None,
        message: msg.into(),
        detail: None,
    }
}

#[test]
fn diagnostic_navigation_wraps() {
    let dir = std::env::temp_dir();
    let path = dir.join("rim_core_diag_nav_test.rs");
    let mut buf = Buffer::from_text("aaa\nbbb\nccc\n");
    buf.save_as(&path).unwrap();
    let p = buf.path().unwrap().to_str().unwrap().to_string();
    let _ = std::fs::remove_file(&path);
    let mut e = Editor::new(buf, Config::default());
    e.diagnostics = vec![
        diag(&p, 2, 1, Severity::Warning, "third"),
        diag(&p, 1, 9, Severity::Error, "second"),
        diag("/other/file.rs", 0, 2, Severity::Error, "elsewhere"),
        diag(&p, 0, 0, Severity::Warning, "first"),
    ];
    e.apply(Action::NextDiagnostic);
    // Past end of line -> clamped onto the line.
    assert_eq!(e.cursor, Position::new(1, 2));
    let m = e.message.clone().unwrap();
    assert_eq!((m.text.as_str(), m.kind), ("second", MessageKind::Error));
    e.apply(Action::NextDiagnostic);
    assert_eq!(e.cursor, Position::new(2, 1));
    e.apply(Action::NextDiagnostic);
    assert_eq!(e.cursor, Position::new(0, 0));
    assert_eq!(e.message.as_ref().unwrap().text, "first");
    e.apply(Action::PrevDiagnostic);
    assert_eq!(e.cursor, Position::new(2, 1));
    e.apply(Action::PrevDiagnostic);
    assert_eq!(e.cursor, Position::new(1, 2));
}

#[test]
fn no_diagnostics_message() {
    let mut e = ed("x");
    e.apply(Action::NextDiagnostic);
    assert_eq!(e.message.as_ref().unwrap().text, "no diagnostics");
}

// ------------------------------------------------------------ auto-indent

#[test]
fn newline_copies_indent_and_indents_after_brace() {
    let mut e = ed("");
    e.apply(Action::SetMode(Mode::Insert));
    typ(&mut e, "fn main() {\nlet x = 1;\nif x {\nfoo(\n1,\n)\n}\n}");
    assert_eq!(
        text(&e),
        "fn main() {\n    let x = 1;\n    if x {\n        foo(\n            1,\n        )\n    }\n}"
    );
}

#[test]
fn newline_between_braces_splits() {
    let mut e = ed("    fn f() {}");
    e.apply(Action::Move(Motion::LineEnd));
    e.apply(Action::SetMode(Mode::Insert));
    e.apply(Action::InsertNewline);
    assert_eq!(text(&e), "    fn f() {\n        \n    }");
    assert_eq!(e.cursor, Position::new(1, 8));
}

#[test]
fn open_line_indents() {
    let mut e = ed("    if x {\n    }");
    e.apply(Action::OpenLineBelow);
    assert_eq!(e.cursor, Position::new(1, 8));
    e.apply(Action::SetMode(Mode::Normal));
    // Unused auto-indent is dropped on Esc.
    assert_eq!(text(&e), "    if x {\n\n    }");
    e.apply(Action::Move(Motion::Down));
    e.apply(Action::OpenLineAbove);
    assert_eq!(e.cursor, Position::new(2, 8));
    typ(&mut e, "y");
    assert_eq!(text(&e), "    if x {\n\n        y\n    }");
}

#[test]
fn enter_on_blank_indented_line_strips_it() {
    let mut e = ed("    x {");
    e.apply(Action::Move(Motion::LineEnd));
    e.apply(Action::SetMode(Mode::Insert));
    e.apply(Action::Move(Motion::Right));
    typ(&mut e, "\n\n");
    assert_eq!(text(&e), "    x {\n\n        ");
}

#[test]
fn backspace_in_indent_removes_a_level() {
    let mut e = ed("        x");
    e.apply(Action::Move(Motion::LineFirstNonBlank));
    e.apply(Action::SetMode(Mode::Insert));
    e.apply(Action::DeleteBackward);
    assert_eq!(text(&e), "    x");
    e.apply(Action::DeleteBackward);
    assert_eq!(text(&e), "x");
}

#[test]
fn backspace_at_line_start_joins_crlf() {
    let mut e = ed("ab\r\ncd");
    e.apply(Action::Move(Motion::Down));
    e.apply(Action::SetMode(Mode::Insert));
    e.apply(Action::Move(Motion::LineStart));
    e.apply(Action::DeleteBackward);
    assert_eq!(text(&e), "abcd");
    assert_eq!(e.cursor, Position::new(0, 2));
}

#[test]
fn crlf_newline() {
    let mut e = ed("a {\r\n}");
    e.apply(Action::OpenLineBelow);
    assert_eq!(text(&e), "a {\r\n    \r\n}");
}

// ----------------------------------------------------- trailing newline

#[test]
fn trailing_newline_cursor_and_edits() {
    let mut e = ed("a\nb\n");
    e.apply(Action::Move(Motion::FileEnd));
    assert_eq!(e.cursor, Position::new(1, 0));
    e.apply(Action::Move(Motion::Down));
    assert_eq!(e.cursor, Position::new(1, 0));
    e.apply(Action::DeleteLine);
    assert_eq!(text(&e), "a");
    assert_eq!(e.cursor, Position::new(0, 0));
    e.apply(Action::OpenLineBelow);
    typ(&mut e, "c");
    assert_eq!(text(&e), "a\nc");
    e.apply(Action::SetMode(Mode::Normal));
    e.apply(Action::Delete(Motion::FileEnd));
    assert_eq!(text(&e), "a");
}

// ------------------------------------------------------- multiple files

fn temp_files(names: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rim-multi-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (n, body) in names {
        std::fs::write(dir.join(n), body).unwrap();
    }
    dir
}

#[test]
fn switching_files_keeps_cursor_and_undo() {
    let dir = temp_files(&[("a.rs", "aaa\nbbb\n"), ("b.rs", "xxx\n")]);
    let mut e = Editor::new(Buffer::open(&dir.join("a.rs")).unwrap(), Config::default());
    e.apply(Action::Move(Motion::Down));
    e.apply(Action::DeleteLine);
    assert_eq!(text(&e), "aaa");

    e.apply(Action::OpenFile(dir.join("b.rs")));
    assert_eq!(text(&e), "xxx");
    assert_eq!(e.cursor, Position::new(0, 0));
    e.apply(Action::Undo); // nothing to undo in b.rs
    assert_eq!(text(&e), "xxx");

    e.apply(Action::AlternateFile);
    assert_eq!(text(&e), "aaa");
    e.apply(Action::Undo);
    assert_eq!(text(&e), "aaa\nbbb");
    assert_eq!(e.open_paths().count(), 2);

    // Re-opening an already open file switches to it instead of re-reading.
    e.apply(Action::OpenFile(dir.join("b.rs")));
    e.apply(Action::OpenFile(dir.join("a.rs")));
    assert_eq!(text(&e), "aaa\nbbb");
    assert_eq!(e.open_paths().count(), 2);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn quit_and_save_all_cover_background_files() {
    let dir = temp_files(&[("a.rs", "aaa\n"), ("b.rs", "bbb\n")]);
    let mut e = Editor::new(Buffer::open(&dir.join("a.rs")).unwrap(), Config::default());
    e.apply(Action::DeleteForward);
    e.apply(Action::OpenFile(dir.join("b.rs")));
    e.apply(Action::Quit { force: false });
    assert!(!e.should_quit());
    assert!(e.message.as_ref().unwrap().text.contains("a.rs"));

    e.apply(Action::SaveAll);
    assert!(!e.any_dirty());
    assert_eq!(std::fs::read_to_string(dir.join("a.rs")).unwrap(), "aa\n");
    e.apply(Action::Quit { force: false });
    assert!(e.should_quit());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn scratch_buffer_is_dropped_when_opening_a_file() {
    let dir = temp_files(&[("a.rs", "aaa\n")]);
    let mut e = ed("");
    e.apply(Action::OpenFile(dir.join("a.rs")));
    e.apply(Action::AlternateFile);
    assert!(
        e.message
            .as_ref()
            .unwrap()
            .text
            .contains("no other open file")
    );
    assert_eq!(text(&e), "aaa");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn tree_open_file_focuses_editor() {
    let dir = temp_files(&[("a.rs", "aaa\n"), ("b.rs", "bbb\n")]);
    let mut e = Editor::new(Buffer::open(&dir.join("a.rs")).unwrap(), Config::default());
    e.tree = FileTree::new(dir.clone());
    e.apply(Action::ToggleTree);
    assert_eq!(e.mode, Mode::Tree);
    assert!(e.tree.visible);
    assert_eq!(e.tree.selected_entry().unwrap().name(), "a.rs"); // revealed
    e.apply(Action::TreeMove(1));
    e.apply(Action::TreeOpen);
    assert_eq!(text(&e), "bbb");
    assert_eq!(e.mode, Mode::Normal);
    assert!(e.tree.visible);
    e.apply(Action::ToggleTree); // open but unfocused -> focus
    assert_eq!(e.mode, Mode::Tree);
    assert_eq!(e.tree.selected_entry().unwrap().name(), "b.rs");
    e.apply(Action::ToggleTree); // focused -> close
    assert!(!e.tree.visible);
    assert_eq!(e.mode, Mode::Normal);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn fuzzy_find_opens_and_restores() {
    let dir = temp_files(&[("alpha.rs", "a\n"), ("beta.rs", "b\n")]);
    let mut e = Editor::new(
        Buffer::open(&dir.join("alpha.rs")).unwrap(),
        Config::default(),
    );
    e.tree = FileTree::new(dir.clone());

    // From normal mode with the tree hidden: hidden again afterwards.
    e.apply(Action::FindStart);
    assert_eq!(e.mode, Mode::Find);
    assert!(e.tree.visible);
    for c in "bet".chars() {
        e.apply(Action::FindInput(c));
    }
    e.apply(Action::FindOpen);
    assert_eq!(text(&e), "b");
    assert_eq!(e.mode, Mode::Normal);
    assert!(!e.tree.visible);
    assert!(e.tree.finder.is_none());

    // From the tree: Esc goes back to the tree.
    e.apply(Action::ToggleTree);
    e.apply(Action::FindStart);
    e.apply(Action::FindCancel);
    assert_eq!(e.mode, Mode::Tree);
    assert!(e.tree.visible);

    // Backspace on an empty query cancels too.
    e.apply(Action::FindStart);
    e.apply(Action::FindBackspace);
    assert_eq!(e.mode, Mode::Tree);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn problems_panel_sorts_and_jumps() {
    let dir = temp_files(&[("a.rs", "one\ntwo\nthree\n"), ("b.rs", "x\n")]);
    let mut e = Editor::new(Buffer::open(&dir.join("b.rs")).unwrap(), Config::default());
    let d = |file: &str, line, sev, source| Diagnostic {
        path: dir.join(file),
        start: Position::new(line, 1),
        end: Position::new(line, 2),
        severity: sev,
        source,
        code: None,
        message: format!("{file}:{line}"),
        detail: None,
    };
    e.diagnostics = vec![
        d("a.rs", 0, Severity::Warning, DiagnosticSource::Clippy),
        d("a.rs", 2, Severity::Error, DiagnosticSource::Test),
        d("b.rs", 0, Severity::Warning, DiagnosticSource::Compiler),
        d("a.rs", 1, Severity::Error, DiagnosticSource::Compiler),
    ];
    let order: Vec<String> = e
        .problems_list()
        .iter()
        .map(|d| d.message.clone())
        .collect();
    assert_eq!(order, ["a.rs:1", "a.rs:2", "b.rs:0", "a.rs:0"]);

    e.apply(Action::ToggleProblems);
    assert_eq!(e.mode, Mode::Problems);
    e.apply(Action::ProblemsMove(1));
    e.apply(Action::ProblemsOpen);
    assert_eq!(e.mode, Mode::Normal);
    assert_eq!(e.buffer.path(), Some(dir.join("a.rs").as_path()));
    assert_eq!(e.cursor, Position::new(2, 1));
    assert!(e.problems.visible);
    e.apply(Action::ToggleProblems); // focus
    e.apply(Action::ToggleProblems); // close
    assert!(!e.problems.visible);
    e.apply(Action::ProblemsMove(99)); // clamped, no panic
    std::fs::remove_dir_all(dir).unwrap();
}

// ---------------------------------------------------------------- splits

#[test]
fn splits_share_documents_with_separate_cursors() {
    use crate::layout::{Area, Direction, SplitDir};
    let dir = temp_files(&[("a.rs", "1\n2\n3\n4\n"), ("b.rs", "b\n")]);
    let mut e = Editor::new(Buffer::open(&dir.join("a.rs")).unwrap(), Config::default());
    e.set_text_area(Area::new(0, 0, 81, 20));

    e.apply(Action::Move(Motion::FileEnd));
    e.apply(Action::Split(SplitDir::Vertical)); // new view (right) on a.rs, focused
    assert_eq!(e.view_count(), 2);
    assert_eq!(e.active_view, 1);
    assert_eq!(e.view_height, 19); // header row
    e.apply(Action::Move(Motion::FileStart));
    e.apply(Action::OpenFile(dir.join("b.rs")));
    assert_eq!(text(&e), "b");

    // Left view still shows a.rs with its own cursor; edits there show in both.
    e.apply(Action::FocusDirection(Direction::Left));
    assert_eq!(e.active_view, 0);
    assert_eq!(text(&e), "1\n2\n3\n4");
    assert_eq!(e.cursor.line, 3);
    e.apply(Action::Split(SplitDir::Horizontal)); // view 2 below view 0, on a.rs
    e.apply(Action::DeleteLine);
    e.apply(Action::FocusDirection(Direction::Up));
    assert_eq!(e.active_view, 0);
    assert_eq!(text(&e), "1\n2\n3");
    assert_eq!(e.cursor.line, 2); // clamped after the other view's edit

    let views = e.views();
    assert_eq!(views.len(), 3);
    assert!(views.iter().all(|v| v.header));
    assert_eq!(views.iter().filter(|v| v.active).count(), 1);
    let right = views.iter().find(|v| v.id == 1).unwrap();
    assert_eq!(right.buffer.text().to_string(), "b");

    // :q closes splits; the last one quits.
    e.apply(Action::Quit { force: false });
    assert_eq!(e.view_count(), 2);
    assert!(!e.should_quit());
    e.apply(Action::CloseView);
    assert_eq!(e.view_count(), 1);
    e.apply(Action::CloseView);
    assert!(e.message.as_ref().unwrap().text.contains("only split"));
    assert!(!e.views()[0].header);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn ctrl_arrows_reach_tree_and_problems() {
    use crate::layout::{Area, Direction};
    let mut e = ed("x");
    e.set_text_area(Area::new(30, 0, 50, 20));
    e.tree.visible = true;
    e.problems.visible = true;
    e.apply(Action::FocusDirection(Direction::Left));
    assert_eq!(e.mode, Mode::Tree);
    e.apply(Action::FocusDirection(Direction::Right));
    assert_eq!(e.mode, Mode::Normal);
    e.apply(Action::FocusDirection(Direction::Down));
    assert_eq!(e.mode, Mode::Problems);
    e.apply(Action::FocusDirection(Direction::Up));
    assert_eq!(e.mode, Mode::Normal);
}

#[test]
fn scroll_view_drags_cursor_along() {
    use crate::layout::Area;
    let mut e = ed(&"x\n".repeat(100));
    e.set_text_area(Area::new(0, 0, 80, 10));
    e.apply(Action::ScrollView(20));
    assert_eq!(e.scroll, 20);
    assert_eq!(e.cursor.line, 20);
    e.apply(Action::SetCursor(Position::new(25, 0)));
    e.apply(Action::ScrollView(-30));
    assert_eq!(e.scroll, 0);
    assert_eq!(e.cursor.line, 9);
}

#[test]
fn rename_edits_open_and_unopened_files() {
    use crate::textedit::{FileEdit, TextEdit};
    let dir = temp_files(&[("a.rs", "let foo = 1;\n"), ("b.rs", "use foo;\n")]);
    let mut e = Editor::new(Buffer::open(&dir.join("a.rs")).unwrap(), Config::default());
    e.apply(Action::Move(Motion::WordForward));
    assert_eq!(e.word_under_cursor().as_deref(), Some("foo"));
    let edit = |line, col| {
        vec![TextEdit {
            start: Position::new(line, col),
            end: Position::new(line, col + 3),
            new_text: "bar".into(),
        }]
    };
    e.apply(Action::ApplyEdits(vec![
        FileEdit {
            path: dir.join("a.rs"),
            edits: edit(0, 4),
        },
        FileEdit {
            path: dir.join("b.rs"),
            edits: edit(0, 4),
        },
    ]));
    assert_eq!(text(&e), "let bar = 1;");
    assert!(e.message.as_ref().unwrap().text.contains("2 file(s)"));
    e.apply(Action::OpenFile(dir.join("b.rs")));
    assert_eq!(text(&e), "use bar;");
    assert!(e.buffer.is_dirty());
    e.apply(Action::AlternateFile);
    e.apply(Action::Undo);
    assert_eq!(text(&e), "let foo = 1;");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn replace_char_with_count_and_undo() {
    let mut e = ed("abcdef");
    e.apply(Action::ReplaceChar('x'));
    assert_eq!(text(&e), "xbcdef");
    e.apply(Action::Move(Motion::Right));
    e.apply(rep(3, Action::ReplaceChar('y')));
    assert_eq!(text(&e), "xyyyef");
    assert_eq!(e.cursor.col, 3);
    e.apply(rep(9, Action::ReplaceChar('z'))); // too few chars: nothing
    assert_eq!(text(&e), "xyyyef");
    e.apply(Action::Undo);
    assert_eq!(text(&e), "xbcdef");
}

#[test]
fn next_error_cycles_across_files() {
    let dir = temp_files(&[("a.rs", "1\n2\n3\n"), ("b.rs", "1\n2\n")]);
    let mut e = Editor::new(Buffer::open(&dir.join("a.rs")).unwrap(), Config::default());
    let d = |file: &str, line, sev, source| Diagnostic {
        path: dir.join(file),
        start: Position::new(line, 0),
        end: Position::new(line, 1),
        severity: sev,
        source,
        code: None,
        message: format!("{file}:{line}"),
        detail: None,
    };
    e.diagnostics = vec![
        d("b.rs", 1, Severity::Error, DiagnosticSource::Test),
        d("a.rs", 2, Severity::Error, DiagnosticSource::Compiler),
        d("a.rs", 1, Severity::Warning, DiagnosticSource::Compiler), // skipped
    ];
    e.apply(Action::NextError);
    assert_eq!(
        (
            e.buffer
                .path()
                .unwrap()
                .file_name()
                .unwrap()
                .to_str()
                .unwrap(),
            e.cursor.line
        ),
        ("a.rs", 2)
    );
    e.apply(Action::NextError);
    assert_eq!(
        (
            e.buffer
                .path()
                .unwrap()
                .file_name()
                .unwrap()
                .to_str()
                .unwrap(),
            e.cursor.line
        ),
        ("b.rs", 1)
    );
    assert!(e.message.as_ref().unwrap().text.starts_with("test: b.rs:1"));
    e.apply(Action::NextError); // wraps
    assert_eq!(e.cursor.line, 2);
    e.apply(Action::PrevError);
    assert_eq!(e.cursor.line, 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn popup_scrolling_is_clamped() {
    let mut e = ed("");
    e.popup = Some(Popup {
        title: "docs".into(),
        lines: vec!["x".into(); 40],
        kind: PopupKind::Hover,
        rows: 40,
        height: 10,
        ..Default::default()
    });
    let scroll = |e: &Editor| e.popup.as_ref().unwrap().scroll;
    e.apply(Action::PopupFocus);
    assert!(e.popup.as_ref().unwrap().focused);
    e.apply(Action::PopupScroll(-1));
    assert_eq!(scroll(&e), 0);
    e.apply(Action::PopupScroll(3));
    assert_eq!(scroll(&e), 3);
    e.apply(Action::PopupHalfPage(1));
    assert_eq!(scroll(&e), 8);
    e.apply(Action::PopupBottom);
    assert_eq!(scroll(&e), 30);
    e.apply(Action::PopupScroll(5));
    assert_eq!(scroll(&e), 30);
    e.apply(Action::PopupHalfPage(-1));
    assert_eq!(scroll(&e), 25);
    e.apply(Action::PopupTop);
    assert_eq!(scroll(&e), 0);
    e.apply(Action::PopupClose);
    assert!(e.popup.is_none());
}

const FOLD_SRC: &str = "fn a() {\n    one();\n    two();\n}\nfn b() {\n    three();\n}\n";

fn folds(e: &Editor) -> Vec<(usize, usize)> {
    e.buffer
        .folds()
        .iter()
        .map(|f| (f.header, f.last))
        .collect()
}

#[test]
fn fold_toggle_and_movement() {
    let mut e = ed(FOLD_SRC);
    e.cursor = Position::new(1, 4);
    e.apply(Action::FoldClose);
    // Inside a block: it folds and the cursor goes to its header.
    assert_eq!(folds(&e), vec![(0, 2)]);
    assert_eq!(e.cursor.line, 0);
    // j steps over the hidden lines to the closing brace, k back.
    e.apply(Action::Move(Motion::Down));
    assert_eq!(e.cursor.line, 3);
    e.apply(Action::Move(Motion::Up));
    assert_eq!(e.cursor.line, 0);
    e.apply(Action::FoldToggle);
    assert!(folds(&e).is_empty());
    e.apply(Action::FoldToggle);
    assert_eq!(folds(&e), vec![(0, 2)]);
    e.apply(Action::FoldOpenAll);
    assert!(folds(&e).is_empty());
    e.apply(Action::FoldCloseAll);
    assert_eq!(folds(&e), vec![(0, 2), (4, 5)]);
    e.apply(Action::Move(Motion::FileEnd));
    assert_eq!(e.cursor.line, 6);
    assert_eq!(e.buffer.folds().visible_count(0, 6), 4);
}

#[test]
fn jumping_into_a_fold_opens_it() {
    let mut e = ed(FOLD_SRC);
    e.apply(Action::FoldCloseAll);
    e.apply(Action::Search("three".into()));
    assert_eq!(e.cursor, Position::new(5, 4));
    assert_eq!(folds(&e), vec![(0, 2)]);
}

#[test]
fn edits_keep_or_open_folds() {
    let mut e = ed(FOLD_SRC);
    e.apply(Action::FoldCloseAll);
    // A new line above moves the folds down.
    e.apply(Action::OpenLineAbove);
    e.apply(Action::SetMode(Mode::Normal));
    assert_eq!(folds(&e), vec![(1, 3), (5, 6)]);
    // Editing the header keeps its fold; deleting its brace opens it.
    e.cursor = Position::new(1, 3);
    e.apply(Action::DeleteForward);
    assert_eq!(text(&e).lines().nth(1), Some("fn () {"));
    assert_eq!(folds(&e), vec![(1, 3), (5, 6)]);
    e.cursor = Position::new(1, 6);
    e.apply(Action::DeleteForward);
    assert_eq!(folds(&e), vec![(5, 6)]);
    // Undo brings the brace back; the fold stays open.
    e.apply(Action::Undo);
    assert_eq!(folds(&e), vec![(5, 6)]);
}

#[test]
fn dd_on_a_fold_takes_the_block() {
    let mut e = ed(FOLD_SRC);
    e.apply(Action::FoldCloseAll);
    e.apply(Action::DeleteLine);
    assert_eq!(text(&e), "fn b() {\n    three();\n}");
    assert_eq!(folds(&e), vec![(0, 1)]);
    // A count counts folds as one line each.
    let mut e = ed(&format!("x\n{FOLD_SRC}"));
    e.apply(Action::FoldCloseAll);
    e.apply(rep(2, Action::YankLine));
    assert_eq!(
        e.register.unwrap().text,
        "x\nfn a() {\n    one();\n    two();\n}\n"
    );
}

#[test]
fn scrolling_counts_folded_rows() {
    let src: String = (0..30)
        .map(|i| format!("fn f{i}() {{\n    a();\n    b();\n}}\n"))
        .collect();
    let mut e = ed(&src);
    e.view_height = 10;
    e.apply(Action::FoldCloseAll);
    // Every function is 2 rows now; 10 rows show 5 functions.
    e.apply(rep(9, Action::Move(Motion::Down)));
    assert_eq!(e.cursor.line, 19);
    assert_eq!(e.scroll, 0);
    e.apply(Action::Move(Motion::Down));
    assert_eq!(e.cursor.line, 20);
    assert_eq!(e.scroll, 3);
}

#[test]
fn misspelling_navigation_and_fix() {
    use crate::highlight::Misspelling;
    let mut e = ed("// teh cat\n// a dgo\n");
    let m = |line, start_col, end_col| Misspelling {
        line,
        start_col,
        end_col,
    };
    e.misspellings
        .insert(e.doc_id, vec![m(0, 3, 6), m(1, 5, 8)]);
    e.apply(Action::NextMisspelling);
    assert_eq!(e.cursor, Position::new(0, 3));
    assert_eq!(
        e.misspelling_at_cursor(),
        Some((Position::new(0, 3), Position::new(0, 6), "teh".into()))
    );
    e.apply(Action::NextMisspelling);
    assert_eq!(e.cursor, Position::new(1, 5));
    e.apply(Action::NextMisspelling);
    assert_eq!(e.cursor, Position::new(0, 3));
    e.apply(Action::PrevMisspelling);
    assert_eq!(e.cursor, Position::new(1, 5));
    e.apply(Action::ReplaceText {
        start: Position::new(1, 5),
        end: Position::new(1, 8),
        text: "dog".into(),
    });
    assert_eq!(text(&e), "// teh cat\n// a dog");
    e.apply(Action::Undo);
    assert_eq!(text(&e), "// teh cat\n// a dgo");
}

#[test]
fn problem_detail_shows_full_text_of_cursor_line() {
    let mut ed = ed("fn a() {}\nfn b() {}\n");
    ed.buffer.set_path(Some(PathBuf::from("/ws/src/a.rs")));
    ed.apply(Action::ShowProblemDetail);
    assert_eq!(ed.message.as_ref().unwrap().text, "no problem on this line");
    let mut d = diag("/ws/src/a.rs", 1, 0, Severity::Error, "mismatched types");
    d.code = Some("E0308".into());
    d.detail = Some("error[E0308]: mismatched types\n --> src/a.rs:2:1".into());
    ed.diagnostics.push(d);
    ed.cursor = Position::new(1, 3);
    ed.apply(Action::ShowProblemDetail);
    let popup = ed.popup.as_ref().expect("detail popup");
    assert_eq!(popup.kind, PopupKind::Detail);
    assert_eq!(popup.title, "rustc E0308");
    assert_eq!(popup.lines.len(), 2);
    assert!(popup.focused);
}

#[test]
fn accepting_a_completion_replaces_the_word_and_imports() {
    use crate::completion::CompletionItem;
    let mut e = ed("fn f() {\n    s.tr\n}");
    e.apply(Action::Move(Motion::GotoLine(1)));
    e.apply(Action::Move(Motion::LineEnd));
    e.apply(Action::SetMode(Mode::Insert));
    e.cursor = Position::new(1, 8);
    let item = |label: &str, extra: Vec<crate::textedit::TextEdit>| CompletionItem {
        label: label.into(),
        kind: "method",
        detail: None,
        filter: label.into(),
        sort: label.into(),
        insert: label.into(),
        extra_edits: extra,
        resolve: None,
    };
    let import = crate::textedit::TextEdit {
        start: Position::new(0, 0),
        end: Position::new(0, 0),
        new_text: "use x::Trim;\n".into(),
    };
    let (start, word) = e.word_before_cursor();
    assert_eq!((start, word.as_str()), (Position::new(1, 6), "tr"));
    e.show_completions(
        start,
        vec![item("len", vec![]), item("trim", vec![import])],
        false,
    );
    // Prefix matches first.
    assert_eq!(
        e.completion
            .as_ref()
            .unwrap()
            .selected_item()
            .unwrap()
            .label,
        "trim"
    );
    e.apply(Action::InsertChar('i'));
    assert_eq!(e.completion.as_ref().unwrap().shown.len(), 1);
    e.apply(Action::CompletionAccept);
    assert_eq!(text(&e), "use x::Trim;\nfn f() {\n    s.trim\n}");
    assert_eq!(e.cursor, Position::new(2, 10));
    assert!(e.completion.is_none());
    // Typing on past the word (a space) closes a list.
    e.show_completions(Position::new(2, 6), vec![item("trim", vec![])], false);
    assert!(e.completion.is_some());
    e.apply(Action::InsertChar(' '));
    assert!(e.completion.is_none());
}

#[test]
fn brackets_pair_up_and_step_over() {
    let mut e = ed("");
    e.apply(Action::SetMode(Mode::Insert));
    typ(&mut e, "fn f(a");
    assert_eq!(text(&e), "fn f(a)");
    // Typing the closer steps over the inserted one.
    typ(&mut e, ") {");
    assert_eq!(text(&e), "fn f(a) {}");
    typ(&mut e, "\n");
    assert_eq!(text(&e), "fn f(a) {\n    \n}");
    assert_eq!(e.cursor, Position::new(1, 4));
    // Backspace in an empty pair takes both.
    typ(&mut e, "g(");
    assert_eq!(text(&e), "fn f(a) {\n    g()\n}");
    e.apply(Action::DeleteBackward);
    assert_eq!(text(&e), "fn f(a) {\n    g\n}");
    // No pair in front of existing code.
    e.cursor = Position::new(1, 4);
    typ(&mut e, "(");
    assert_eq!(text(&e), "fn f(a) {\n    (g\n}");
}

#[test]
fn paste_text_goes_in_as_is() {
    let mut e = ed("fn f() {\n    x\n}");
    e.cursor = Position::new(1, 4);
    e.apply(Action::SetMode(Mode::Insert));
    e.apply(Action::PasteText(
        "let a = 1;\r\n    let b = (2;\r\n".into(),
    ));
    // No auto-indent, no auto-pairs, CRLF made LF; cursor after the text.
    assert_eq!(text(&e), "fn f() {\n    let a = 1;\n    let b = (2;\nx\n}");
    assert_eq!(e.cursor, Position::new(3, 0));
    // In normal mode the cursor lands on the last pasted char; one undo.
    let mut e = ed("ab");
    e.apply(Action::PasteText("XY".into()));
    assert_eq!(text(&e), "XYab");
    assert_eq!(e.cursor, Position::new(0, 1));
    e.apply(Action::Undo);
    assert_eq!(text(&e), "ab");
}
