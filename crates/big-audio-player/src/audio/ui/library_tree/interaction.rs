//! Which songs an action on the rows of the library is for.

use std::collections::HashMap;

use big_media_data::db::models::Track;

use crate::audio::browser_node::{BrowserNode, BrowserNodeKind};

/// A row of the tree, from which the window finds its songs. By default, all of
/// them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LibraryTreeSelection {
    /// What the row groups by.
    pub kind: BrowserNodeKind,
    /// DB filter value.
    pub key: String,
    /// The parent filters of a nested group, or what marks an album of several
    /// artists.
    pub secondary: String,
}

/// The rows an action asked at `position` is for: every selected one when that
/// row is among them, else that row alone.
pub(super) fn acted_on(position: u32, selected: Vec<u32>) -> Vec<u32> {
    if selected.contains(&position) {
        selected
    } else {
        vec![position]
    }
}

pub(super) fn selected_leaf_drag_paths<'a>(
    selected_browser_nodes: impl IntoIterator<Item = &'a BrowserNode>,
    registered_leaf_tracks: &HashMap<String, Track>,
) -> Vec<String> {
    selected_browser_nodes
        .into_iter()
        .filter_map(|node| {
            let file_path = node.key();
            (node.kind() == BrowserNodeKind::File
                && registered_leaf_tracks.contains_key(&file_path))
            .then_some(file_path)
        })
        .collect()
}

/// `None` for a letter divider, which stands for no track.
pub(super) fn library_tree_selection(node: &BrowserNode) -> Option<LibraryTreeSelection> {
    (node.kind() != BrowserNodeKind::Divider).then(|| LibraryTreeSelection {
        kind: node.kind(),
        key: node.key(),
        secondary: node.secondary(),
    })
}

/// The tracks of `nodes` when every one is a song, for the actions only songs
/// have.
pub(super) fn chosen_songs(
    nodes: &[LibraryTreeSelection],
    registered_leaf_tracks: &HashMap<String, Track>,
) -> Option<Vec<Track>> {
    nodes
        .iter()
        .map(|node| {
            (node.kind == BrowserNodeKind::File)
                .then(|| registered_leaf_tracks.get(&node.key).cloned())
                .flatten()
        })
        .collect()
}
