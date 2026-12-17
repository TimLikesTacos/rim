//! The cheat sheet (`Space ?`, `:keys [filter]`): every key and command.
//!
//! The keymap is code, so this list is kept by hand next to it. When you
//! add or change a key in `keymap.rs` or a command in `commands.rs`, update
//! it here too. The leader section comes straight from `LEADER_KEYS`.

use rim_core::{Popup, PopupKind};

use crate::keymap::LEADER_KEYS;

/// (section, [(keys, what they do)]).
const SECTIONS: &[(&str, &[(&str, &str)])] = &[
    (
        "Normal: move",
        &[
            ("h j k l  arrows", "left, down, up, right"),
            ("w b e", "next word, previous word, end of word"),
            ("0 ^ $", "line start, first non-blank, line end"),
            ("gg G  {n}G", "first line, last line, line n"),
            ("Ctrl-d Ctrl-u", "page down, page up"),
            ("/  n N", "search this file, next / previous match"),
            ("]d [d", "next / previous diagnostic in this file"),
            ("]e [e", "next / previous error or failing test, any file"),
            ("]q [q", "next / previous search result or reference"),
            ("gd", "go to definition (Ctrl-o comes back)"),
            ("gr", "find references"),
            ("K", "docs for the symbol (K again to scroll them)"),
            ("Ctrl-o  Tab", "jump back, jump forward"),
            ("{count}", "repeat: 3j, 2dd, 5x, 3rx"),
            ("g z ] [ (pause)", "list the keys that can follow"),
        ],
    ),
    (
        "Normal: edit",
        &[
            (
                "i a I A",
                "insert before cursor, after, at line start, at line end",
            ),
            ("o O", "open a line below, above"),
            ("x", "delete the char"),
            ("r{char}", "replace the char"),
            ("s S", "change the char, the line"),
            ("d{motion} dd D", "delete: motion, line, to line end"),
            ("c{motion} cc C", "change: motion, line, to line end"),
            ("y{motion} yy Y", "copy: motion, line"),
            ("p P", "paste after, before"),
            ("u Ctrl-r", "undo, redo"),
            ("v V", "visual mode, visual line mode"),
        ],
    ),
    (
        "Folds",
        &[
            ("za", "fold / unfold the { } block at the cursor"),
            ("zc zo", "fold the block, unfold it"),
            ("zM zR", "fold every block, unfold everything"),
            ("click ⋯", "unfold (j k step over a fold; dd deletes it)"),
        ],
    ),
    (
        "Spelling (comments, Markdown)",
        &[
            ("]s [s", "next / previous misspelled word"),
            ("z=", "suggestions; a digit picks one"),
            ("zg", "add the word to ~/.config/rim/words.txt"),
        ],
    ),
    (
        "Notes on lines (kept in .rim/notes.md)",
        &[
            (
                "Space n",
                "write / edit the note on this line (empty removes)",
            ),
            ("]n [n", "next / previous note in this file"),
        ],
    ),
    (
        "Visual",
        &[
            ("d x", "delete the selection"),
            ("y", "copy the selection"),
            ("c s", "change the selection"),
            (":", "command on the selected lines (e.g. :s/a/b/g)"),
            ("Esc", "back to normal"),
        ],
    ),
    (
        "Insert",
        &[
            ("Esc", "back to normal (first closes the suggestions)"),
            ("Tab", "accept the suggestion, else insert 4 spaces"),
            ("Ctrl-n Ctrl-p  Up Down", "move in the suggestions"),
            (
                "( [ {",
                "closer added; typing it steps over, Backspace takes both",
            ),
            ("arrows Home End", "move"),
        ],
    ),
    (
        "Files, splits and panels",
        &[
            ("Ctrl-p", "find a file (fuzzy)"),
            ("Ctrl-b", "file tree: open, focus, close"),
            ("Ctrl-e", "problems panel: open, focus, close"),
            ("Ctrl-^ Ctrl-6", "the other file (alternate)"),
            ("Ctrl-arrows", "move between splits, tree and panel"),
            (
                "mouse",
                "click to place cursor or open, drag selects, wheel scrolls",
            ),
        ],
    ),
    (
        "Terminal panel (bottom)",
        &[
            ("Alt-h", "shell: open, focus, hide (it keeps running)"),
            ("Alt-c", "Claude: open, focus, hide (it keeps running)"),
            ("Ctrl-↑  Ctrl-↓", "back to the text, into the panel"),
            ("Alt-↑ Alt-↓", "taller, shorter"),
            ("wheel", "scroll back through its output"),
            ("other keys", "go to the program (Esc included)"),
        ],
    ),
    (
        "File tree",
        &[
            ("j k  gg G", "move"),
            ("l Enter", "open the file, expand the folder"),
            ("h", "collapse"),
            ("/", "find a file (fuzzy)"),
            ("a", "new file (end with / for a folder)"),
            ("r", "rename / move"),
            ("c", "copy"),
            ("d", "delete (to the trash)"),
            ("R", "refresh"),
            ("q", "close the tree"),
            ("Esc Ctrl-l", "back to the text"),
        ],
    ),
    (
        "Problems / results panel",
        &[
            ("j k  gg G", "move"),
            ("Enter l", "jump there"),
            ("K", "the full error / test output"),
            ("Esc", "close the results list, then back to the text"),
            ("q", "close the results list, then the panel"),
        ],
    ),
    (
        "Fuzzy file finder",
        &[
            ("type", "filter"),
            ("Up Down Ctrl-n Ctrl-p", "move"),
            ("Enter", "open"),
            ("Esc", "cancel"),
        ],
    ),
    (
        "Docs popup (after K K)",
        &[
            ("j k", "scroll a line"),
            ("Ctrl-d Ctrl-u", "scroll half a page"),
            ("g G", "top, bottom"),
            ("Esc q K", "close"),
        ],
    ),
];

