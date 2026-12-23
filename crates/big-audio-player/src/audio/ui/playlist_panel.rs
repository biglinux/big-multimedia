//! App-local Relm4 playlist/queue panel (push-model).
//!
//! The queue is shell-owned: this component renders `SetQueue`/`SetPlaying`
//! snapshots and emits intents (`JumpTo`/`RemoveTracks`/`RateTrack`). Data
//! changes splice the backing `ListStore` in place, only where they differ.
//! The playing track matches by OBJECT IDENTITY so duplicate tracks in the
//! queue light independently.
//!
//! The rows are a drawn `track_list` view: a heading sorts the queue itself,
//! stars rate, the row's button removes, and a drag reorders or adds files.
//! Saved-playlist load, smart playlists, and import/export belong to the
//! LIBRARY panel; queue mutation + undo stay shell-side.

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use relm4::{Component, ComponentParts, ComponentSender};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use big_media_app::mpris::PlaybackStatus;
use big_media_widgets::layout::toolbar_pane::{BigToolbarPane, BigToolbarPaneSpec};

use crate::audio::ui::track_list::{Behavior, Columns, ListEvent, TrackList, press_star, track_of};
use crate::audio::ui::{
    playlist_chrome, playlist_interactions, track_count_duration_text, track_count_text,
};
use crate::db::models::Track;
use crate::i18n::{i18n, ni18n};
use big_media_components::time::duration_hm;

/// Style class of the queue's list, by which its shortcuts tell it focused too.
pub(super) const QUEUE_LIST_CLASS: &str = "playlist-view";

fn playlist_track_objects(tracks: &[Track]) -> Vec<glib::Object> {
    tracks
        .iter()
        .map(|track| glib::BoxedAnyObject::new(track.clone()).upcast())
        .collect()
}

fn is_current_indicator_track(
    current_track_identity: Option<&glib::Object>,
    track_identity: &glib::Object,
) -> bool {
    is_current_indicator_identity_match(
        current_track_identity.is_some(),
        current_track_identity == Some(track_identity),
    )
}

fn is_current_indicator_identity_match(
    has_current_track_identity: bool,
    is_same_track_identity: bool,
) -> bool {
    has_current_track_identity && is_same_track_identity
}

/// The row to bring on screen before the playing one when the list scrolls
/// down to it, so what comes next shows too.
fn look_ahead(track_count: u32, playing: u32) -> u32 {
    playing.saturating_add(3).min(track_count.saturating_sub(1))
}

/// Scroll `view` to the playing row, with what comes next. `false` for a row
/// just added, which has no place until the view is laid out again.
fn show_playing(view: &big_item_view::ItemView, playing: u32) -> bool {
    let Some(row) = view.item_rect(playing) else {
        return false;
    };
    let below = row.y() + row.height() > view.height() as f32;
    if row.y() >= 0.0 && below {
        let rows = view.model().map_or(0, |rows| rows.n_items());
        view.scroll_to(look_ahead(rows, playing), gtk::ListScrollFlags::NONE);
    }
    // Moves nothing when the rows ahead left it on screen.
    view.scroll_to(playing, gtk::ListScrollFlags::NONE);
    true
}

/// The queue's order once the `selected` rows moved one place up, or down:
/// each new row's old position. A selected row at the end, or against one
/// that could not move, stays; `None` when all of them did.
fn moved_order(selected: &[bool], down: bool) -> Option<Vec<usize>> {
    let count = selected.len();
    let mut rows: Vec<(usize, bool)> = selected.iter().copied().enumerate().collect();
    // A move up is a move down of the list read backwards.
    if !down {
        rows.reverse();
    }
    let mut moved = false;
    for row in (1..count).rev() {
        if rows[row - 1].1 && !rows[row].1 {
            rows.swap(row - 1, row);
            moved = true;
        }
    }
    if !down {
        rows.reverse();
    }
    moved.then(|| rows.into_iter().map(|(row, _)| row).collect())
}

fn insert_tracks_position(requested_position: usize, existing_count: u32) -> u32 {
    (requested_position as u32).min(existing_count)
}

fn should_refresh_empty_placeholder(track_count: u32) -> bool {
    track_count == 0
}

/// How many rows the store and a new snapshot share at the start and at the
/// end. `same(row, track)` compares one stored row with a snapshot track.
fn shared_ends(
    rows: usize,
    tracks: &[Track],
    same: impl Fn(usize, &Track) -> bool,
) -> (usize, usize) {
    let start = tracks
        .iter()
        .take(rows)
        .enumerate()
        .take_while(|(row, track)| same(*row, track))
        .count();
    let end = (1..=rows.min(tracks.len()) - start)
        .take_while(|&back| same(rows - back, &tracks[tracks.len() - back]))
        .count();
    (start, end)
}

/// Whether `tracks` is the stored `rows` without the `gone` ones.
/// `same(row, track)` compares one stored row with a snapshot track.
fn is_rows_without(
    rows: usize,
    gone: impl Fn(usize) -> bool,
    tracks: &[Track],
    same: impl Fn(usize, &Track) -> bool,
) -> bool {
    let mut kept = (0..rows).filter(|row| !gone(*row));
    tracks
        .iter()
        .all(|track| kept.next().is_some_and(|row| same(row, track)))
        && kept.next().is_none()
}

fn should_remove_queue_row(index: usize, track_count: u32) -> bool {
    (index as u32) < track_count
}

