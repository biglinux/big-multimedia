//! The audio library tree: a drawn `ItemView` over a `GtkTreeListModel`.
//!
//! Groups open in place under their expander; a song shows its cover, artist
//! and length. A group's button (and a double click) queues its songs.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::num::NonZeroUsize;
use std::rc::Rc;

use adw::prelude::*;
use big_item_view::{
    Column, ColumnShows, Geometry, IconFrame, IconSource, ItemContent, ItemPresenter, ItemView,
};
use gtk::{gdk, gio, glib};
use relm4::ComponentSender;

use big_media_widgets::feedback::context_popover::BigContextPopover;

use crate::audio::browser_node::{BrowserNode, BrowserNodeKind};
use crate::db::models::Track;
use crate::i18n::i18n;

use super::super::library_panel::{LibraryPanel, LibraryPanelInput, LibraryPanelOutput};
use super::super::track_count_text;
use super::interaction::{
    LibraryTreeSelection, acted_on, chosen_songs, library_tree_selection, selected_leaf_drag_paths,
};
use super::model::{
    ChildStores, LeafTracks, LibraryTreeHandle, child_store, child_store_key, selected_positions,
};
use super::presentation::{file_leaf_presentation, library_tree_row_presentation};

/// The picture's edge in a row; covers and initials are made at twice that.
const PICTURE_PX: i32 = 32;
const PICTURES_KEPT: NonZeroUsize = NonZeroUsize::new(256).unwrap();
/// Column ids: the name, the count or length, the add-to-queue button.
const NAME: u32 = 0;
const COUNT: u32 = 1;
const ADD_TO_QUEUE: u32 = 2;
const ADD_BUTTON_WIDTH: i32 = 32;

/// Pictures made once: rows are drawn again on every scroll, and each cover
/// costs an ffmpeg run.
type Pictures<T> = RefCell<lru::LruCache<String, T>>;

/// What the tree's view asks about a node.
struct TreePresenter {
    leaves: LeafTracks,
    /// By the text they are made from.
    initials: Pictures<gdk::Texture>,
    /// Covers being decoded, so a row drawn again does not start another.
    pending: Rc<RefCell<HashSet<String>>>,
    /// By their hash; `None` for one that cannot be decoded.
    covers: Rc<Pictures<Option<gdk::Texture>>>,
    view: Rc<RefCell<glib::WeakRef<ItemView>>>,
}

impl TreePresenter {
    fn initials(&self, text: &str) -> Option<gdk::Texture> {
        if let Some(texture) = self.initials.borrow_mut().get(text) {
            return Some(texture.clone());
        }
        let texture = big_media_components::initials_avatar::initials_texture(text, PICTURE_PX)?;
        self.initials
            .borrow_mut()
            .put(text.to_owned(), texture.clone());
        Some(texture)
    }

    /// The cover for `file_path` if decoded; else its decode is started, and
    /// the view is drawn again when it lands.
    fn cover(&self, hash: &str, file_path: &str) -> Option<gdk::Texture> {
        if let Some(cover) = self.covers.borrow_mut().get(hash) {
            return cover.clone();
        }
        if self.pending.borrow_mut().insert(hash.to_owned()) {
            let (hash, wanted) = (hash.to_owned(), file_path.to_owned());
            let (covers, pending, view) = (
                Rc::clone(&self.covers),
                Rc::clone(&self.pending),
                Rc::clone(&self.view),
            );
            big_media_components::player_chrome::spawn_blocking_result(
                move || {
                    let art = crate::library::metadata::extract_album_art(&wanted)?;
                    big_media_components::media::images::bytes_to_thumbnail(&art, 2 * PICTURE_PX)
                },
                move |texture| {
                    pending.borrow_mut().remove(&hash);
                    let decoded = texture.is_some();
                    covers.borrow_mut().put(hash, texture);
                    if decoded && let Some(view) = view.borrow().upgrade() {
                        view.refresh_all();
                    }
                },
            );
        }
        None
    }
}

