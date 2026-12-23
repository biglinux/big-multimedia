//! Model/store contracts for the audio library tree.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use big_item_view::ItemView;
use gtk::prelude::*;
use gtk::{gio, glib};

use crate::audio::browser_node::{BrowserNode, BrowserNodeKind};
use crate::db::models::Track;

/// Threshold above which a group level gets A/B/C… letter dividers.
pub(super) const DIVIDER_THRESHOLD: usize = 10;

/// Pure (non-GTK) library-tree payload pushed by the shell via `SetLibraryTree`.
/// Built on a worker thread from the group+preload query, then converted to
/// `BrowserNode` stores on the main thread.
#[derive(Debug, Clone, Default)]
pub struct LibraryTreeSnapshot {
    /// Top-level nodes (All Tracks, Various Artists, then groups), in order.
    pub level0: Vec<LibraryTreeNode>,
}

/// One node in the preloaded tree. Carries its already-resolved children so the
/// `TreeListModel` create-func never queries on expand.
#[derive(Debug, Clone)]
pub struct LibraryTreeNode {
    /// Node kind (drives icon, expandability, and the tracks it stands for).
    pub kind: BrowserNodeKind,
    /// Display label.
    pub label: String,
    /// Resolution key (artist/album/genre/year string, file path, …).
    pub key: String,
    /// Track count badge (0 = hidden).
    pub count: i32,
    /// Secondary payload: a nested group's parent `column:value` filters, the
    /// "Various Artists" album marker, or the tab-joined leaf metadata
    /// (`album\tduration\tartist\tart_hash`) used by the file-leaf binder.
    pub secondary: String,
    /// Preloaded children (already grouped/sorted by the shell). Empty = leaf or
    /// not-yet-expandable; a non-empty vec is mounted synchronously on expand.
    pub children: Vec<LibraryTreeNode>,
    /// The resolved track for a `File` leaf (drag/export source), if any.
    pub track: Option<Track>,
}

impl Default for LibraryTreeNode {
    fn default() -> Self {
        Self {
            kind: BrowserNodeKind::All,
            label: String::new(),
            key: String::new(),
            count: 0,
            secondary: String::new(),
            children: Vec::new(),
            track: None,
        }
    }
}

/// A group's preloaded children: plain data until the row is first expanded,
/// then the `gio::ListStore` the tree shows. Building every store up front made
/// one `BrowserNode` per library track on the main loop, expanded or not.
pub(super) enum ChildEntry {
    Pending(Vec<LibraryTreeNode>),
    Built(gio::ListStore),
}

/// Maps a node's identity to its children, keyed by [`child_store_key`] so the
/// create-func is a pure HashMap lookup with no fallback DB path.
pub(super) type ChildStores = Rc<RefCell<HashMap<String, ChildEntry>>>;

/// Resolved-track lookup for drag-export, keyed by file path. Kept off the
/// GObject so the drag-prepare closure stays DB-free (push-model).
pub(super) type LeafTracks = Rc<RefCell<HashMap<String, Track>>>;

/// Handle the panel keeps to push tree data after construction. Owns the root
/// store + the preloaded child stores; `set_tree` splices both atomically.
pub(in crate::audio::ui) struct LibraryTreeHandle {
    pub(super) root_store: gio::ListStore,
    pub(super) child_stores: ChildStores,
    pub(super) leaf_tracks: LeafTracks,
    pub(super) view: glib::WeakRef<ItemView>,
}

impl LibraryTreeHandle {
    /// Replace the whole tree from freshly-preloaded data. Registers the
    /// children to mount on expand, then splices the root store in place (the
    /// `ListView`/`TreeListModel`/selection are never rebuilt, which keeps RSS
    /// from leaking). Rows the new tree still has stay open, selected and
    /// focused.
    pub(in crate::audio::ui) fn set_tree(&self, tree_snapshot: LibraryTreeSnapshot) {
        let view = self.view.upgrade();
        let shown = view.as_ref().map(|view| self.shown_rows(view));
        let mut stores = self.child_stores.borrow_mut();
        let mut leaves = self.leaf_tracks.borrow_mut();
        stores.clear();
        leaves.clear();

        let roots: Vec<BrowserNode> = tree_snapshot
            .level0
            .into_iter()
            .map(|node| build_node(node, &mut stores, &mut leaves))
            .collect();
        drop(stores);
        drop(leaves);

        self.root_store.splice(0, self.root_store.n_items(), &roots);
        if let (Some(view), Some(shown)) = (view, shown) {
            self.show_again(&view, &shown);
        }
    }

    #[cfg(test)]
    pub(in crate::audio::ui) fn view(&self) -> ItemView {
        self.view.upgrade().expect("the tree's view")
    }