/// The queue's title: its playlist's name or "Queue" while empty, else how
/// many songs (episodes in the podcast queue) and how long.
fn playlist_header_label(
    track_count: u32,
    total_secs: f64,
    playlist_name: &str,
    podcasts: bool,
) -> String {
    if track_count == 0 {
        if playlist_name.is_empty() {
            i18n("Queue")
        } else {
            playlist_name.to_string()
        }
    } else if podcasts {
        let count = u64::from(track_count);
        let text = if total_secs >= 1.0 {
            ni18n(
                "{count} episode · {duration}",
                "{count} episodes · {duration}",
                count,
            )
        } else {
            ni18n("{count} episode", "{count} episodes", count)
        };
        text.replace("{count}", &count.to_string())
            .replace("{duration}", &duration_hm(total_secs))
    } else if total_secs >= 1.0 {
        track_count_duration_text(u64::from(track_count), total_secs)
    } else {
        track_count_text(u64::from(track_count))
    }
}

/// Messages the shell pushes into the playlist panel.
#[derive(Debug)]
pub enum PlaylistPanelInput {
    /// Full queue snapshot (initial load, or after a mutation the shell applied).
    SetQueue {
        /// Ordered queue tracks.
        tracks: Vec<Track>,
        /// Index of the currently-playing track, if any.
        current_idx: Option<usize>,
        /// Active saved-playlist name (empty = ad-hoc queue).
        playlist_name: String,
        /// The queue holds podcast episodes, not music.
        podcasts: bool,
        /// The last [`PlaylistPanelOutput::MoveRows`] these tracks include.
        moves: u64,
    },
    /// Incremental append (fast path; avoids a full `SetQueue`).
    AppendTracks(Vec<Track>),
    /// Incremental insert at a queue position.
    InsertTracksAt {
        /// Insert position.
        pos: usize,
        /// Tracks to insert.
        tracks: Vec<Track>,
    },
    /// Incremental single-row removal.
    RemoveRow(usize),
    /// Current-track changed (track-identity re-light; no rebuild).
    SetPlaying {
        /// New current index, if any.
        idx: Option<usize>,
        /// How it plays; `Stopped` shows no marker.
        playback: PlaybackStatus,
    },
    /// Scroll the current row into view, unless it is.
    ScrollToCurrent {
        /// Current index to scroll to.
        idx: usize,
    },
    /// Select every row (Ctrl+A).
    SelectAll,
    /// Move the selected rows one place (Alt+Up, Alt+Down).
    MoveSelected {
        /// Towards the end of the queue.
        down: bool,
    },
    /// Active saved-playlist name changed.
    SetPlaylistName(String),
    /// Whether the library has any tracks; picks the empty-queue placeholder
    /// (drop hint vs. first-run welcome).
    SetLibraryHasItems(bool),
    /// The music folder the first-run welcome offers, once it has been read.
    SetFoundMusic(Option<FoundMusic>),
    /// Restore the saved column layout, pushed by the shell at construction.
    /// Suppresses the persist echo while applying.
    ApplyColumnLayout(String),
    /// Restoring the saved queue ended, read or not: an empty queue is final.
    QueueRestored {
        /// Whether the library database could be opened.
        library_open: bool,
    },
    /// A podcast feed is being fetched: the list shows loading until false.
    LoadingEpisodes(bool),
}