impl ItemPresenter for TreePresenter {
    fn content(&self, _position: u32, item: &glib::Object, out: &mut ItemContent) {
        let Some(node) = item.downcast_ref::<BrowserNode>() else {
            return;
        };
        let row = library_tree_row_presentation(node);
        out.title.clone_from(&row.label);
        out.hides_button = !row.add_button;
        if row.is_heading {
            // A letter over the names under it.
            out.emphasized = true;
            return;
        }
        let themed = || IconSource::Gicon(gio::ThemedIcon::new(&row.icon_name).upcast());
        let mut said = Vec::new();
        if row.is_file_leaf {
            let file_path = node.key();
            let (leaf, art_hash) = {
                let leaves = self.leaves.borrow();
                let track = leaves.get(&file_path);
                (
                    file_leaf_presentation(node, track),
                    track.and_then(|track| track.art_hash.clone()),
                )
            };
            out.icon = themed();
            out.frame = IconFrame::Small;
            if let Some(badge) = leaf.fallback_badge_label {
                out.cells = vec![badge];
                return;
            }
            let Some(duration) = leaf.duration_label else {
                return;
            };
            let picture = art_hash
                .filter(|hash| leaf.has_embedded_art && !hash.is_empty())
                .and_then(|hash| self.cover(&hash, &file_path))
                .or_else(|| self.initials(leaf.avatar_text.as_deref()?));
            if let Some(texture) = picture {
                out.icon = IconSource::Texture(texture);
                out.frame = IconFrame::Cover;
            }
            if let Some(artist) = leaf.artist_label {
                said.push(artist.clone());
                out.subtitle = Some(artist);
            }
            said.push(duration.clone());
            out.cells = vec![duration];
        } else {
            let initials = row
                .avatar
                .as_ref()
                .filter(|avatar| avatar.icon_name.is_none())
                .and_then(|avatar| self.initials(&avatar.text));
            let named = row.avatar.as_ref().and_then(|avatar| avatar.icon_name);
            (out.icon, out.frame) = match (initials, named) {
                (Some(texture), _) => (IconSource::Texture(texture), IconFrame::Cover),
                (None, Some(name)) => (
                    IconSource::Gicon(gio::ThemedIcon::new(name).upcast()),
                    IconFrame::Small,
                ),
                (None, None) => (themed(), IconFrame::Small),
            };
            if let Some(count) = row.track_count_label {
                said.push(track_count_text(u64::from(
                    node.track_count().unsigned_abs(),
                )));
                out.cells = vec![count];
            }
        }
        out.accessible_description = (!said.is_empty()).then(|| said.join(", "));
    }

    fn drag_content(&self, positions: &[u32]) -> Option<gdk::ContentProvider> {
        let view = self.view.borrow().upgrade()?;
        let model = view.model()?;
        let nodes: Vec<BrowserNode> = positions
            .iter()
            .filter_map(|position| model.item(*position).and_downcast::<gtk::TreeListRow>())
            .filter_map(|row| row.item().and_downcast::<BrowserNode>())
            .collect();
        let paths = selected_leaf_drag_paths(nodes.iter(), &self.leaves.borrow());
        (!paths.is_empty()).then(|| gdk::ContentProvider::for_value(&paths.join("\n").to_value()))
    }
}

/// Build the library tree widget. Returns the view (the panel mounts it in its
/// left-pane `gtk::ScrolledWindow`) and a [`LibraryTreeHandle`] the panel keeps
/// to apply `SetLibraryTree`.
pub(in crate::audio::ui) fn build_library_tree(
    sender: &ComponentSender<LibraryPanel>,
) -> (ItemView, LibraryTreeHandle) {
    let root_store = gio::ListStore::new::<BrowserNode>();
    let child_stores: ChildStores = Rc::new(RefCell::new(HashMap::new()));
    let leaf_tracks: LeafTracks = Rc::new(RefCell::new(HashMap::new()));

    let tree_model = build_tree_model(&root_store, &child_stores, &leaf_tracks);
    let selection = gtk::MultiSelection::new(Some(tree_model));
    let shown: Rc<RefCell<glib::WeakRef<ItemView>>> = Rc::default();
    let presenter = Rc::new(TreePresenter {
        leaves: Rc::clone(&leaf_tracks),
        initials: RefCell::new(lru::LruCache::new(PICTURES_KEPT)),
        pending: Rc::default(),
        covers: Rc::new(RefCell::new(lru::LruCache::new(PICTURES_KEPT))),
        view: Rc::clone(&shown),
    });
    let view = ItemView::new(presenter, tree_geometry(0));
    let (longest_time, _) = view.create_pango_layout(Some("00:00:00")).pixel_size();
    view.set_geometry(tree_geometry(longest_time));
    shown.replace(view.downgrade());
    view.set_model(Some(&selection));
    view.set_vexpand(true);
    view.add_css_class("navigation-sidebar");
    view.update_property(&[gtk::accessible::Property::Label(&i18n("Music library"))]);

    wire_activation(&view, sender);
    wire_add_button_tip(&view);
    wire_context_menu(&view, &leaf_tracks, sender);

    let handle = LibraryTreeHandle {
        root_store,
        child_stores,
        leaf_tracks,
        view: view.downgrade(),
    };
    (view, handle)
}

