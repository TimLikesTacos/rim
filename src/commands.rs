//! `:` commands. Short, obvious names. Unknown commands are an error, never silent.

use std::path::PathBuf;

use rim_core::Action;

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Edit(Action),
    /// Run `cargo check` now.
    Check,
    /// Run `cargo clippy` now.
    Clippy,
    /// Run `cargo test` now.
    Test,
    /// Toggle watch mode: re-run check, clippy and tests on every change.
    Watch,
    /// Show rust-analyzer's docs for the symbol under the cursor.
    Hover,
    /// Rename the symbol under the cursor (`None`: ask for the new name).
    Rename(Option<String>),
    /// Go to the definition of the symbol under the cursor (`gd`).
    Definition,
    /// List the references to the symbol under the cursor (`gr`).
    References,
    /// Show the code actions at the cursor (Space a).
    CodeActions,
    /// Queue a rim dev note in rim's TODO.md (`None`: show the count).
    Todo(Option<String>),
    /// Format the current file with rustfmt (without saving).
    Fmt,
    /// Search the project for literal text (smart-case).
    Search(String),
    /// The cheat sheet of keys and commands, optionally filtered.
    Keys(Option<String>),
    /// Spell checking (`:spell`, `:spell fix`, `:spell add [word]`).
    Spell(SpellCommand),
    /// Show / focus / hide the terminal panel with this session
    /// (`:terminal`, `:claude`; Alt-h, Alt-c).
    Terminal(rim_core::TerminalKind),
}

#[derive(Debug, PartialEq, Eq)]
pub enum SpellCommand {
    /// Turn spell checking on / off.
    Toggle,
    /// Suggestions for the misspelled word under the cursor (`z=`).
    Suggest,
    /// Accept a word (`None`: the one under the cursor) from now on (`zg`).
    Add(Option<String>),
}

