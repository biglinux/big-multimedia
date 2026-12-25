//! App-local Relm4 library panel (push-model).
//!
//! A grouping/search bar over the library tree. The panel never touches the
//! DB; it emits intents and the shell pushes query results back. Tree,
//! grouping and dialogs are shell-mediated.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use relm4::{Component, ComponentParts, ComponentSender};

use crate::audio::library_grouping::{AgeFilter, LibraryGrouping};
use crate::audio::ui::library_tree::{
    self, LibraryTreeHandle, LibraryTreeSelection, LibraryTreeSnapshot,
};
use crate::audio::ui::{library_dialogs, library_grouping_ui, library_io, library_tag_editor};
use crate::db::models::{Track, WatchFolder};
use crate::i18n::i18n;
use crate::library::tags::TagField;

/// Messages the shell pushes into the library panel.
#[derive(Debug)]
pub enum LibraryPanelInput {
    /// Replace the whole left-pane tree (shell ran the group + atomic preload).
    SetLibraryTree {
        /// The tree under the current grouping and filter.
        tree: LibraryTreeSnapshot,
        /// Whether the library holds any track, whatever the filter.
        has_items: bool,
    },
    /// Sync the grouping dropdown to the shell's restored preset (boot; no
    /// re-emit of `GroupingChanged`).
    SetGrouping(LibraryGrouping),
    /// Open the tag editor for a track (shell resolves the full track first).
    EditTags(Box<Track>),
    /// Push the MusicBrainz lookup result into the currently open tag editor.
    MusicBrainzLookupResolved {
        /// Track DB id the lookup was requested for.
        track_id: i64,
        /// The fields found, `None` without a confident match.
        found: big_media_runtime::Result<Option<crate::library::musicbrainz::MbMetadata>>,
    },
    /// Open the add-to-playlist picker (shell resolved the playlist list).
    ShowAddToPlaylistPicker {
        /// DB ids of the tracks to add.
        track_ids: Vec<i64>,
        /// `(id, name)` of existing playlists.
        playlists: Vec<(i64, String)>,
    },
    /// Open the watch-folder manager (shell resolved the folder list).
    ShowManageFolders(Vec<WatchFolder>),
    /// A removal asked in the watch-folder manager ended.
    WatchFolderRemoved {
        /// Folder DB id.
        id: i64,
        /// False when the folder is still watched.
        removed: bool,
    },
    /// Whether the queue shows the first-run welcome, which then speaks for
    /// an empty library too.
    SetWelcomeShown(bool),
    /// Whether the library database could be opened.
    SetLibraryOpen(bool),
}

/// Intents the library panel emits for the shell to act on.
#[derive(Debug)]
pub enum LibraryPanelOutput {
    /// Show the "add to playlist" dialog for tracks by path (shell owns the dialog).
    ShowAddToPlaylist(Vec<String>),
    /// Reveal a file in the desktop file manager.
    RevealInFileManager(String),
    /// Library tree rows were chosen; the shell queues their tracks.
    NodesChosen {
        /// The rows, in tree order.
        nodes: Vec<LibraryTreeSelection>,
        /// Play them at once, not only when nothing plays.
        play_now: bool,
    },
    /// Grouping preset changed; shell re-runs the tree query.
    GroupingChanged(LibraryGrouping),
    /// Age-filter dropdown index changed.
    AgeFilterChanged(u32),
    /// Debounced library search text changed.
    SearchTextChanged(String),
    /// Write edited tags to a track (shell: off-thread file write + DB update).
    WriteTags {
        /// Track DB id.
        track_id: i64,
        /// Audio file path to write the tags into.
        file_path: String,
        /// The changed fields; an empty text clears the tag.
        edits: Vec<(TagField, String)>,
        /// Takes how it went; closed once the editor is.
        outcome: async_channel::Sender<Result<(), String>>,
    },
    /// MusicBrainz lookup request (advisory; fills empty fields only).
    MusicBrainzLookup(Box<Track>),
    /// Add a watched folder + scan it.
    AddWatchFolder {
        /// Folder path.
        path: PathBuf,
    },
    /// Stop monitoring a folder; retain its tracks until explicit review.
    RemoveWatchFolder {
        /// Folder DB id.
        id: i64,
    },
    /// Review missing records without deleting files from disk.
    ReviewUnavailable,
    /// Rescan all watched folders.
    ScanNow,
    /// Add tracks to an existing playlist.
    AddTracksToPlaylist {
        /// Track DB ids.
        track_ids: Vec<i64>,
        /// Playlist DB id.
        playlist_id: i64,
        /// Playlist name, to say what was done.
        name: String,
    },
    /// Create a new playlist seeded with tracks.
    CreatePlaylistWithTracks {
        /// New playlist name.
        name: String,
        /// Track DB ids.
        track_ids: Vec<i64>,
    },
}