    fn shown_rows(&self, view: &ItemView) -> ShownRows {
        let mut shown = ShownRows::default();
        let Some((model, tree)) = tree_model(view) else {
            return shown;
        };
        let path_at = |position| {
            let row = model.item(position).and_downcast::<gtk::TreeListRow>()?;
            row_path(&row)
        };
        shown.selected = selected_positions(&model)
            .into_iter()
            .filter_map(path_at)
            .collect();
        shown.focused = view
            .is_focus()
            .then(|| view.cursor().and_then(path_at))
            .flatten();
        shown.scrolled_away = view
            .cursor()
            .is_some_and(|cursor| !view.visible_range().contains(&cursor))
            .then(|| view.vadjustment())
            .flatten()
            .map(|scrolled| scrolled.value());
        find_open(
            self.root_store.upcast_ref(),
            &|position| tree.child_row(position),
            &mut Vec::new(),
            &mut shown.open,
        );
        shown
    }

    fn show_again(&self, view: &ItemView, shown: &ShownRows) {
        let Some((model, tree)) = tree_model(view) else {
            return;
        };
        if shown.open.is_empty() && shown.selected.is_empty() && shown.focused.is_none() {
            return;
        }
        let found = FoundRows {
            selected: gtk::Bitset::new_empty(),
            focused: Cell::new(None),
        };
        found.show_level(
            self.root_store.upcast_ref(),
            &|position| tree.child_row(position),
            &mut Vec::new(),
            shown,
        );
        model.set_selection(&found.selected, &gtk::Bitset::new_range(0, model.n_items()));
        if let Some(position) = found.focused.get() {
            view.scroll_to(position, gtk::ListScrollFlags::FOCUS);
            if let (Some(offset), Some(scrolled)) = (shown.scrolled_away, view.vadjustment()) {
                scrolled.set_value(offset);
            }
        }
    }
}

/// Where a row is in the tree: the keys of its ancestors and its own.
type RowPath = Vec<String>;

/// The rows a person left open, selected and focused.
#[derive(Default)]
struct ShownRows {
    open: HashSet<RowPath>,
    selected: HashSet<RowPath>,
    focused: Option<RowPath>,
    /// The scroll offset, where the focused row is off screen.
    scrolled_away: Option<f64>,
}

/// Positions of the selected and focused rows, found again in a new tree.
struct FoundRows {
    selected: gtk::Bitset,
    focused: Cell<Option<u32>>,
}

impl FoundRows {
    /// Reopen the rows of one level, top down, so the position of a row found
    /// is not moved by one opened later.
    fn show_level(
        &self,
        level: &gio::ListModel,
        row_at: &dyn Fn(u32) -> Option<gtk::TreeListRow>,
        path: &mut RowPath,
        shown: &ShownRows,
    ) {
        for (position, node) in nodes(level) {
            path.push(row_key(&node));
            let open = shown.open.contains(path);
            let selected = shown.selected.contains(path);
            let focused = shown.focused.as_ref() == Some(path);
            if (open || selected || focused)
                && let Some(row) = row_at(position)
            {
                if selected {
                    self.selected.add(row.position());
                }
                if focused {
                    self.focused.set(Some(row.position()));
                }
                if open {
                    row.set_expanded(true);
                    if let Some(children) = row.children() {
                        self.show_level(&children, &|child| row.child_row(child), path, shown);
                    }
                }
            }
            path.pop();
        }
    }
}

/// Add the path of each open row under `level` to `open`.
fn find_open(
    level: &gio::ListModel,
    row_at: &dyn Fn(u32) -> Option<gtk::TreeListRow>,
    path: &mut RowPath,
    open: &mut HashSet<RowPath>,
) {
    for (position, node) in nodes(level) {
        if node.kind() == BrowserNodeKind::File {
            continue;
        }
        let Some(row) = row_at(position).filter(gtk::TreeListRow::is_expanded) else {
            continue;
        };
        path.push(row_key(&node));
        open.insert(path.clone());
        if let Some(children) = row.children() {
            find_open(&children, &|child| row.child_row(child), path, open);
        }
        path.pop();
    }
}

/// The nodes of `level` with their positions, without its letter dividers.
fn nodes(level: &gio::ListModel) -> impl Iterator<Item = (u32, BrowserNode)> {
    (0..level.n_items())
        .filter_map(|position| Some((position, level.item(position).and_downcast()?)))
        .filter(|(_, node): &(u32, BrowserNode)| node.kind() != BrowserNodeKind::Divider)
}

fn row_path(row: &gtk::TreeListRow) -> Option<RowPath> {
    let mut path = match row.parent() {
        Some(parent) => row_path(&parent)?,
        None => Vec::new(),
    };
    path.push(row_key(&row.item().and_downcast::<BrowserNode>()?));
    Some(path)
}

/// What names a row among its siblings. A song is its file: its `secondary`
/// holds the tags, which the refresh may be about.
fn row_key(node: &BrowserNode) -> String {
    if node.kind() == BrowserNodeKind::File {
        node.key()
    } else {
        child_store_key(node)
    }
}

fn tree_model(view: &ItemView) -> Option<(gtk::MultiSelection, gtk::TreeListModel)> {
    let selection = view.model().and_downcast::<gtk::MultiSelection>()?;
    let tree = selection.model().and_downcast::<gtk::TreeListModel>()?;
    Some((selection, tree))
}