/// A row per node: its picture and name, its count or length, and the button
/// that queues a group's songs. A length is never narrower than `longest_time`,
/// the width of an hours-long one.
fn tree_geometry(longest_time: i32) -> Geometry {
    let mut geometry = Geometry::rows(PICTURE_PX);
    geometry.subtitle = true;
    geometry.columns = vec![
        Column {
            id: NAME,
            title: String::new(),
            shows: ColumnShows::Primary,
            width: 120,
            expand: true,
            xalign: 0.0,
            sort: None,
        },
        Column {
            id: COUNT,
            title: String::new(),
            shows: ColumnShows::Cell(0),
            width: longest_time.max(56),
            expand: false,
            xalign: 1.0,
            sort: None,
        },
        Column {
            id: ADD_TO_QUEUE,
            title: String::new(),
            shows: ColumnShows::Button("list-add-symbolic"),
            width: ADD_BUTTON_WIDTH,
            expand: false,
            xalign: 0.5,
            sort: None,
        },
    ];
    geometry
}

/// `TreeListModel` whose create-func mounts the preloaded children of a row
/// (synchronous HashMap lookup, built on first expand; `None` for
/// leaves/dividers).
fn build_tree_model(
    root_store: &gio::ListStore,
    child_stores: &ChildStores,
    leaf_tracks: &LeafTracks,
) -> gtk::TreeListModel {
    let stores = child_stores.clone();
    let leaves = leaf_tracks.clone();
    gtk::TreeListModel::new(root_store.clone(), false, false, move |model_item| {
        let node = model_item.downcast_ref::<BrowserNode>()?;
        if matches!(
            node.kind(),
            BrowserNodeKind::Divider | BrowserNodeKind::File
        ) {
            return None;
        }
        let store = child_store(
            &child_store_key(node),
            &mut stores.borrow_mut(),
            &mut leaves.borrow_mut(),
        )?;
        Some(store.upcast::<gio::ListModel>())
    })
}

/// The rows at `positions`, without the dividers.
fn nodes_at(view: &ItemView, positions: Vec<u32>) -> Vec<LibraryTreeSelection> {
    let Some(model) = view.model() else {
        return Vec::new();
    };
    positions
        .into_iter()
        .filter_map(|position| model.item(position).and_downcast::<gtk::TreeListRow>())
        .filter_map(|row| row.item().and_downcast::<BrowserNode>())
        .filter_map(|node| library_tree_selection(&node))
        .collect()
}

/// The rows an action at `position` is for.
fn nodes_acted_on(view: &ItemView, position: u32) -> Vec<LibraryTreeSelection> {
    let selected = view
        .model()
        .map_or_else(Vec::new, |model| selected_positions(&model));
    nodes_at(view, acted_on(position, selected))
}

fn queue(sender: &ComponentSender<LibraryPanel>, nodes: Vec<LibraryTreeSelection>, play_now: bool) {
    if !nodes.is_empty() {
        let _ = sender.output(LibraryPanelOutput::NodesChosen { nodes, play_now });
    }
}

/// Activation (double click, Enter) queues the tracks of the selection, a
/// group's button those of the group. Dividers are inert.
fn wire_activation(view: &ItemView, sender: &ComponentSender<LibraryPanel>) {
    let out = sender.clone();
    view.connect_activate(move |view, position| {
        queue(&out, nodes_acted_on(view, position), false);
    });
    let out = sender.clone();
    view.connect_cell_pressed(move |view, position, column, _| {
        if column == ADD_TO_QUEUE {
            queue(&out, nodes_at(view, vec![position]), false);
        }
    });
}