/// Relm4 library panel component.
pub struct LibraryPanel {
    /// Handle to push tree data after construction (atomic splice, no rebuild).
    library_tree_handle: LibraryTreeHandle,
    /// Grouping dropdown + signal id, synced to the restored preset on boot.
    grouping_controls: library_grouping_ui::GroupingControls,
    /// Grouping, filter, folder and period controls; hidden while the
    /// library is empty, as they have nothing to act on.
    grouping_bar: gtk::Widget,
    /// The tree, or in its place what an empty one means.
    content: gtk::Stack,
    empty: adw::StatusPage,
    /// Offered on the empty library page when no welcome beside offers it.
    choose_folder: gtk::Button,
    /// The library holds a track, whatever the filter.
    has_items: bool,
    /// The tree under the filter shows nothing.
    tree_empty: bool,
    /// The queue's first-run welcome is on screen.
    welcome_shown: bool,
    /// The library database could not be opened.
    failed_to_open: bool,
    /// Weak handle to the currently open tag editor, used for async lookup
    /// results.
    tag_editor: Rc<RefCell<Option<library_tag_editor::TagEditorHandle>>>,
    /// The folder list of the watch-folder manager opened last.
    pub(super) watch_folders: Option<library_io::WatchFolderList>,
}

impl Component for LibraryPanel {
    type Init = ();
    type Input = LibraryPanelInput;
    type Output = LibraryPanelOutput;
    type CommandOutput = ();
    type Root = gtk::Box;
    type Widgets = ();

    fn init_root() -> Self::Root {
        gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .build()
    }

    fn init(
        _init: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let (grouping_bar, grouping_controls) = library_grouping_ui::build_grouping_bar(&sender);
        root.append(&grouping_bar);
        let (tree_view, library_tree_handle) = library_tree::build_library_tree(&sender);
        let tree_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&tree_view)
            .build();
        let choose_folder = gtk::Button::builder()
            .label(i18n("Choose Folder…"))
            .halign(gtk::Align::Center)
            .css_classes(["pill"])
            .build();
        {
            let out = sender;
            choose_folder.connect_clicked(move |button| {
                let parent = button.root().and_downcast::<gtk::Window>();
                let out = out.clone();
                big_gtk_kit::file_dialog::present(
                    parent.as_ref(),
                    big_gtk_kit::file_dialog::FileRequest::select_folder()
                        .titled(i18n("Select Music Folder")),
                    move |answer| {
                        if let Some(path) = big_gtk_kit::file_dialog::local_path(answer) {
                            let _ = out.output(LibraryPanelOutput::AddWatchFolder { path });
                        }
                    },
                );
            });
        }
        let empty = adw::StatusPage::builder()
            .icon_name("folder-music-symbolic")
            .child(&choose_folder)
            .css_classes(["compact"])
            .build();
        let content = gtk::Stack::builder().vexpand(true).build();
        content.add_named(&tree_scroll, Some("tree"));
        content.add_named(&empty, Some("empty"));
        root.append(&content);

