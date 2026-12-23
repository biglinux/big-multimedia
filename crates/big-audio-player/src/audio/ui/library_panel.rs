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
use crate::audio::ui::library_tree::{self, LibraryTreeHandle, LibraryTreeSnapshot};
use crate::audio::ui::{library_dialogs, library_grouping_ui, library_io, library_tag_editor};
use crate::db::models::{Track, WatchFolder};
use crate::i18n::i18n;
use crate::library::tags::TagField;

fn should_clear_tag_editor_handle(
    editor_track_id: i64,
    resolved_track_id: i64,
    was_result_applied: bool,
) -> bool {
    editor_track_id == resolved_track_id && !was_result_applied
}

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
    EditTags(Track),
    /// Push the MusicBrainz lookup result into the currently open tag editor.
    MusicBrainzLookupResolved {
        /// Track DB id the lookup was requested for.
        track_id: i64,
        /// Returned MusicBrainz fields, or `None` if no confident match exists.
        metadata: Option<crate::library::musicbrainz::MbMetadata>,
    },
    /// Open the add-to-playlist picker (shell resolved the playlist list).
    ShowAddToPlaylistPicker {
        /// Track to add.
        track: Track,
        /// `(id, name)` of existing playlists.
        playlists: Vec<(i64, String)>,
    },
    /// Open the watch-folder manager (shell resolved the folder list).
    ShowManageFolders(Vec<WatchFolder>),
    /// Whether the queue shows the first-run welcome, which then speaks for
    /// an empty library too.
    SetWelcomeShown(bool),
    /// Whether the library database could be opened.
    SetLibraryOpen(bool),
}

/// Intents the library panel emits for the shell to act on.
#[derive(Debug)]
pub enum LibraryPanelOutput {
    /// Play a track from the tree's menu (shell adds it to the queue + plays).
    PlayTrack(Track),
    /// Append a track to the queue (Add to Queue).
    EnqueueTrack(Track),
    /// Show the "add to playlist" dialog for a track (shell owns the dialog).
    ShowAddToPlaylist(Track),
    /// Reveal a file in the desktop file manager.
    RevealInFileManager(String),
    /// A library tree node was activated; the shell queues its tracks.
    NodeSelected {
        /// `BrowserNodeKind as u32`.
        kind: u32,
        /// DB filter value.
        key: String,
        /// Tab-joined secondary payload (leaf metadata / album-artist).
        secondary: String,
        /// `TreeListRow::depth()`.
        depth: u32,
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
    },
    /// MusicBrainz lookup request (advisory; fills empty fields only).
    MusicBrainzLookup(Track),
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
    /// Add a track to an existing playlist.
    AddTrackToPlaylist {
        /// Track DB id.
        track_id: i64,
        /// Playlist DB id.
        playlist_id: i64,
    },
    /// Create a new playlist seeded with one track.
    CreatePlaylistWithTrack {
        /// New playlist name.
        name: String,
        /// Track DB id.
        track_id: i64,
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
            LibraryPanelInput::MusicBrainzLookupResolved { track_id, metadata } => {
                let should_clear = self.tag_editor.borrow().as_ref().is_some_and(|editor| {
                    let editor_track_id = editor.track_id();
                    let was_result_applied = editor.apply_musicbrainz_result(metadata);
                    should_clear_tag_editor_handle(editor_track_id, track_id, was_result_applied)
                });
                if should_clear {
                    self.tag_editor.borrow_mut().take();
                }
            }
            LibraryPanelInput::ShowAddToPlaylistPicker { track, playlists } => {
                if let Some(win) = parent.as_ref() {
                    library_dialogs::show_add_to_playlist(win, &track, &playlists, &sender);
                }
            }
            LibraryPanelInput::ShowManageFolders(folders) => {
                if let Some(win) = parent.as_ref() {
                    library_io::show_manage_folders(win, &folders, &sender);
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

    #[test]
    fn stale_editor_handle_clears_on_match() {
        assert!(should_clear_tag_editor_handle(42, 42, false));
        assert!(!should_clear_tag_editor_handle(42, 7, false));
        assert!(!should_clear_tag_editor_handle(42, 42, true));
    }
}
