//! rim-core: editor state and the shared types every other crate speaks.
//!
//! No terminal, no cargo, no I/O beyond reading/writing files.

pub mod action;
pub mod buffer;
pub mod config;
pub mod diagnostic;
pub mod editor;
pub mod fold;
pub mod highlight;
pub mod layout;
pub mod location;
pub mod mode;
pub mod substitute;
pub mod terminal;
pub mod textedit;
pub mod tree;

pub use action::{Action, Motion};
pub use buffer::{Buffer, Position};
pub use config::Config;
pub use diagnostic::{Diagnostic, DiagnosticSource, Severity, TestSummary};
pub use editor::{
    Editor, Message, MessageKind, Popup, PopupKind, ProblemsPanel, Register, ViewInfo,
};
pub use fold::{Fold, Folds};
pub use highlight::{HighlightKind, HighlightSpan, Misspelling};
pub use layout::{Area, Direction, Layout, SplitDir};
pub use location::{Location, LocationList};
pub use mode::Mode;
pub use terminal::{TermCell, TermColor, TermScreen, TerminalKind, TerminalPanel};
pub use textedit::{FileEdit, TextEdit};
pub use tree::{FileTree, FindMatch, Finder, TreeEntry};