        let model = Self {
            library_tree_handle,
            grouping_controls,
            grouping_bar,
            content,
            empty,
            choose_folder,
            has_items: false,
            tree_empty: true,
            welcome_shown: false,
            failed_to_open: false,
            tag_editor: Rc::new(RefCell::new(None)),
            watch_folders: None,
        };
        ComponentParts { model, widgets: () }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, root: &Self::Root) {
        let parent = root.root().and_downcast::<gtk::Window>();
        match message {
            LibraryPanelInput::SetLibraryTree { tree, has_items } => {
                self.tree_empty = tree.level0.is_empty();
                self.has_items = has_items;
                self.library_tree_handle.set_tree(tree);
                self.show_empty();
            }
            LibraryPanelInput::SetWelcomeShown(shown) => {
                self.welcome_shown = shown;
                self.show_empty();
            }
            LibraryPanelInput::SetLibraryOpen(open) => {
                self.failed_to_open = !open;
                self.show_empty();
            }
            LibraryPanelInput::SetGrouping(grouping) => {
                library_grouping_ui::select_grouping(&self.grouping_controls, &grouping);
            }
            LibraryPanelInput::EditTags(track) => {
                *self.tag_editor.borrow_mut() =
                    library_tag_editor::show_tag_editor(parent.as_ref(), &track, &sender);
            }
            LibraryPanelInput::MusicBrainzLookupResolved { track_id, found } => {
                // The answer may come after another song's editor opened.
                let mut open = self.tag_editor.borrow_mut();
                if let Some(editor) = open.take_if(|editor| editor.track_id() == track_id)
                    && editor.apply_musicbrainz_result(found)
                {
                    *open = Some(editor);
                }
            }
            LibraryPanelInput::ShowAddToPlaylistPicker {
                track_ids,
                playlists,
            } => {
                if let Some(win) = parent.as_ref() {
                    library_dialogs::show_add_to_playlist(win, &track_ids, &playlists, &sender);
                }
            }
            LibraryPanelInput::ShowManageFolders(folders) => {
                if let Some(win) = parent.as_ref() {
                    self.watch_folders =
                        Some(library_io::show_manage_folders(win, &folders, &sender));
                }
            }
            LibraryPanelInput::WatchFolderRemoved { id, removed } => {
                if let Some(folders) = &self.watch_folders {
                    folders.removal_ended(id, removed);
                }
            }
        }
    }
}

