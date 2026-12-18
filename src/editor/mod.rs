//! The editor engine: text storage, editing operations, selection and undo.
//!
//! The UI layer only talks to [`Document`]. Every text mutation goes through
//! the document so undo, dirty tracking and hit-testing stay coherent.
//!
//! # Module map
//!
//! | Module | Responsibility |
//! |---|---|
//! | [`document`] | Document state, editing commands, cursor movement, undo/redo and file I/O. |
//! | [`position`] | [`Position`] plus conversions to byte offsets, UTF-16 positions and display columns. |
//! | [`selection`] | [`Selection`] (anchor/head) and [`Motion`] cursor-movement vocabulary. |
//! | [`line_ending`] | [`LineEnding`] detection, serialization and newline normalisation. |
//! | [`buffer`] | Flat UTF-8 text buffer with a cached line index. |
//! | [`search`] | Literal in-document find/replace. |
//!
//! Coordinate conversions live in [`position`] and are re-exported through
//! [`Document`] where a document is needed (`position_to_byte`,
//! `byte_to_position`, `to_utf16_position`, `from_utf16_position`,
//! `display_column`, `position_from_display_column`). UI code should delegate
//! to those instead of keeping private copies.

pub mod buffer;
pub mod document;
pub mod line_ending;
pub mod position;
pub mod search;
pub mod selection;

pub use document::{Document, DocumentError};
pub use line_ending::LineEnding;
pub use position::{Position, Utf16Position};
pub use search::LiteralMatch;
pub use selection::{Motion, Selection};
