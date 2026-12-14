//! `Space d` / `K` in the problems panel: a problem's full text (rustc's
//! rendered error with its code snippet, notes and help; a failing test's
//! output) in a big scrollable box.

use super::{Editor, Popup, PopupKind};
use crate::diagnostic::Diagnostic;
use crate::mode::Mode;

impl Editor {
    pub(super) fn show_problem_detail(&mut self) {
        let chosen: Vec<&Diagnostic> = if self.mode == Mode::Problems {
            if self.locations.is_some() {
                return self.error("no details for search results");
            }
            self.problems_list()
                .get(self.problems.selected)
                .copied()
                .into_iter()
                .collect()
        } else {
            // Everything on the cursor line, most important first.
            let line = self.cursor.line;
            self.problems_list()
                .into_iter()
                .filter(|d| Some(d.path.as_path()) == self.buffer.path() && d.start.line == line)
                .collect()
        };
        let Some(first) = chosen.first() else {
            return self.error("no problem on this line");
        };
        let title = match &first.code {
            Some(code) => format!("{} {code}", first.source.label()),
            None => first.source.label().to_string(),
        };
        let text = chosen
            .iter()
            .map(|d| d.detail.clone().unwrap_or_else(|| d.message.clone()))
            .collect::<Vec<_>>()
            .join("\n\n");
        self.popup = Some(Popup {
            title,
            lines: text.lines().map(String::from).collect(),
            kind: PopupKind::Detail,
            focused: true,
            ..Popup::default()
        });
    }
}
