//! Lists of places in files: project search results, LSP references.
//!
//! Shared contract between features: producers build a [`LocationList`] and
//! apply `Action::ShowLocations`; the UI shows the active list (in the
//! bottom panel, in place of problems) and lets you step through it.

use std::path::PathBuf;

use crate::buffer::Position;

/// One place in a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    /// Absolute path.
    pub path: PathBuf,
    /// Zero-based, char column.
    pub pos: Position,
    /// The line's text (trimmed), shown next to the location.
    pub text: String,
}

/// A titled list of locations, e.g. "references to `parse`" or "search: foo".
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LocationList {
    pub title: String,
    pub items: Vec<Location>,
    /// Index into `items` of the current entry.
    pub selected: usize,
}