/// Intents the playlist panel emits for the shell to act on.
#[derive(Debug)]
pub enum PlaylistPanelOutput {
    /// Play the queue track at `index` (row activated).
    JumpTo {
        /// Queue index to jump to.
        index: usize,
    },
    /// Remove the queue tracks at these indices, in any order.
    RemoveTracks {
        /// Queue indices; repeats are removed once.
        indices: Vec<usize>,
    },
    /// Move a queue track (single-source row reorder via drag).
    ReorderTrack {
        /// Source queue index.
        from: usize,
        /// Destination queue index.
        to: usize,
    },
    /// The person sorted by a column header: the shell gives the queue this
    /// order and records undo.
    CommitOrder {
        /// The queue position of each row, in the new order.
        order: Vec<usize>,
    },
    /// The person moved the selected rows one place, and the list shows it
    /// already. The shell gives the queue this order and answers with a
    /// [`PlaylistPanelInput::SetQueue`] naming `number`.
    MoveRows {
        /// The queue position of each row, in the new order.
        order: Vec<usize>,
        /// How many such moves there have been, this one included.
        number: u64,
        /// It moves on the rows the last one moved, so both undo together.
        continues: bool,
    },
    /// Persist a new rating for a library track.
    RateTrack {
        /// Track DB id.
        id: i64,
        /// 1 to 5 stars, or 0 for none.
        rating: i32,
    },
    /// Show the track-info dialog (shell owns the dialog + metadata).
    ShowTrackInfo(Box<Track>),
    /// Show the "add to playlist" dialog for a track by path.
    ShowAddToPlaylistDialog(String),
    /// Reveal a file in the desktop file manager.
    RevealInFileManager(String),
    /// Download podcast episodes as `(url, title)` pairs (HTTP entries only).
    DownloadEpisodes(Vec<(String, String)>),
    /// Delete tracks from disk (trash or permanent); shell does the fs delete,
    /// queue removal, DB delete, undo, save, and library rebuild.
    DeleteTracksFromStorage {
        /// `(queue_index, track)` pairs to delete.
        items: Vec<(usize, Track)>,
        /// `true` = permanent (skip trash).
        permanent: bool,
    },
    /// Launch the external converter on these file paths.
    ConvertTracks(Vec<String>),
    /// Clear the queue (toolbar). `with_undo` records an undo snapshot.
    ClearQueue {
        /// Whether the user already confirmed (toolbar clear is immediate+undoable).
        confirmed: bool,
        /// Push an undo snapshot before clearing.
        with_undo: bool,
    },
    /// Drop duplicate queue entries (toolbar).
    RemoveDuplicates,
    /// Save the current queue as a playlist (shell asks its name).
    SaveQueueAsPlaylist,
    /// External file paths dropped onto the queue at `insert_pos` (append when
    /// it equals the queue length). The shell resolves paths → tracks (DB),
    /// inserts, autoplays if idle, records undo, and persists.
    DropPaths {
        /// Queue index to insert at.
        insert_pos: usize,
        /// Dropped filesystem paths.
        paths: Vec<String>,
    },
    /// First-run "Open Files" picker chose audio files; shell imports + plays.
    OpenFiles(Vec<String>),
    /// The first-run welcome chose this folder for the library.
    AddMusicFolder(PathBuf),
    /// Show this sidebar page (`"radio"`, `"podcast"`).
    ShowTab(&'static str),
    /// Queue every library track the sidebar lists and play the first.
    PlayAll,
    /// The first-run welcome appeared or left; it speaks for an empty
    /// library while it shows.
    WelcomeShown(bool),
    /// Persist the queue's column layout (widths, order, hidden columns); the
    /// shell writes the settings key.
    PersistColumnLayout(String),
}

/// The person's music folder and how many audio files it holds.
#[derive(Clone, Debug)]
pub struct FoundMusic {
    /// The music folder `user-dirs.dirs` names, else `~/Music`.
    pub folder: PathBuf,
    /// Audio files found under it.
    pub songs: u64,
}

/// What the shell shares with the panel.
pub struct PlaylistPanelInit {
    /// The window's split view, whose folded sidebar the title row reopens.
    pub split_view: adw::OverlaySplitView,
    /// The lyrics split: the panel puts its list at the end of it, so the
    /// title row stays above both.
    pub lyrics_paned: gtk::Paned,
}

/// Relm4 playlist/queue panel component.
pub struct PlaylistPanel {
    store: gio::ListStore,
    selection: gtk::MultiSelection,
    list: TrackList,
    /// Scroll area of the list; holds the empty-state widget instead while the
    /// queue is empty (the view is put back, never rebuilt).
    scroll: gtk::ScrolledWindow,
    /// Toolbar header label: playlist name when empty, "N tracks · duration"
    /// when the queue has items.
    header_label: gtk::Label,
    /// The currently-playing store object (identity target for the emphasis).
    current_track_identity: Rc<RefCell<Option<glib::Object>>>,
    /// How the current track plays.
    playback: Rc<Cell<PlaybackStatus>>,
    /// Active saved-playlist name (shown in the toolbar header when the queue
    /// is empty).
    playlist_name: String,
    /// Library-has-tracks flag; picks the empty-queue placeholder variant.
    library_has_items: bool,
    /// The library database could not be opened.
    library_failed: bool,
    /// The music folder the welcome offers; `None` until read or when absent.
    found_music: Option<FoundMusic>,
    /// The window's split view; the welcome offers Radio and Podcasts while
    /// its sidebar, which holds them, is hidden.
    split_view: glib::WeakRef<adw::OverlaySplitView>,
    /// The first-run welcome is on screen, as last told to the shell.
    welcome_shown: Cell<bool>,
    /// The queue holds podcast episodes; picks the empty-queue placeholder.
    podcasts: bool,
    /// Until the saved queue arrives, an empty queue shows loading instead.
    restoring: bool,
    /// A podcast feed is being fetched; the list shows loading instead.
    loading_episodes: bool,
    /// Moves of the selected rows told to the shell. A queue that lacks one is
    /// older than what the list shows.
    moves: Cell<u64>,
    /// The rows the last move left selected.
    moved: RefCell<gtk::Bitset>,
    /// The main menu's queue actions: save, remove duplicates, clear.
    queue_actions: gio::SimpleActionGroup,
}

impl PlaylistPanel {
    /// Wrap queue tracks as the `BoxedAnyObject`s the store holds.
    fn to_objects(tracks: &[Track]) -> Vec<glib::Object> {
        playlist_track_objects(tracks)
    }

