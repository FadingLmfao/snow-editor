//! Command palette, quick-open file finder, symbol jump and task picker.
//!
//! The palette is split along its natural boundaries:
//!
//! * [`state`]: palette mode, state, cache key and entry refresh logic.
//! * [`entries`]: `PaletteEntry`, the pure entry builders (commands, files,
//!   symbols, tasks) and the fuzzy-highlight layout helper.
//! * [`view`]: the overlay UI and keyboard navigation.
//! * [`tests`]: mode/entry/highlight tests.
//!
//! Modal dialogs live in [`crate::app::dialogs`]; `Dialog` and `PathPurpose` are
//! re-exported here because sibling UI modules import them from `super::palette`.

mod entries;
mod state;
mod view;

#[cfg(test)]
mod tests;

pub(super) use crate::app::dialogs::{Dialog, PathPurpose};
pub(super) use state::{PaletteMode, PaletteState};