/// Say what the button at the end of a group does.
fn wire_add_button_tip(view: &ItemView) {
    big_gtk_kit::tooltip::set_area_tips(view, |view, x, y| {
        let view = view.downcast_ref::<ItemView>()?;
        let position = view.position_at(x, y)?;
        let row = view.item_rect(position)?;
        let node = nodes_at(view, vec![position]).pop()?;
        let from_end = if view.direction() == gtk::TextDirection::Rtl {
            x as f32 - row.x()
        } else {
            row.x() + row.width() - x as f32
        };
        let edge = Geometry::rows(PICTURE_PX).margin.1 as f32;
        let on_button = (edge..edge + ADD_BUTTON_WIDTH as f32).contains(&from_end);
        (on_button && node.kind != BrowserNodeKind::File).then(|| {
            let area = gdk::Rectangle::new(x as i32, row.y() as i32, 1, row.height() as i32);
            (i18n("Add to Queue"), area)
        })
    });
}

/// Right-click context menu on the tree: every row can be played or queued;
/// songs alone get the playlist, and one song the file and tag actions.
fn wire_context_menu(
    view: &ItemView,
    leaf_tracks: &LeafTracks,
    sender: &ComponentSender<LibraryPanel>,
) {
    let leaves = leaf_tracks.clone();
    let out = sender.clone();
    view.connect_context_menu(move |view, position, x, y| {
        let nodes = nodes_acted_on(view, position);
        if nodes.is_empty() {
            return;
        }
        let songs = chosen_songs(&nodes, &leaves.borrow());
        let menu = BigContextPopover::new(false);
        for (label, play_now) in [(i18n("Play"), true), (i18n("Add to Queue"), false)] {
            let (out, nodes) = (out.clone(), nodes.clone());
            menu.append_button(label, &[], move || queue(&out, nodes.clone(), play_now));
        }
        if let Some(songs) = songs {
            add_song_menu_items(&menu, &songs, &out);
        }
        menu.popup_at(view, x, y);
    });
}

/// Append the menu items only songs have.
fn add_song_menu_items(
    menu: &BigContextPopover,
    songs: &[Track],
    sender: &ComponentSender<LibraryPanel>,
) {
    menu.append_separator();
    {
        let output_sender = sender.clone();
        let paths: Vec<String> = songs.iter().map(|track| track.file_path.clone()).collect();
        menu.append_button(i18n("Add to Playlist…"), &[], move || {
            let _ = output_sender.output(LibraryPanelOutput::ShowAddToPlaylist(paths.clone()));
        });
    }
    let [track] = songs else {
        return;
    };
    {
        let (output_sender, file_path) = (sender.clone(), track.file_path.clone());
        menu.append_button(i18n("Show in File Manager"), &[], move || {
            let _ =
                output_sender.output(LibraryPanelOutput::RevealInFileManager(file_path.clone()));
        });
    }
    {
        // "Track Info" opens the panel-owned tag editor (opened via an Input).
        let (input_sender, track) = (sender.clone(), track.clone());
        menu.append_button(i18n("Track Info"), &[], move || {
            let _ = input_sender
                .input_sender()
                .send(LibraryPanelInput::EditTags(Box::new(track.clone())));
        });
    }
}

#[cfg(all(test, not(miri)))]
mod tests {
    use super::*;

    /// Guards: regression: a cover that cannot be decoded is read once, not on
    /// every draw.
    #[test]
    fn broken_cover_is_read_once() {
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                let presenter = TreePresenter {
                    leaves: Rc::default(),
                    initials: RefCell::new(lru::LruCache::new(PICTURES_KEPT)),
                    pending: Rc::default(),
                    covers: Rc::new(RefCell::new(lru::LruCache::new(PICTURES_KEPT))),
                    view: Rc::default(),
                };
                let dir = tempfile::tempdir().unwrap();
                let song = dir.path().join("song.mp3");
                assert_eq!(presenter.cover("hash", song.to_str().unwrap()), None);
                assert!(presenter.pending.borrow().contains("hash"));
                while !presenter.pending.borrow().is_empty() {
                    context.iteration(true);
                }
                assert_eq!(presenter.cover("hash", song.to_str().unwrap()), None);
                assert!(presenter.pending.borrow().is_empty());
            })
            .unwrap();
    }
}