    /// Scroll the current row into view, unless it is. The selection is the
    /// person's: Delete acts on it, so it never moves to what plays.
    fn scroll_to(&self, idx: usize) {
        let playing = idx as u32;
        if playing >= self.store.n_items() || show_playing(&self.list.view, playing) {
            return;
        }
        let store = self.store.downgrade();
        self.list.view.add_tick_callback(move |view, _| {
            let queued = store.upgrade().is_some_and(|rows| playing < rows.n_items());
            if queued && !show_playing(view, playing) {
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });
    }

    /// Move the selected rows one place and tell the shell. The rows move here
    /// first, so the next press acts on the order the person sees.
    fn move_selected(&self, down: bool, sender: &ComponentSender<Self>) {
        let count = self.store.n_items();
        let selection = self.selection.selection();
        let selected: Vec<bool> = (0..count).map(|row| selection.contains(row)).collect();
        let Some(order) = moved_order(&selected, down) else {
            return;
        };
        let view = &self.list.view;
        let cursor = view
            .cursor()
            .and_then(|cursor| order.iter().position(|&from| from == cursor as usize));
        let in_place = |(row, from): (usize, &usize)| row == *from;
        let start = order.iter().enumerate().take_while(|&at| in_place(at));
        let start = start.count();
        let end = order.iter().enumerate().rev();
        let end = order.len() - end.take_while(|&at| in_place(at)).count();
        let rows: Vec<glib::Object> = order[start..end]
            .iter()
            .filter_map(|&from| self.store.item(from as u32))
            .collect();
        self.store.splice(start as u32, (end - start) as u32, &rows);

        let moved = gtk::Bitset::new_empty();
        for (row, _) in order
            .iter()
            .enumerate()
            .filter(|&(_, &from)| selected[from])
        {
            moved.add(row as u32);
        }
        let every_row = gtk::Bitset::new_range(0, count);
        self.selection.set_selection(&moved, &every_row);
        let edge = if down {
            moved.maximum()
        } else {
            moved.minimum()
        };
        if view.has_focus() {
            let cursor = cursor.map_or(edge, |row| row as u32);
            view.scroll_to(cursor, gtk::ListScrollFlags::FOCUS);
        }
        view.scroll_to(edge, gtk::ListScrollFlags::NONE);
        let number = self.moves.get() + 1;
        self.moves.set(number);
        let continues = self.moved.replace(moved).equals(&selection);
        let _ = sender.output(PlaylistPanelOutput::MoveRows {
            order,
            number,
            continues,
        });
    }

    /// Show `tracks`, replacing only the rows that differ, so GTK keeps the
    /// other widgets. When the selected rows are what went, select the next.
    fn show_tracks(&self, tracks: &[Track]) {
        let rows = self.store.n_items() as usize;
        let same = |row: usize, track: &Track| {
            self.store
                .item(row as u32)
                .is_some_and(|item| track_of(&item).is_some_and(|stored| *stored == *track))
        };
        let (start, end) = shared_ends(rows, tracks, same);
        let selected = self.selection.selection();
        let removed_selection = tracks.len() < rows
            && !selected.is_empty()
            && is_rows_without(rows, |row| selected.contains(row as u32), tracks, same);
        let next = selected
            .minimum()
            .min((tracks.len() as u32).saturating_sub(1));

        let objects = Self::to_objects(&tracks[start..tracks.len() - end]);
        let removed = rows - start - end;
        if removed > 0 || !objects.is_empty() {
            self.store.splice(start as u32, removed as u32, &objects);
        }
        if removed_selection && !tracks.is_empty() {
            let mut flags = gtk::ListScrollFlags::SELECT;
            // The arrow keys go on from there too.
            flags.set(gtk::ListScrollFlags::FOCUS, self.list.view.has_focus());
            self.list.view.scroll_to(next, flags);
        }
    }

    /// Refresh the toolbar header: the playlist name (or "Playlist") when the
    /// queue is empty, otherwise "N tracks · total duration".
    fn update_header(&self) {
        let count = self.store.n_items();
        let total_secs: f64 = (0..count)
            .filter_map(|i| self.store.item(i))
            .filter_map(|item| track_of(&item).map(|track| track.duration_secs))
            .sum();
        self.header_label.set_label(&playlist_header_label(
            count,
            total_secs,
            &self.playlist_name,
            self.podcasts,
        ));
    }

    /// Show the empty-state placeholder when the queue is empty, otherwise
    /// (re)attach the list. The view is reattached, never rebuilt.
    fn refresh_empty_state(&self, sender: &ComponentSender<Self>) {
        let empty = self.store.n_items() == 0;
        self.list
            .header
            .set_visible(!empty && !self.loading_episodes);
        // The welcome names what comes next; a "Playlist" title over it names
        // a list that does not exist yet.
        let welcome = empty
            && !self.restoring
            && !self.loading_episodes
            && !self.podcasts
            && !self.library_has_items
            && !self.library_failed;
        self.header_label.set_visible(!welcome);
        if self.welcome_shown.replace(welcome) != welcome {
            let _ = sender.output(PlaylistPanelOutput::WelcomeShown(welcome));
        }
        for name in self.queue_actions.list_actions() {
            if let Some(action) = self
                .queue_actions
                .lookup_action(&name)
                .and_downcast::<gio::SimpleAction>()
            {
                action.set_enabled(!empty);
            }
        }
        if self.loading_episodes || (empty && self.restoring) {
            let title = if self.loading_episodes {
                i18n("Loading episodes…")
            } else {
                i18n("Loading…")
            };
            let loading = adw::StatusPage::builder()
                .title(title)
                .vexpand(true)
                .build();
            loading.set_paintable(Some(&adw::SpinnerPaintable::new(Some(&loading))));
            self.scroll.set_child(Some(&loading));
        } else if empty {
            let placeholder = playlist_chrome::build_empty_state(
                self.podcasts,
                self.library_failed,
                self.library_has_items,
                self.found_music.as_ref(),
                self.split_view.upgrade().as_ref(),
                sender,
            );
            self.scroll.set_child(Some(&placeholder));
        } else {
            let view: gtk::Widget = self.list.view.clone().upcast();
            if self.scroll.child().as_ref() != Some(&view) {
                self.scroll.set_child(Some(&self.list.view));
            }
        }
    }

    /// `(queue index, track)` for every selected row.
    fn selected_tracks(
        store: &gio::ListStore,
        selection: &gtk::MultiSelection,
    ) -> Vec<(usize, Track)> {
        let bitset = selection.selection();
        (0..bitset.size())
            .map(|nth| bitset.nth(nth as u32))
            .filter_map(|position| {
                let item = store.item(position)?;
                Some((position as usize, track_of(&item)?.clone()))
            })
            .collect()
    }
}

/// Queue behavior: identity emphasis, single-row reorder drags, and drops of
/// that row or of files from outside.
fn queue_behavior(
    store: &gio::ListStore,
    selection: &gtk::MultiSelection,
    current: &Rc<RefCell<Option<glib::Object>>>,
    playback: &Rc<Cell<PlaybackStatus>>,
    sender: &ComponentSender<PlaylistPanel>,
) -> Behavior {
    let current = Rc::clone(current);
    let playback = Rc::clone(playback);
    let selection_weak = selection.downgrade();
    let (store_weak, out) = (store.downgrade(), sender.clone());
    Behavior {
        playback: Box::new(move |item, _| {
            if is_current_indicator_track(current.borrow().as_ref(), item) {
                playback.get()
            } else {
                PlaybackStatus::Stopped
            }
        }),
        // Multi-row reorder is left out: where several rows land is ambiguous.
        drag: Some(Box::new(move |positions| {
            let selection = selection_weak.upgrade()?;
            let [position] = positions else {
                return None;
            };
            (selection.selection().size() == 1)
                .then(|| gdk::ContentProvider::for_value(&i64::from(*position).to_value()))
        })),
        drop: Some(Box::new(move |target, value| {
            let Some(store) = store_weak.upgrade() else {
                return false;
            };
            let count = store.n_items() as usize;
            if let Ok(from) = value.get::<i64>() {
                let Some(from) = playlist_interactions::valid_reorder_source_index(from) else {
                    return false;
                };
                let to = target.map_or(count.saturating_sub(1), |at| at as usize);
                let _ = out.output(PlaylistPanelOutput::ReorderTrack { from, to });
                return true;
            }
            let Some(paths) = big_media_app::widgets::drop_text_paths(value) else {
                return false;
            };
            let insert_pos = target.map_or(count, |at| at as usize);
            let _ = out.output(PlaylistPanelOutput::DropPaths { insert_pos, paths });
            true
        })),
    }
}

impl Component for PlaylistPanel {
    type Init = PlaylistPanelInit;
    type Input = PlaylistPanelInput;
    type Output = PlaylistPanelOutput;
    type CommandOutput = ();
    type Root = adw::ToolbarView;
    type Widgets = ();

