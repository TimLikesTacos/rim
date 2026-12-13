#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Normal,
    Insert,
    /// Charwise visual selection (`v`).
    Visual,
    /// Typing an ex-style command after `:`.
    Command,
    /// Linewise visual selection (`V`).
    VisualLine,
    /// Typing a search pattern after `/`.
    Search,
    /// Keyboard focus is in the file tree sidebar.
    Tree,
    /// Typing a fuzzy file search in the sidebar.
    Find,
    /// Keyboard focus is in the problems panel.
    Problems,
    /// Keys go to the terminal panel's program.
    Terminal,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Mode::Normal => "NORMAL",
            Mode::Insert => "INSERT",
            Mode::Visual => "VISUAL",
            Mode::Command => "COMMAND",
            Mode::VisualLine => "V-LINE",
            Mode::Search => "SEARCH",
            Mode::Tree => "TREE",
            Mode::Find => "FIND",
            Mode::Problems => "PROBLEMS",
            Mode::Terminal => "TERMINAL",
        }
    }

    /// Modes that type into the bottom line (`:` or `/`).
    pub fn is_prompt(self) -> bool {
        matches!(self, Mode::Command | Mode::Search)
    }

    /// The prompt character shown before `Editor::command_line`.
    pub fn prompt_char(self) -> char {
        if self == Mode::Search { '/' } else { ':' }
    }

    /// `Visual` or `VisualLine`.
    pub fn is_visual(self) -> bool {
        matches!(self, Mode::Visual | Mode::VisualLine)
    }
}