impl LibraryPanel {
    /// Show the tree, or say why it is empty: no music yet, or none that
    /// matches the filter.
    fn show_empty(&self) {
        self.grouping_bar.set_visible(self.has_items);
        if !self.tree_empty {
            self.content.set_visible_child_name("tree");
            return;
        }
        // The welcome beside offers the folder; this column only says where
        // the songs will be.
        self.choose_folder
            .set_visible(!self.has_items && !self.welcome_shown && !self.failed_to_open);
        if self.failed_to_open {
            self.empty
                .set_title(&i18n("The Library Could Not Be Opened"));
            self.empty.set_description(Some(&i18n(
                "Press Retry to try again. Your music files are not affected.",
            )));
        } else if self.has_items {
            self.empty.set_title(&i18n("No Songs Match"));
            // The date filter hides songs too, and new words alone would not
            // bring them back.
            let hint = if AgeFilter::from_index(self.grouping_controls.age.selected())
                == AgeFilter::AllTime
            {
                i18n("Try other words in the filter.")
            } else {
                i18n("Try other words, or a longer period in the date filter.")
            };
            self.empty.set_description(Some(&hint));
        } else if self.welcome_shown {
            // The welcome beside may already count songs on disk: say where
            // they will show, not that there are none.
            self.empty.set_title(&i18n("Your Songs Will Show Here"));
            self.empty
                .set_description(Some(&i18n("Once you choose your music folder.")));
        } else {
            self.empty.set_title(&i18n("No Music Yet"));
            self.empty.set_description(Some(&i18n(
                "Songs from the folders you choose appear here.",
            )));
        }
        self.content.set_visible_child_name("empty");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::browser_node::{BrowserNode, BrowserNodeKind};
    use crate::audio::ui::library_tree::LibraryTreeNode;
    use relm4::ComponentController;

    /// "Alice" with her album, whose songs have `artist` in their tags.
    fn tree(others: &[&str], artist: &str) -> LibraryTreeSnapshot {
        let node = |kind, key: &str, secondary: &str, children| LibraryTreeNode {
            kind,
            label: key.to_owned(),
            key: key.to_owned(),
            secondary: secondary.to_owned(),
            children,
            ..LibraryTreeNode::default()
        };
        let song = |key| node(BrowserNodeKind::File, key, artist, Vec::new());
        let album = |artist| {
            let songs = vec![song("/a.flac"), song("/b.flac")];
            node(BrowserNodeKind::Album, "Debut", artist, songs)
        };
        let artists = others.iter().chain(&["Alice"]);
        LibraryTreeSnapshot {
            level0: artists
                .map(|name| node(BrowserNodeKind::Artist, name, "", vec![album(name)]))
                .collect(),
        }
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn refreshed_tree_keeps_open_and_selected_rows() {
        gtk::init().expect("isolated GTK session");
        adw::init().expect("libadwaita");
        let panel = LibraryPanel::builder().launch(()).detach();
        let window = gtk::Window::builder().child(panel.widget()).build();
        let handle = |tree| panel.model().library_tree_handle.set_tree(tree);
        let view = {
            handle(tree(&[], "1"));
            panel.model().library_tree_handle.view()
        };
        panel.model().content.set_visible_child_name("tree");
        window.present();
        let model = view.model().expect("tree model");
        let row = |position| {
            model
                .item(position)
                .and_downcast::<gtk::TreeListRow>()
                .expect("tree row")
        };
        let shown = || -> Vec<String> {
            (0..model.n_items())
                .filter_map(|position| row(position).item().and_downcast::<BrowserNode>())
                .map(|node| node.key())
                .collect()
        };
        row(0).set_expanded(true);
        row(1).set_expanded(true);
        assert_eq!(shown(), ["Alice", "Debut", "/a.flac", "/b.flac"]);
        model.select_item(3, true);
        view.scroll_to(3, gtk::ListScrollFlags::FOCUS);
        assert!(view.is_focus());

        handle(tree(&["Aaron"], "2"));

        assert_eq!(shown(), ["Aaron", "Alice", "Debut", "/a.flac", "/b.flac"]);
        let selected = model.selection();
        assert_eq!((selected.size(), selected.minimum()), (1, 4));
        assert_eq!(view.cursor(), Some(4));
        window.destroy();
    }

    /// Guards: regression: a scan's end took the list back to the focused row
    /// from where the person had scrolled.
    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn refreshed_tree_stays_where_it_was_scrolled() {
        gtk::init().expect("isolated GTK session");
        adw::init().expect("libadwaita");
        let panel = LibraryPanel::builder().launch(()).detach();
        let window = gtk::Window::builder()
            .child(panel.widget())
            .default_width(400)
            .default_height(400)
            .build();
        let artists: Vec<String> = (0..60).map(|index| format!("Artist {index:02}")).collect();
        let artists: Vec<&str> = artists.iter().map(String::as_str).collect();
        let handle = |tree| panel.model().library_tree_handle.set_tree(tree);
        handle(tree(&artists, "1"));
        let view = panel.model().library_tree_handle.view();
        panel.model().content.set_visible_child_name("tree");
        window.present();
        let settle = || {
            let until = std::time::Instant::now() + std::time::Duration::from_millis(500);
            while std::time::Instant::now() < until {
                gtk::glib::MainContext::default().iteration(false);
            }
        };
        settle();
        view.scroll_to(1, gtk::ListScrollFlags::FOCUS);
        let scrolled = view.vadjustment().expect("scrolled view");
        scrolled.set_value(900.0);
        settle();
        assert!((scrolled.value() - 900.0).abs() < 1.0);

        handle(tree(&artists, "2"));
        settle();

        assert!(
            (scrolled.value() - 900.0).abs() < 1.0,
            "{}",
            scrolled.value()
        );
        assert_eq!(view.cursor(), Some(1));
        assert!(view.is_focus());
        window.destroy();
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn lookup_answer_fills_only_its_own_song() {
        gtk::init().expect("isolated GTK session");
        adw::init().expect("libadwaita");
        let panel = LibraryPanel::builder().launch(()).detach();
        let window = big_media_widgets::layout::secondary_window::secondary_window(|builder| {
            builder
                .default_width(1000)
                .default_height(700)
                .content(panel.widget())
        });
        window.present();
        let settle = || {
            let until = std::time::Instant::now() + std::time::Duration::from_millis(700);
            while std::time::Instant::now() < until {
                gtk::glib::MainContext::default().iteration(false);
            }
        };
        let open = Track {
            id: 2,
            artist: Some("Alice".into()),
            ..Track::new_external_path("/music/open.flac")
        };
        panel.emit(LibraryPanelInput::EditTags(Box::new(open)));
        settle();
        let genre = || {
            big_gtk_kit::widget_tree::descendants(&window)
                .filter_map(|widget| widget.downcast::<adw::EntryRow>().ok())
                .find(|row| row.title() == i18n("Genre"))
                .expect("genre field")
                .text()
        };
        let answer = |track_id, genre: &str| {
            panel.emit(LibraryPanelInput::MusicBrainzLookupResolved {
                track_id,
                found: Ok(Some(crate::library::musicbrainz::MbMetadata {
                    genre: Some(genre.into()),
                    ..Default::default()
                })),
            });
            settle();
        };
        answer(1, "Polka");
        assert_eq!(genre(), "");
        answer(2, "Samba");
        assert_eq!(genre(), "Samba");
        window.destroy();
    }
}