    fn init_root() -> Self::Root {
        BigToolbarPane::new(BigToolbarPaneSpec::new()).into_root()
    }

    fn init(
        init: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let PlaylistPanelInit {
            split_view,
            lyrics_paned,
        } = init;
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let selection = gtk::MultiSelection::new(Some(store.clone()));
        let current_track_identity: Rc<RefCell<Option<glib::Object>>> = Rc::new(RefCell::new(None));
        let playback = Rc::new(Cell::new(PlaybackStatus::Stopped));

        let list = {
            let behavior = queue_behavior(
                &store,
                &selection,
                &current_track_identity,
                &playback,
                &sender,
            );
            let (store, selection, out) =
                (store.downgrade(), selection.downgrade(), sender.clone());
            TrackList::new(Columns::queue(), behavior, &i18n("Queue"), move |event| {
                let (Some(store), Some(selection)) = (store.upgrade(), selection.upgrade()) else {
                    return;
                };
                on_list_event(&store, &selection, event, &out);
            })
        };
        list.set_model(&selection);
        list.view.set_drop_types(
            &[
                i64::static_type(),
                gdk::FileList::static_type(),
                gio::File::static_type(),
                String::static_type(),
            ],
            gdk::DragAction::COPY | gdk::DragAction::MOVE,
        );
        list.view.add_css_class(QUEUE_LIST_CLASS);

        // Row activation → JumpTo (shell loads + plays).
        {
            let out = sender.clone();
            list.view.connect_activate(move |_, position| {
                let _ = out.output(PlaylistPanelOutput::JumpTo {
                    index: position as usize,
                });
            });
        }
        playlist_interactions::wire_delete_key(&list.view, &selection, &sender);
        {
            let (store, selection, out) =
                (store.downgrade(), selection.downgrade(), sender.clone());
            list.view.connect_context_menu(move |view, position, x, y| {
                let (Some(store), Some(selection)) = (store.upgrade(), selection.upgrade()) else {
                    return;
                };
                // A press on an unselected row makes it the selection, so the
                // menu acts on what was pointed at.
                if position != gtk::INVALID_LIST_POSITION && !selection.is_selected(position) {
                    selection.select_item(position, true);
                }
                let selected = Self::selected_tracks(&store, &selection);
                if !selected.is_empty() {
                    playlist_interactions::show_track_context_menu(view, x, y, selected, &out);
                }
            });
        }

        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .child(&list.view)
            .build();
        let page = list.page(&scroll);

        let (toolbar, header_label, queue_actions) =
            playlist_chrome::build_toolbar(&sender, &split_view);
        root.add_top_bar(&toolbar);
        let content = gtk::Overlay::new();
        content.add_css_class("queue-content");
        content.set_child(Some(&page));
        // Over an empty queue a drag says what dropping does; over the list
        // the row it would land at says it instead.
        let drop_page = adw::StatusPage::builder()
            .icon_name("list-add-symbolic")
            .title(i18n("Drop to Play"))
            .css_classes(["drop-page"])
            .can_target(false)
            .visible(false)
            .build();
        content.add_overlay(&drop_page);
        {
            let motion = gtk::DropControllerMotion::new();
            let (page, store) = (drop_page.downgrade(), store.downgrade());
            motion.connect_enter(move |_, _, _| {
                if let (Some(page), Some(store)) = (page.upgrade(), store.upgrade()) {
                    page.set_visible(store.n_items() == 0);
                }
            });
            let page = drop_page.downgrade();
            motion.connect_leave(move |_| {
                if let Some(page) = page.upgrade() {
                    page.set_visible(false);
                }
            });
            content.add_controller(motion);
        }
        // Takes the files dropped where the list is not: its empty and
        // loading pages replace it, and the column header sits above it.
        {
            let (store, out) = (store.downgrade(), sender.clone());
            big_media_app::widgets::add_file_drop_target(&content, move |paths| {
                let Some(store) = store.upgrade() else {
                    return false;
                };
                let insert_pos = store.n_items() as usize;
                let _ = out.output(PlaylistPanelOutput::DropPaths { insert_pos, paths });
                true
            });
        }
        lyrics_paned.set_end_child(Some(&content));
        root.set_content(Some(&lyrics_paned));

        let model = Self {
            store,
            selection,
            list,
            scroll,
            header_label,
            current_track_identity,
            playback,
            playlist_name: String::new(),
            library_has_items: false,
            library_failed: false,
            found_music: None,
            split_view: split_view.downgrade(),
            welcome_shown: Cell::new(false),
            podcasts: false,
            restoring: true,
            loading_episodes: false,
            moves: Cell::new(0),
            moved: RefCell::new(gtk::Bitset::new_empty()),
            queue_actions,
        };
        // Empty queue at boot → show loading until the shell pushes the saved
        // queue or reports there is none.
        model.refresh_empty_state(&sender);
        model.update_header();

        ComponentParts { model, widgets: () }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            PlaylistPanelInput::SetQueue {
                tracks,
                current_idx,
                playlist_name,
                podcasts,
                moves,
            } => {
                // The shell answers each move, so the newer queue follows.
                if moves < self.moves.get() {
                    return;
                }
                self.playlist_name = playlist_name;
                self.podcasts = podcasts;
                let path_of = |identity: &Option<glib::Object>| {
                    let track = track_of(identity.as_ref()?)?;
                    Some(track.file_path.clone())
                };
                let before = path_of(&self.current_track_identity.borrow());
                self.show_tracks(&tracks);
                let current = current_idx.and_then(|i| self.store.item(i as u32));
                let moved_on = path_of(&current) != before;
                *self.current_track_identity.borrow_mut() = current;
                self.refresh_empty_state(&sender);
                self.update_header();
                self.list.view.refresh_all();
                if let Some(idx) = current_idx
                    && moved_on
                {
                    self.scroll_to(idx);
                }
            }
            PlaylistPanelInput::AppendTracks(tracks) => {
                let objects = Self::to_objects(&tracks);
                let n = self.store.n_items();
                self.store.splice(n, 0, &objects);
                self.refresh_empty_state(&sender);
                self.update_header();
            }
            PlaylistPanelInput::InsertTracksAt { pos, tracks } => {
                let objects = Self::to_objects(&tracks);
                let at = insert_tracks_position(pos, self.store.n_items());
                self.store.splice(at, 0, &objects);
                self.refresh_empty_state(&sender);
                self.update_header();
            }
            PlaylistPanelInput::RemoveRow(index) => {
                if should_remove_queue_row(index, self.store.n_items()) {
                    self.store.remove(index as u32);
                }
                self.refresh_empty_state(&sender);
                self.update_header();
            }
            PlaylistPanelInput::SetPlaying { idx, playback } => {
                *self.current_track_identity.borrow_mut() =
                    idx.and_then(|i| self.store.item(i as u32));
                self.playback.set(playback);
                self.list.view.refresh_all();
            }
            PlaylistPanelInput::ScrollToCurrent { idx } => self.scroll_to(idx),
            PlaylistPanelInput::SelectAll => {
                self.selection.select_all();
            }
            PlaylistPanelInput::MoveSelected { down } => self.move_selected(down, &sender),
            PlaylistPanelInput::SetPlaylistName(name) => {
                self.playlist_name = name;
                self.update_header();
            }
            PlaylistPanelInput::SetLibraryHasItems(has_items) => {
                self.library_has_items = has_items;
                // Refresh only matters while the placeholder is visible.
                if should_refresh_empty_placeholder(self.store.n_items()) {
                    self.refresh_empty_state(&sender);
                }
            }
            PlaylistPanelInput::SetFoundMusic(found) => {
                self.found_music = found;
                if should_refresh_empty_placeholder(self.store.n_items()) {
                    self.refresh_empty_state(&sender);
                }
            }
            PlaylistPanelInput::ApplyColumnLayout(spec) => self.list.apply_layout(&spec),
            PlaylistPanelInput::QueueRestored { library_open } => {
                self.restoring = false;
                self.library_failed = !library_open;
                self.refresh_empty_state(&sender);
            }
            PlaylistPanelInput::LoadingEpisodes(loading) => {
                self.loading_episodes = loading;
                self.refresh_empty_state(&sender);
            }
        }
    }
}

/// A heading, a star or a row's button pressed in the queue.
fn on_list_event(
    store: &gio::ListStore,
    selection: &gtk::MultiSelection,
    event: ListEvent,
    out: &ComponentSender<PlaylistPanel>,
) {
    match event {
        // The queue takes the order the heading asks for.
        ListEvent::Sorted(column, way) => {
            let items: Vec<glib::Object> =
                (0..store.n_items()).filter_map(|i| store.item(i)).collect();
            let tracks: Vec<_> = items.iter().filter_map(track_of).collect();
            let mut order: Vec<usize> = (0..tracks.len()).collect();
            order.sort_by(|&a, &b| {
                let by_column = column.compare(&tracks[a], &tracks[b]);
                if way == gtk::SortType::Descending {
                    by_column.reverse()
                } else {
                    by_column
                }
            });
            // Already in that order: nothing to undo or save.
            if !order.is_sorted() {
                let _ = out.output(PlaylistPanelOutput::CommitOrder { order });
            }
        }
        ListEvent::Layout(spec) => {
            let _ = out.output(PlaylistPanelOutput::PersistColumnLayout(spec));
        }
        ListEvent::Rate(position, star) => {
            if let Some((id, rating)) = press_star(store, position, star) {
                let _ = out.output(PlaylistPanelOutput::RateTrack { id, rating });
            }
        }
        ListEvent::Action(position) => {
            selection.unselect_all();
            let _ = out.output(PlaylistPanelOutput::RemoveTracks {
                indices: vec![position as usize],
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        insert_tracks_position, is_current_indicator_identity_match, look_ahead, moved_order,
        playlist_header_label, shared_ends, should_refresh_empty_placeholder,
        should_remove_queue_row,
    };
    #[cfg(not(miri))]
    use super::{is_current_indicator_track, playlist_track_objects};
    #[cfg(not(miri))]
    use crate::db::models::Track;
    #[cfg(not(miri))]
    use gtk::glib;
    #[cfg(not(miri))]
    use gtk::prelude::Cast;

    #[cfg(not(miri))]
    fn track(path: &str, title: &str, duration_secs: f64) -> Track {
        let mut track = Track::new_external_path_with_title(path, Some(title.to_string()));
        track.duration_secs = duration_secs;
        track
    }

    #[cfg(not(miri))]
    #[test]
    fn playlist_track_objects_preserve_ordered_tracks() {
        let tracks = [
            track("/music/one.flac", "One", 60.0),
            track("/music/two.flac", "Two", 120.0),
        ];

        let objects = playlist_track_objects(&tracks);
        let file_paths: Vec<String> = objects
            .iter()
            .map(|track_object| {
                track_object
                    .downcast_ref::<glib::BoxedAnyObject>()
                    .expect("playlist track object")
                    .borrow::<Track>()
                    .file_path
                    .clone()
            })
            .collect();

        assert_eq!(file_paths, ["/music/one.flac", "/music/two.flac"]);
    }

    #[test]
    fn indicator_needs_current_identity() {
        assert!(is_current_indicator_identity_match(true, true));
        assert!(!is_current_indicator_identity_match(true, false));
        assert!(!is_current_indicator_identity_match(false, true));
        assert!(!is_current_indicator_identity_match(false, false));
    }

    #[cfg(not(miri))]
    #[test]
    fn current_indicator_matches_exact_track_identity() {
        let current_track_identity: glib::Object =
            glib::BoxedAnyObject::new(track("/music/current.flac", "Current", 60.0)).upcast();
        let other_track_identity: glib::Object =
            glib::BoxedAnyObject::new(track("/music/other.flac", "Other", 60.0)).upcast();

        assert!(is_current_indicator_track(
            Some(&current_track_identity),
            &current_track_identity
        ));
        assert!(!is_current_indicator_track(
            Some(&current_track_identity),
            &other_track_identity
        ));
        assert!(!is_current_indicator_track(None, &current_track_identity));
    }

    #[test]
    fn scroll_target_looks_three_rows_ahead() {
        assert_eq!(look_ahead(10, 2), 5);
        assert_eq!(look_ahead(4, 2), 3);
    }

    #[test]
    fn selected_rows_move_one_place() {
        // The queue is "abcdef"; a capital letter is a selected row.
        let moved = |rows: &str, down: bool| {
            let selected: Vec<bool> = rows.chars().map(char::is_uppercase).collect();
            moved_order(&selected, down).map(|order| {
                order
                    .iter()
                    .map(|&from| char::from(rows.as_bytes()[from]))
                    .collect::<String>()
            })
        };
        for (rows, up, down) in [
            ("abCdef", Some("aCbdef"), Some("abdCef")),
            ("aBCdef", Some("BCadef"), Some("adBCef")),
            ("aBcDef", Some("BaDcef"), Some("acBeDf")),
            // At an end, what can still move does.
            ("AbcDef", Some("AbDcef"), Some("bAceDf")),
            ("ABcdeF", Some("ABcdFe"), Some("cABdeF")),
            ("Abcdef", None, Some("bAcdef")),
            ("abcdeF", Some("abcdFe"), None),
            ("ABCDEF", None, None),
            ("abcdef", None, None),
            ("", None, None),
        ] {
            assert_eq!(moved(rows, false).as_deref(), up, "{rows} up");
            assert_eq!(moved(rows, true).as_deref(), down, "{rows} down");
        }
    }

    #[test]
    fn insert_position_clamps_to_queue() {
        assert_eq!(insert_tracks_position(0, 3), 0);
        assert_eq!(insert_tracks_position(2, 3), 2);
        assert_eq!(insert_tracks_position(9, 3), 3);
    }

    #[test]
    fn empty_placeholder_refreshes_only_for_empty_queue() {
        assert!(should_refresh_empty_placeholder(0));
        assert!(!should_refresh_empty_placeholder(1));
    }

    #[test]
    fn remove_queue_row_accepts_only_existing_indices() {
        assert!(should_remove_queue_row(0, 1));
        assert!(should_remove_queue_row(2, 3));
        assert!(!should_remove_queue_row(3, 3));
    }

    #[test]
    fn header_label_uses_name_or_summary() {
        assert_eq!(playlist_header_label(0, 0.0, "", false), "Queue");
        assert_eq!(playlist_header_label(0, 0.0, "Road Mix", false), "Road Mix");

        assert_eq!(
            playlist_header_label(1, 40.0, "Road Mix", false),
            "1 track · 40 s"
        );
        assert_eq!(
            playlist_header_label(2, 125.0, "Road Mix", false),
            "2 tracks · 2 min"
        );
        assert_eq!(playlist_header_label(3, 0.0, "", false), "3 tracks");
        assert_eq!(
            playlist_header_label(2, 125.0, "", true),
            "2 episodes · 2 min"
        );
    }

    /// Guards: regression: the playing song was selected after every change,
    /// so a second Delete removed it.
    #[cfg(not(miri))]
    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn deleting_moves_the_selection_down() {
        use super::{PlaylistPanel, PlaylistPanelInit, PlaylistPanelInput};
        use gtk::prelude::SelectionModelExt;
        use relm4::{Component, ComponentController};

        gtk::init().unwrap();
        adw::init().unwrap();
        let panel = PlaylistPanel::builder()
            .launch(PlaylistPanelInit {
                split_view: adw::OverlaySplitView::new(),
                lyrics_paned: gtk::Paned::new(gtk::Orientation::Vertical),
            })
            .detach();
        let show = |names: &[&str], playing: &str| {
            panel.emit(PlaylistPanelInput::SetQueue {
                tracks: names.iter().map(|name| track(name, name, 1.0)).collect(),
                current_idx: names.iter().position(|name| *name == playing),
                playlist_name: String::new(),
                podcasts: false,
                moves: 0,
            });
            while glib::MainContext::default().iteration(false) {}
        };
        let select = |rows: std::ops::Range<u32>| {
            let selection = &panel.model().selection;
            selection.select_range(rows.start, rows.end - rows.start, true);
        };
        let selected = || {
            let model = panel.model();
            PlaylistPanel::selected_tracks(&model.store, &model.selection)
                .into_iter()
                .map(|(_, track)| track.file_path)
                .collect::<Vec<_>>()
        };

        show(&["a", "b", "c", "d", "e", "f"], "a");
        assert_eq!(selected(), [""; 0], "what plays is not selected");
        select(1..3);
        show(&["a", "d", "e", "f"], "a");
        assert_eq!(selected(), ["d"]);
        // The end of the list, and a change that is no removal of the selection.
        select(3..4);
        show(&["a", "d", "e"], "a");
        assert_eq!(selected(), ["e"]);
        show(&["a", "d", "e", "g"], "g");
        assert_eq!(selected(), ["e"]);
        show(&["a", "d", "g"], "g");
        assert_eq!(selected(), ["g"]);
        show(&["a", "d", "g", "h"], "a");
        panel.emit(PlaylistPanelInput::ScrollToCurrent { idx: 0 });
        while glib::MainContext::default().iteration(false) {}
        assert_eq!(selected(), ["g"]);
        show(&[], "");
        assert_eq!(selected(), [""; 0]);
    }

    #[cfg(not(miri))]
    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn added_playing_row_is_scrolled_to() {
        use super::{PlaylistPanel, PlaylistPanelInit, PlaylistPanelInput};
        use gtk::prelude::*;
        use relm4::{Component, ComponentController};

        gtk::init().unwrap();
        adw::init().unwrap();
        let lyrics_paned = gtk::Paned::new(gtk::Orientation::Vertical);
        let panel = PlaylistPanel::builder()
            .launch(PlaylistPanelInit {
                split_view: adw::OverlaySplitView::new(),
                lyrics_paned,
            })
            .detach();
        let window = gtk::Window::builder()
            .default_width(600)
            .default_height(400)
            .child(panel.widget())
            .build();
        window.present();
        let show = |count: usize, playing: usize| {
            let names = (0..count).map(|row| format!("song {row}"));
            panel.emit(PlaylistPanelInput::SetQueue {
                tracks: names.map(|name| track(&name, &name, 1.0)).collect(),
                current_idx: Some(playing),
                playlist_name: String::new(),
                podcasts: false,
                moves: 0,
            });
            let context = glib::MainContext::default();
            let settled = std::time::Instant::now() + std::time::Duration::from_millis(500);
            while std::time::Instant::now() < settled {
                context.iteration(false);
            }
        };
        show(40, 0);
        let scrolled = panel.model().scroll.vadjustment();
        assert!(
            scrolled.upper() > scrolled.page_size(),
            "the queue overflows"
        );
        assert_eq!(scrolled.value(), 0.0);
        show(41, 40);
        assert_eq!(scrolled.value(), scrolled.upper() - scrolled.page_size());
        window.destroy();
    }

    /// Metadata for rows 1 and 2, a removal, an insertion, duplicates and
    /// empty queues: only the rows between the shared ends are replaced.
    #[cfg(not(miri))]
    #[test]
    fn shared_ends_isolate_changed_rows() {
        let named = |names: &[&str]| -> Vec<crate::db::models::Track> {
            names.iter().map(|name| track(name, name, 1.0)).collect()
        };
        let ends = |old: &[&str], new: &[&str]| {
            let (old, new) = (named(old), named(new));
            shared_ends(old.len(), &new, |row, track| old[row] == *track)
        };
        let mut retitled = named(&["a", "b", "c", "d"]);
        retitled[1].title = Some("B".into());
        retitled[2].title = Some("C".into());
        let old = named(&["a", "b", "c", "d"]);
        assert_eq!(
            shared_ends(4, &retitled, |row, track| old[row] == *track),
            (1, 1)
        );
        assert_eq!(ends(&["a", "b", "c"], &["a", "b", "c"]), (3, 0));
        assert_eq!(ends(&["a", "b", "c"], &["a", "c"]), (1, 1));
        assert_eq!(ends(&["a", "c"], &["a", "b", "c"]), (1, 1));
        assert_eq!(ends(&["a", "a"], &["a", "a", "a"]), (2, 0));
        assert_eq!(ends(&["a", "b"], &["c", "d"]), (0, 0));
        assert_eq!(ends(&[], &["a"]), (0, 0));
        assert_eq!(ends(&["a"], &[]), (0, 0));
    }
}
