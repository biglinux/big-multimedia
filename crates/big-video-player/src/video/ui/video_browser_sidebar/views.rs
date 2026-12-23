//! Store, fuzzy/kind filter, and list/grid/queue view factories.
//!
//! The implementation is split by view kind so row factories, async thumbnail
//! workers, and store/filter plumbing stay reviewable.

mod grid_view;
mod list_view;
mod model;
mod queue_view;
pub(super) mod rows;

pub(super) use grid_view::build_grid_view;
pub(super) use list_view::build_list_view;
pub(super) use model::{build_store, shown_counts};
pub(super) use queue_view::build_queue_view;

use adw::prelude::*;

use super::{BrowserState, SidebarMode};
use crate::media::playlist::{self, EntryKind, PlaylistEntry};

/// Paint again the marks of the video at `index`, when `view` has it bound:
/// put back in the model instead, its row would lose the focus and the list
/// its place.
pub(super) fn repaint_row(state: &BrowserState, view: &gtk::Widget, index: usize) {
    let Some(path) = state.item_at(index) else {
        return;
    };
    let Some(row) = big_gtk_kit::widget_tree::children(view)
        .filter_map(|cell| cell.first_child().and_downcast::<gtk::Box>())
        .find(|row| rows::row_index(&row.widget_name()) == Some(index))
    else {
        return;
    };
    let entry = PlaylistEntry {
        display_name: playlist::display_name(&path),
        path,
        kind: EntryKind::Video,
        index,
    };
    match state.mode.get() {
        SidebarMode::Playlist => queue_view::repaint(state, &row, &entry),
        SidebarMode::Files if state.is_grid_view() => grid_view::repaint(state, row, &entry),
        SidebarMode::Files => list_view::repaint(state, &row, &entry),
    }
}