pub(super) fn selected_positions(model: &impl IsA<gtk::SelectionModel>) -> Vec<u32> {
    let selected = model.selection();
    gtk::BitsetIter::init_first(&selected).map_or_else(Vec::new, |(rest, first)| {
        std::iter::once(first).chain(rest).collect()
    })
}

/// Lowercase-insensitive first letter for a group divider; non-alpha → `#`.
pub(super) fn group_divider_letter(value: &str) -> char {
    let first = value.chars().next().unwrap_or('#');
    if first.is_alphabetic() {
        first.to_uppercase().next().unwrap_or(first)
    } else {
        '#'
    }
}

/// The `ChildStores` key of a node. Same-named groups under different parents
/// differ only in `secondary`; the key's length keeps the two fields apart.
pub(super) fn child_store_key(node: &BrowserNode) -> String {
    let key = node.key();
    format!(
        "{}:{}:{key}{}",
        node.kind() as u32,
        key.len(),
        node.secondary()
    )
}

/// Convert one `LibraryTreeNode` into a `BrowserNode`, registering its track
/// for drag/export and leaving its children pending in `stores` until
/// [`child_store`] mounts them.
pub(super) fn build_node(
    mut node: LibraryTreeNode,
    stores: &mut HashMap<String, ChildEntry>,
    leaves: &mut HashMap<String, Track>,
) -> BrowserNode {
    let gnode = to_browser_node(&node);
    let children = std::mem::take(&mut node.children);
    if !children.is_empty() {
        stores.insert(child_store_key(&gnode), ChildEntry::Pending(children));
    }
    if let Some(track) = node.track {
        leaves.insert(node.key, track);
    }
    gnode
}

/// The child store for `key`, built with its letter dividers the first time a
/// row asks for it. `None` for a node without children.
pub(super) fn child_store(
    key: &str,
    stores: &mut HashMap<String, ChildEntry>,
    leaves: &mut HashMap<String, Track>,
) -> Option<gio::ListStore> {
    let children = match stores.remove(key)? {
        ChildEntry::Built(store) => {
            stores.insert(key.to_owned(), ChildEntry::Built(store.clone()));
            return Some(store);
        }
        ChildEntry::Pending(children) => children,
    };
    let child_store = gio::ListStore::new::<BrowserNode>();
    let mut last_letter: Option<char> = None;
    let use_dividers = children.len() > DIVIDER_THRESHOLD;
    let mut items = Vec::with_capacity(children.len());
    for child in children {
        if use_dividers && child.kind != BrowserNodeKind::Divider && !child.label.is_empty() {
            let letter = group_divider_letter(&child.label);
            if last_letter != Some(letter) {
                last_letter = Some(letter);
                items.push(BrowserNode::divider(&letter.to_string()));
            }
        }
        items.push(build_node(child, stores, leaves));
    }
    child_store.splice(0, 0, &items);
    stores.insert(key.to_owned(), ChildEntry::Built(child_store.clone()));
    Some(child_store)
}

/// Build the leaf-level `BrowserNode` for a tree node (no children attached;
/// expansion is resolved through the child-store map).
pub(super) fn to_browser_node(node: &LibraryTreeNode) -> BrowserNode {
    let gnode = match node.kind {
        BrowserNodeKind::All => BrowserNode::all(&node.label, node.count),
        BrowserNodeKind::Artist => BrowserNode::artist(&node.label, node.count),
        BrowserNodeKind::Album => BrowserNode::album(&node.label, &node.secondary, node.count),
        BrowserNodeKind::Genre => BrowserNode::genre(&node.label, node.count),
        BrowserNodeKind::Format => BrowserNode::format(&node.label, node.count),
        BrowserNodeKind::Year => BrowserNode::year(node.key.parse().unwrap_or(0), node.count),
        BrowserNodeKind::VariousArtists => BrowserNode::various_artists(node.count),
        BrowserNodeKind::Divider => BrowserNode::divider(&node.label),
        BrowserNodeKind::File => {
            let secondary = if node.secondary.is_empty() {
                let duration = node.track.as_ref().map_or(0.0, |t| t.duration_secs);
                big_media_components::time::playback_time(duration)
            } else {
                node.secondary.clone()
            };
            BrowserNode::track_node(&node.label, &node.key, secondary)
        }
        _ => BrowserNode::file_node(&node.label, &node.key),
    };
    // `key` is authoritative for resolution (year stores the raw string), and
    // empty for the group of songs without the tag.
    let group = matches!(
        node.kind,
        BrowserNodeKind::Artist
            | BrowserNodeKind::Album
            | BrowserNodeKind::Genre
            | BrowserNodeKind::Format
            | BrowserNodeKind::Year
    );
    if (group || !node.key.is_empty()) && gnode.key() != node.key {
        gnode.set_key(node.key.as_str());
    }
    if group && node.key.is_empty() {
        gnode.set_label(node.label.as_str());
    }
    // A nested group's secondary holds the parent filters its tracks resolve by.
    if !node.secondary.is_empty() && gnode.secondary() != node.secondary {
        gnode.set_secondary(node.secondary.as_str());
    }
    gnode
}
