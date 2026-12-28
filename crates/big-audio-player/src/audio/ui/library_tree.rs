//! Left-pane library tree for the `LibraryPanel` (push-model).
//!
//! A drawn `ItemView` over a `gtk::TreeListModel` whose root is a
//! `gio::ListStore` of [`BrowserNode`](crate::audio::browser_node::BrowserNode).
//! The shell reads the library once and pushes the whole tree as a plain
//! [`LibraryTreeSnapshot`]; a group's child store is built from it when the
//! group is first opened, without another read.
//!
//! Row activation emits `LibraryPanelOutput::NodesChosen`; the shell resolves
//! the nodes into tracks and queues them. Letter dividers are inserted when a
//! group level has more than ten real entries (`model::group_divider_letter`).

mod interaction;
mod model;
mod presentation;
#[cfg(test)]
mod presentation_tests;
mod view;

pub use interaction::LibraryTreeSelection;
pub(super) use model::LibraryTreeHandle;
pub(crate) use model::{LibraryTreeNode, LibraryTreeSnapshot};
pub(super) use view::build_library_tree;

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::rc::Rc;

    use gtk::{gio, glib, prelude::*};

    use super::interaction::{
        acted_on, chosen_songs, library_tree_selection, selected_leaf_drag_paths,
    };
    use super::model::{
        ChildStores, DIVIDER_THRESHOLD, LeafTracks, build_node, child_store, child_store_key,
        group_divider_letter, to_browser_node,
    };
    use super::presentation::file_leaf_presentation;
    use super::*;
    use crate::audio::browser_node::{BrowserNode, BrowserNodeKind};
    use crate::db::models::Track;
    use crate::i18n::i18n;

    fn library_tree_node(
        kind: BrowserNodeKind,
        label: &str,
        key: &str,
        count: i32,
        secondary: &str,
    ) -> LibraryTreeNode {
        LibraryTreeNode {
            kind,
            label: label.to_string(),
            key: key.to_string(),
            count,
            secondary: secondary.to_string(),
            children: Vec::new(),
            track: None,
        }
    }

    #[cfg(not(miri))]
    fn child_browser_node(store: &gio::ListStore, position: u32) -> Option<BrowserNode> {
        store.item(position).and_downcast::<BrowserNode>()
    }

    #[test]
    fn divider_letter_uppercases_alpha_else_hash() {
        assert_eq!(group_divider_letter("album"), 'A');
        assert_eq!(group_divider_letter("Éclair"), 'É');
        assert_eq!(group_divider_letter("9 Lives"), '#');
        assert_eq!(group_divider_letter(""), '#');
    }

    #[cfg(not(miri))]
    #[test]
    fn browser_node_covers_every_kind() {
        let various_artists_label = i18n("Various Artists");
        let cases = [
            (
                library_tree_node(BrowserNodeKind::All, "All songs", "", 12, ""),
                BrowserNodeKind::All,
                "All songs",
                "",
                "",
                12,
            ),
            (
                library_tree_node(
                    BrowserNodeKind::Artist,
                    "Alice",
                    "artist-key",
                    3,
                    "genre:Rock",
                ),
                BrowserNodeKind::Artist,
                "Alice",
                "artist-key",
                "genre:Rock",
                3,
            ),
            (
                library_tree_node(BrowserNodeKind::Album, "Debut", "album-key", 9, "Alice"),
                BrowserNodeKind::Album,
                "Debut",
                "album-key",
                "Alice",
                9,
            ),
            (
                library_tree_node(BrowserNodeKind::Genre, "Jazz", "genre-key", 4, "year:1997"),
                BrowserNodeKind::Genre,
                "Jazz",
                "genre-key",
                "year:1997",
                4,
            ),
            (
                library_tree_node(BrowserNodeKind::Year, "ignored", "1997", 6, "artist:Alice"),
                BrowserNodeKind::Year,
                "1997",
                "1997",
                "artist:Alice",
                6,
            ),
            (
                library_tree_node(
                    BrowserNodeKind::VariousArtists,
                    "ignored",
                    "various-key",
                    5,
                    "",
                ),
                BrowserNodeKind::VariousArtists,
                various_artists_label.as_str(),
                "various-key",
                "",
                5,
            ),
            (
                library_tree_node(BrowserNodeKind::Divider, "A", "", 0, ""),
                BrowserNodeKind::Divider,
                "A",
                "",
                "",
                0,
            ),
        ];

        for (
            source_node,
            expected_kind,
            expected_label,
            expected_key,
            expected_secondary,
            expected_count,
        ) in cases
        {
            let browser_node = to_browser_node(&source_node);
            assert_eq!(browser_node.kind(), expected_kind);
            assert_eq!(browser_node.label(), expected_label);
            assert_eq!(browser_node.key(), expected_key);
            assert_eq!(browser_node.secondary(), expected_secondary);
            assert_eq!(browser_node.track_count(), expected_count);
        }
    }

    #[cfg(not(miri))]
    #[test]
    fn invalid_year_key_shows_unknown() {
        let source_node = library_tree_node(BrowserNodeKind::Year, "ignored", "unknown", 2, "");
        let browser_node = to_browser_node(&source_node);

        assert_eq!(browser_node.kind(), BrowserNodeKind::Year);
        assert_eq!(browser_node.label(), "");
        assert_eq!(browser_node.key(), "unknown");
        assert_eq!(browser_node.track_count(), 2);

        let year_zero = library_tree_node(BrowserNodeKind::Year, "ignored", "0", 1, "");
        assert_eq!(to_browser_node(&year_zero).label(), "");
    }

    #[cfg(not(miri))]
    #[test]
    fn untagged_group_keeps_its_name_and_empty_key() {
        for kind in [BrowserNodeKind::Artist, BrowserNodeKind::Year] {
            let shown = to_browser_node(&library_tree_node(kind, "Unknown", "", 1, ""));
            assert_eq!(
                (shown.label().as_str(), shown.key().as_str()),
                ("Unknown", "")
            );
        }
    }

    /// The view keeps the drawing of an item by the item's address, so a row
    /// whose song has other tags is drawn again only as another item.
    #[cfg(not(miri))]
    #[test]
    fn refreshed_song_is_another_item() {
        let handle = LibraryTreeHandle {
            root_store: gio::ListStore::new::<BrowserNode>(),
            child_stores: Rc::default(),
            leaf_tracks: Rc::default(),
            view: glib::WeakRef::new(),
        };
        let path = "/music/song.flac";
        let show = |artist: &str| {
            let mut track = Track::new_external_path(path);
            track.artist = Some(artist.to_string());
            let song = LibraryTreeNode {
                track: Some(track),
                ..library_tree_node(BrowserNodeKind::File, "Song", path, 0, "")
            };
            let album = LibraryTreeNode {
                children: vec![song.clone()],
                ..library_tree_node(BrowserNodeKind::Album, "Debut", "Debut", 1, "")
            };
            handle.set_tree(LibraryTreeSnapshot {
                level0: vec![album, song],
            });
            let album = child_browser_node(&handle.root_store, 0).expect("album");
            let songs = child_store(
                &child_store_key(&album),
                &mut handle.child_stores.borrow_mut(),
                &mut handle.leaf_tracks.borrow_mut(),
            );
            let nested = child_browser_node(&songs.expect("songs"), 0).expect("nested song");
            let root = child_browser_node(&handle.root_store, 1).expect("song");
            let shown = file_leaf_presentation(&handle.leaf_tracks.borrow()[path]);
            ([album, nested, root], shown.artist_label)
        };
        let (old, _) = show("Alice");
        let (new, artist) = show("Bob");
        assert_eq!(artist.as_deref(), Some("Bob"));
        for (old, new) in old.iter().zip(&new) {
            assert_eq!(child_store_key(old), child_store_key(new));
            assert_ne!(old, new);
        }
    }

    #[cfg(not(miri))]
    #[test]
    fn drag_exports_registered_file_leaves() {
        let registered_leaf_node = BrowserNode::file_node("Ready", "/music/ready.flac");
        let missing_leaf_node = BrowserNode::file_node("Missing", "/music/missing.flac");
        let artist_node = BrowserNode::artist("Alice", 1);
        let selected_browser_nodes = [registered_leaf_node, missing_leaf_node, artist_node];
        let mut registered_leaf_tracks = HashMap::new();
        registered_leaf_tracks.insert(
            "/music/ready.flac".to_string(),
            Track::new_external_path("/music/ready.flac"),
        );

        assert_eq!(
            selected_leaf_drag_paths(selected_browser_nodes.iter(), &registered_leaf_tracks),
            vec!["/music/ready.flac".to_string()]
        );
    }

    #[cfg(not(miri))]
    #[test]
    fn selection_skips_dividers() {
        let divider_node = BrowserNode::divider("C");
        assert_eq!(library_tree_selection(&divider_node), None);

        let album_node = BrowserNode::album("Debut", "Alice", 8);
        assert_eq!(
            library_tree_selection(&album_node),
            Some(LibraryTreeSelection {
                kind: BrowserNodeKind::Album,
                key: "Debut".to_string(),
                secondary: "Alice".to_string(),
            })
        );
    }

    #[test]
    fn action_covers_the_selection_it_is_in() {
        assert_eq!(acted_on(4, vec![1, 4, 6]), [1, 4, 6]);
        assert_eq!(acted_on(2, vec![1, 4, 6]), [2]);
    }

    #[test]
    fn song_actions_need_songs_only() {
        let node = |kind, key: &str| LibraryTreeSelection {
            kind,
            key: key.to_string(),
            secondary: String::new(),
        };
        let (first, second) = ("/music/a.flac", "/music/b.flac");
        let registered = [first, second]
            .map(|path| (path.to_string(), Track::new_external_path(path)))
            .into();
        let songs = [first, second].map(|path| node(BrowserNodeKind::File, path));
        let paths = |nodes: &[LibraryTreeSelection]| {
            chosen_songs(nodes, &registered)
                .map(|songs| songs.into_iter().map(|t| t.file_path).collect::<Vec<_>>())
        };
        assert_eq!(paths(&songs), Some(vec![first.into(), second.into()]));
        let [song, _] = songs;
        assert_eq!(paths(&[song, node(BrowserNodeKind::Album, first)]), None);
        assert_eq!(paths(&[node(BrowserNodeKind::File, "/gone.flac")]), None);
    }

    #[cfg(not(miri))]
    #[test]
    fn same_named_albums_keep_own_tracks() {
        let album = |artist: &str| LibraryTreeNode {
            kind: BrowserNodeKind::Album,
            label: "Greatest Hits".to_string(),
            key: "Greatest Hits".to_string(),
            secondary: format!("artist:{artist}"),
            children: vec![LibraryTreeNode {
                kind: BrowserNodeKind::File,
                key: format!("/music/{artist}.flac"),
                ..Default::default()
            }],
            ..Default::default()
        };
        let (mut stores, mut leaves) = (HashMap::new(), HashMap::new());
        let built: Vec<_> = ["Alice", "Bob"]
            .map(|artist| build_node(album(artist), &mut stores, &mut leaves))
            .into_iter()
            .collect();
        for (browser_node, artist) in built.iter().zip(["Alice", "Bob"]) {
            let store = child_store(&child_store_key(browser_node), &mut stores, &mut leaves);
            let first = store.and_then(|store| child_browser_node(&store, 0));
            assert_eq!(
                first.map(|node| node.key()),
                Some(format!("/music/{artist}.flac"))
            );
        }
    }

    #[cfg(not(miri))]
    #[test]
    fn letter_dividers_need_threshold() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let threshold_children = (0..DIVIDER_THRESHOLD)
            .map(|index| {
                library_tree_node(
                    BrowserNodeKind::Artist,
                    &format!("Artist {index:02}"),
                    &format!("artist-{index:02}"),
                    1,
                    "",
                )
            })
            .collect();
        let threshold_parent = LibraryTreeNode {
            kind: BrowserNodeKind::Artist,
            label: "Artists".to_string(),
            key: "threshold".to_string(),
            children: threshold_children,
            ..Default::default()
        };
        let mut threshold_stores = HashMap::new();
        let mut threshold_leaves = HashMap::new();
        let threshold_browser_node = build_node(
            threshold_parent,
            &mut threshold_stores,
            &mut threshold_leaves,
        );
        let threshold_store = child_store(
            &child_store_key(&threshold_browser_node),
            &mut threshold_stores,
            &mut threshold_leaves,
        )
        .ok_or_else(|| std::io::Error::other("threshold child store should exist"))?;
        let threshold_store = &threshold_store;
        assert_eq!(threshold_store.n_items(), DIVIDER_THRESHOLD as u32);
        assert_eq!(
            child_browser_node(threshold_store, 0).map(|browser_node| browser_node.kind()),
            Some(BrowserNodeKind::Artist)
        );

        let divider_children = [
            ("Alpha", "alpha"),
            ("Atom", "atom"),
            ("Beta", "beta"),
            ("Delta", "delta"),
            ("Echo", "echo"),
            ("Foxtrot", "foxtrot"),
            ("Golf", "golf"),
            ("Hotel", "hotel"),
            ("India", "india"),
            ("Juliet", "juliet"),
            ("Kilo", "kilo"),
        ]
        .into_iter()
        .map(|(label, key)| library_tree_node(BrowserNodeKind::Artist, label, key, 1, ""))
        .collect();
        let divider_parent = LibraryTreeNode {
            kind: BrowserNodeKind::Artist,
            label: "Artists".to_string(),
            key: "with-dividers".to_string(),
            children: divider_children,
            ..Default::default()
        };
        let mut divider_stores = HashMap::new();
        let mut divider_leaves = HashMap::new();
        let divider_browser_node =
            build_node(divider_parent, &mut divider_stores, &mut divider_leaves);
        let divider_store = child_store(
            &child_store_key(&divider_browser_node),
            &mut divider_stores,
            &mut divider_leaves,
        )
        .ok_or_else(|| std::io::Error::other("divider child store should exist"))?;
        let divider_store = &divider_store;

        assert_eq!(divider_store.n_items(), 21);
        assert_eq!(
            child_browser_node(divider_store, 0).map(|browser_node| browser_node.kind()),
            Some(BrowserNodeKind::Divider)
        );
        assert_eq!(
            child_browser_node(divider_store, 0).map(|browser_node| browser_node.label()),
            Some("A".to_string())
        );
        assert_eq!(
            child_browser_node(divider_store, 3).map(|browser_node| browser_node.label()),
            Some("B".to_string())
        );
        assert_eq!(
            child_browser_node(divider_store, 4).map(|browser_node| browser_node.label()),
            Some("Beta".to_string())
        );
        Ok(())
    }

    #[cfg(not(miri))]
    #[test]
    fn leaf_tracks_register_by_path() {
        let track = Track::new_external_path("/music/leaf.flac");
        let source_node = LibraryTreeNode {
            kind: BrowserNodeKind::File,
            label: "Leaf".to_string(),
            key: "/music/leaf.flac".to_string(),
            track: Some(track),
            ..Default::default()
        };
        let mut child_stores = HashMap::new();
        let mut leaf_tracks = HashMap::new();
        let browser_node = build_node(source_node, &mut child_stores, &mut leaf_tracks);

        assert_eq!(browser_node.kind(), BrowserNodeKind::File);
        assert!(child_stores.is_empty());
        assert_eq!(
            leaf_tracks
                .get("/music/leaf.flac")
                .map(|registered_track| registered_track.file_path.as_str()),
            Some("/music/leaf.flac")
        );
    }

    #[cfg(not(miri))]
    #[test]
    fn set_tree_splices_roots_in_place() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root_store = gio::ListStore::new::<BrowserNode>();
        let child_stores: ChildStores = Rc::new(RefCell::new(HashMap::new()));
        let leaf_tracks: LeafTracks = Rc::new(RefCell::new(HashMap::new()));
        let tree_handle = LibraryTreeHandle {
            root_store,
            child_stores,
            leaf_tracks,
            view: gtk::glib::WeakRef::new(),
        };
        let track = Track::new_external_path("/music/track.flac");
        let tree_snapshot = LibraryTreeSnapshot {
            level0: vec![LibraryTreeNode {
                kind: BrowserNodeKind::Artist,
                label: "Alice".to_string(),
                key: "artist-key".to_string(),
                children: vec![LibraryTreeNode {
                    kind: BrowserNodeKind::File,
                    label: "Track".to_string(),
                    key: "/music/track.flac".to_string(),
                    track: Some(track),
                    ..Default::default()
                }],
                ..Default::default()
            }],
        };

        tree_handle.set_tree(tree_snapshot);

        assert_eq!(tree_handle.root_store.n_items(), 1);
        let root_browser_node = child_browser_node(&tree_handle.root_store, 0)
            .ok_or_else(|| std::io::Error::other("root browser node should exist"))?;
        assert_eq!(root_browser_node.kind(), BrowserNodeKind::Artist);
        assert_eq!(root_browser_node.key(), "artist-key");
        // Children mount on first expand, registering their tracks then.
        assert!(tree_handle.leaf_tracks.borrow().is_empty());
        {
            let artist_store = child_store(
                &child_store_key(&root_browser_node),
                &mut tree_handle.child_stores.borrow_mut(),
                &mut tree_handle.leaf_tracks.borrow_mut(),
            )
            .ok_or_else(|| std::io::Error::other("artist child store should exist"))?;
            assert_eq!(artist_store.n_items(), 1);
            assert_eq!(
                child_browser_node(&artist_store, 0).map(|browser_node| browser_node.key()),
                Some("/music/track.flac".to_string())
            );
        }
        assert_eq!(
            tree_handle
                .leaf_tracks
                .borrow()
                .get("/music/track.flac")
                .map(|registered_track| registered_track.file_path.as_str()),
            Some("/music/track.flac")
        );

        tree_handle.set_tree(LibraryTreeSnapshot::default());

        assert_eq!(tree_handle.root_store.n_items(), 0);
        assert!(tree_handle.child_stores.borrow().is_empty());
        assert!(tree_handle.leaf_tracks.borrow().is_empty());
        Ok(())
    }
}