/// `:` commands: (usage, what it does).
const COMMANDS: &[(&str, &str)] = &[
    (":w [file]", "save (formats .rs files with rustfmt)"),
    (":wa", "save all"),
    (":q  :q!", "close the split / quit; ! discards changes"),
    (":wq  :x", "save and quit"),
    (":qa  :qa!  :wqa", "quit everything"),
    (":e <file>", "open a file"),
    (":inlays", "show / hide inferred types (Space i)"),
    (":new <path>", "create a file (or folder, ending in /)"),
    (":mv <from> <to>  :cp", "move / copy a file or folder"),
    (":rm <path>", "move a file or folder to the trash"),
    (":{n}", "go to line n"),
    (":/text", "search this file"),
    (
        ":[range]s/old/new/[gi]",
        "replace (regex); range % . $ n,m; g all, i ignore case",
    ),
    (":search <text>", "search the project"),
    (":fmt", "format with rustfmt"),
    (":check  :clippy  :test", "run cargo check, clippy, tests"),
    (":watch", "re-run check, clippy and tests on every change"),
    (
        ":problems  :tree",
        "toggle the problems panel, the file tree",
    ),
    (
        ":split  :vsplit  :close",
        "split stacked, side by side; close the split",
    ),
    (":hover", "docs for the symbol (K)"),
    (":rename [name]", "rename the symbol"),
    (
        ":def  :refs  :actions",
        "definition, references, code actions",
    ),
    (
        ":terminal  :claude",
        "the terminal panel: shell, Claude (Alt-h, Alt-c)",
    ),
    (":spell", "spell checking on / off"),
    (
        ":spell fix  :spell add [w]",
        "suggestions (z=), accept a word (zg)",
    ),
    (":keys [word]", "this cheat sheet, filtered by word"),
    (":todo <text>", "queue a rim dev task in rim's TODO.md"),
    (
        ":note [text]  :notes",
        "note this line (no text: remove); list all notes",
    ),
];

/// The cheat sheet as a focused, scrollable popup, keeping only the
/// entries (or whole sections, by title) that match `filter`. None if
/// nothing matches.
pub fn cheat_sheet(filter: Option<&str>) -> Option<Popup> {
    let filter = filter.map(str::to_lowercase).filter(|f| !f.is_empty());
    let leader: Vec<(String, String)> = LEADER_KEYS
        .iter()
        .map(|(k, what)| (format!("Space {k}"), what.to_string()))
        .collect();
    let owned = |items: &[(&str, &str)]| -> Vec<(String, String)> {
        items
            .iter()
            .map(|(k, d)| (k.to_string(), d.to_string()))
            .collect()
    };
    let mut sections: Vec<(&str, Vec<(String, String)>)> = SECTIONS
        .iter()
        .map(|(title, items)| (*title, owned(items)))
        .collect();
    sections.insert(2, ("Space (leader)", leader));
    sections.push((": commands", owned(COMMANDS)));

    let width = sections
        .iter()
        .flat_map(|(_, items)| items)
        .map(|(k, _)| k.chars().count())
        .max()
        .unwrap_or(0);
    let mut lines = Vec::new();
    for (title, items) in &sections {
        let matches = |s: &str| filter.as_ref().is_none_or(|f| s.to_lowercase().contains(f));
        let whole = matches(title);
        let shown: Vec<_> = items
            .iter()
            .filter(|(k, d)| whole || matches(k) || matches(d))
            .collect();
        if shown.is_empty() {
            continue;
        }
        if !lines.is_empty() {
            lines.push(String::new());
        }
        lines.push(format!("## {title}"));
        lines.extend(shown.iter().map(|(k, d)| format!("{k:<width$}  {d}")));
    }
    if lines.is_empty() {
        return None;
    }
    Some(Popup {
        title: match &filter {
            Some(f) => format!("keys: {f}"),
            None => "keys (j/k scroll, q close)".into(),
        },
        lines,
        kind: PopupKind::Hover,
        focused: true,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_sheet_has_every_section_and_leader_key() {
        let p = cheat_sheet(None).unwrap();
        assert!(p.focused);
        for (title, _) in SECTIONS {
            assert!(p.lines.contains(&format!("## {title}")), "{title}");
        }
        for (k, _) in LEADER_KEYS {
            assert!(
                p.lines
                    .iter()
                    .any(|l| l.starts_with(&format!("Space {k} "))),
                "Space {k}"
            );
        }
    }

    #[test]
    fn filter_keeps_matching_entries_and_their_headings() {
        let p = cheat_sheet(Some("Definition")).unwrap();
        assert_eq!(p.title, "keys: definition");
        let text = p.lines.join("\n");
        assert!(text.contains("## Normal: move") && text.contains("gd"));
        assert!(text.contains(":def"));
        assert!(!text.contains("## Insert"));
        // A section title selects the whole section.
        let tree = cheat_sheet(Some("file tree")).unwrap();
        assert!(tree.lines.iter().any(|l| l.contains("collapse")));
        assert!(cheat_sheet(Some("zzzz")).is_none());
    }
}
