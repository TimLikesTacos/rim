//! Applying `:s/old/new/` (see [`crate::substitute`] for the syntax).

use regex::RegexBuilder;

use super::Editor;
use crate::buffer::Position;
use crate::substitute::{LineRef, Substitute};

impl Editor {
    pub(super) fn substitute(&mut self, s: &Substitute) {
        let last = self.buffer.line_count().saturating_sub(1);
        let resolve = |r: LineRef| match r {
            LineRef::Current => Ok(self.cursor.line),
            LineRef::Last => Ok(last),
            LineRef::Number(n) if n <= last => Ok(n),
            LineRef::Number(n) => Err(format!(
                "line {} is past the end ({} lines)",
                n + 1,
                last + 1
            )),
        };
        let (a, b) = match (resolve(s.start), resolve(s.end)) {
            (Ok(a), Ok(b)) => (a.min(b), a.max(b)),
            (Err(e), _) | (_, Err(e)) => return self.error(e),
        };
        let re = match RegexBuilder::new(&s.pattern)
            .case_insensitive(s.ignore_case)
            .build()
        {
            Ok(re) => re,
            Err(e) => {
                let first = e
                    .to_string()
                    .lines()
                    .last()
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                return self.error(format!("bad pattern: {first}"));
            }
        };
        let (mut count, mut lines, mut first_changed) = (0, 0, None);
        // Bottom-up, so a replacement containing newlines doesn't shift the
        // lines still to do.
        for line in (a..=b).rev() {
            let text = self.buffer.line_string(line);
            let n = if s.global {
                re.find_iter(&text).count()
            } else {
                usize::from(re.is_match(&text))
            };
            if n == 0 {
                continue;
            }
            let new = if s.global {
                re.replace_all(&text, s.replacement.as_str())
            } else {
                re.replace(&text, s.replacement.as_str())
            };
            if new != text {
                let end = Position::new(line, text.chars().count());
                self.buffer.delete(Position::new(line, 0), end);
                self.buffer.insert(Position::new(line, 0), &new);
            }
            count += n;
            lines += 1;
            first_changed = Some(line);
        }
        let Some(line) = first_changed else {
            return self.error(format!("pattern not found: {}", s.pattern));
        };
        // Like vim: the cursor goes to the (first) substituted line.
        let col = self
            .buffer
            .line_string(line)
            .chars()
            .take_while(|c| c.is_whitespace())
            .count();
        self.cursor = Position::new(line, col);
        self.desired_col = col;
        self.clamp_cursor();
        self.info(format!("{count} substitution(s) on {lines} line(s)"));
    }
}

#[cfg(test)]
mod tests {
    use crate::substitute::parse;
    use crate::{Action, Buffer, Config, Editor, Mode, Motion, Position};

    fn ed(text: &str) -> Editor {
        Editor::new(Buffer::from_text(text), Config::default())
    }

    fn sub(e: &mut Editor, cmd: &str) {
        let s = parse(cmd).unwrap().unwrap();
        e.apply(Action::Substitute(s));
    }

    fn text(e: &Editor) -> String {
        e.buffer.text().to_string()
    }

    #[test]
    fn current_line_first_match_then_global_all_lines() {
        let mut e = ed("a a\na a\na a");
        e.apply(Action::Move(Motion::Down));
        sub(&mut e, "s/a/b/");
        assert_eq!(text(&e), "a a\nb a\na a");
        sub(&mut e, "%s/a/c/g");
        assert_eq!(text(&e), "c c\nb c\nc c");
        assert_eq!(
            e.message.as_ref().unwrap().text,
            "5 substitution(s) on 3 line(s)"
        );
        assert_eq!(e.cursor, Position::new(0, 0));
        // One undo step per substitution.
        e.apply(Action::Undo);
        assert_eq!(text(&e), "a a\nb a\na a");
    }

    #[test]
    fn ranges_groups_case_and_newlines() {
        let mut e = ed("fn foo()\nfn Bar()\nfn baz()");
        sub(&mut e, r"2,$s/fn (\w+)/let \1 = &/i");
        assert_eq!(text(&e), "fn foo()\nlet Bar = fn Bar()\nlet baz = fn baz()");
        let mut e = ed("a,b\nc");
        sub(&mut e, r"1s/,/\n/");
        assert_eq!(text(&e), "a\nb\nc");
    }

    #[test]
    fn errors_change_nothing() {
        let mut e = ed("abc");
        for (cmd, msg) in [
            ("s/zzz/y/", "pattern not found: zzz"),
            ("5s/a/b/", "line 5 is past the end (1 lines)"),
        ] {
            sub(&mut e, cmd);
            assert_eq!(e.message.as_ref().unwrap().text, msg);
        }
        sub(&mut e, "s/(/x/");
        assert!(e.message.as_ref().unwrap().text.starts_with("bad pattern"));
        assert_eq!(text(&e), "abc");
        assert!(!e.buffer.is_dirty());
    }

    #[test]
    fn colon_in_visual_mode_prefills_the_line_range() {
        let mut e = ed("a\nb\nc\nd");
        e.apply(Action::Move(Motion::Down));
        e.apply(Action::SetMode(Mode::VisualLine));
        e.apply(Action::Move(Motion::Down));
        e.apply(Action::Move(Motion::Down));
        e.apply(Action::VisualCommandLine);
        assert_eq!(e.mode, Mode::Command);
        assert_eq!(e.command_line, "2,4");
    }
}