pub fn parse(input: &str) -> Result<Vec<Command>, String> {
    use Command::Edit;
    let input = input.trim();
    // `:/text`: search this file, like `/`.
    if let Some(pattern) = input.strip_prefix('/') {
        return Ok(vec![Edit(Action::Search(pattern.to_string()))]);
    }
    // `:[range]s/old/new/[flags]`, sed style.
    if let Some(sub) = rim_core::substitute::parse(input) {
        return Ok(vec![Edit(Action::Substitute(sub?))]);
    }
    let (name, arg) = match input.split_once(char::is_whitespace) {
        Some((n, a)) => (n, Some(a.trim())),
        None => (input, None),
    };
    let save = || match arg {
        Some(p) => Edit(Action::SaveAs(PathBuf::from(p))),
        None => Edit(Action::Save),
    };
    Ok(match name {
        "" => vec![],
        "w" | "write" => vec![save()],
        "q" | "quit" => vec![Edit(Action::Quit { force: false })],
        "q!" | "quit!" => vec![Edit(Action::Quit { force: true })],
        "wq" | "x" => vec![save(), Edit(Action::Quit { force: false })],
        "wa" => vec![Edit(Action::SaveAll)],
        "qa" => vec![Edit(Action::QuitAll { force: false })],
        "qa!" => vec![Edit(Action::QuitAll { force: true })],
        "wqa" | "xa" => vec![
            Edit(Action::SaveAll),
            Edit(Action::QuitAll { force: false }),
        ],
        "split" | "sp" => vec![Edit(Action::Split(rim_core::SplitDir::Horizontal))],
        "vsplit" | "vs" => vec![Edit(Action::Split(rim_core::SplitDir::Vertical))],
        "close" => vec![Edit(Action::CloseView)],
        "e" | "edit" => match arg {
            Some(p) => vec![Edit(Action::OpenFile(PathBuf::from(p)))],
            None => return Err("usage: :e <file>".into()),
        },
        "tree" => vec![Edit(Action::ToggleTree)],
        "todo" => vec![Command::Todo(
            arg.filter(|a| !a.is_empty()).map(String::from),
        )],
        "check" => vec![Command::Check],
        "clippy" => vec![Command::Clippy],
        "test" => vec![Command::Test],
        "watch" => vec![Command::Watch],
        "hover" => vec![Command::Hover],
        "rename" => vec![Command::Rename(
            arg.filter(|a| !a.is_empty()).map(String::from),
        )],
        "problems" => vec![Edit(Action::ToggleProblems)],
        "fmt" => vec![Command::Fmt],
        "keys" | "help" => vec![Command::Keys(
            arg.filter(|a| !a.is_empty()).map(String::from),
        )],
        "search" => match arg.filter(|a| !a.is_empty()) {
            Some(q) => vec![Command::Search(q.to_string())],
            None => return Err("usage: :search <text>".into()),
        },
        "definition" | "def" => vec![Command::Definition],
        "references" | "refs" => vec![Command::References],
        "actions" => vec![Command::CodeActions],
        "terminal" | "term" => vec![Command::Terminal(rim_core::TerminalKind::Shell)],
        "claude" => vec![Command::Terminal(rim_core::TerminalKind::Claude)],
        "spell" => {
            let (sub, word) = match arg.and_then(|a| a.split_once(char::is_whitespace)) {
                Some((s, w)) => (Some(s), Some(w.trim()).filter(|w| !w.is_empty())),
                None => (arg.filter(|a| !a.is_empty()), None),
            };
            vec![Command::Spell(match (sub, word) {
                (None, _) => SpellCommand::Toggle,
                (Some("fix"), None) => SpellCommand::Suggest,
                (Some("add"), w) => SpellCommand::Add(w.map(String::from)),
                _ => return Err("usage: :spell, :spell fix, :spell add [word]".into()),
            })]
        }
        // `:42`: go to line 42.
        n if n.parse::<usize>().is_ok() && arg.is_none() => {
            let n: usize = n.parse().unwrap_or(1);
            vec![Edit(Action::Move(rim_core::Motion::GotoLine(
                n.saturating_sub(1),
            )))]
        }
        other => return Err(format!("unknown command: {other}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses() {
        assert_eq!(parse("w").unwrap(), vec![Command::Edit(Action::Save)]);
        assert_eq!(parse(" wq ").unwrap().len(), 2);
        assert_eq!(
            parse("w foo.rs").unwrap(),
            vec![Command::Edit(Action::SaveAs("foo.rs".into()))]
        );
        assert!(parse("nope").is_err());
        assert_eq!(parse("fmt").unwrap(), vec![Command::Fmt]);
        assert_eq!(
            parse("search  foo bar ").unwrap(),
            vec![Command::Search("foo bar".into())]
        );
        assert!(parse("search").is_err());
        assert_eq!(
            parse("12").unwrap(),
            vec![Command::Edit(Action::Move(rim_core::Motion::GotoLine(11)))]
        );
        assert_eq!(parse("refs").unwrap(), vec![Command::References]);
        assert_eq!(
            parse("/foo bar").unwrap(),
            vec![Command::Edit(Action::Search("foo bar".into()))]
        );
        assert!(matches!(
            parse("%s/a/b/g").unwrap()[..],
            [Command::Edit(Action::Substitute(_))]
        ));
        assert!(parse("s/a/b/z").is_err());
        assert_eq!(
            parse("spell").unwrap(),
            vec![Command::Spell(SpellCommand::Toggle)]
        );
        assert_eq!(
            parse("spell add  tokio ").unwrap(),
            vec![Command::Spell(SpellCommand::Add(Some("tokio".into())))]
        );
        assert_eq!(
            parse("spell add").unwrap(),
            vec![Command::Spell(SpellCommand::Add(None))]
        );
        assert!(parse("spell nope").is_err());
        // Commands starting with `s` are still commands.
        assert_eq!(
            parse("sp").unwrap(),
            vec![Command::Edit(Action::Split(rim_core::SplitDir::Horizontal))]
        );
    }
}
