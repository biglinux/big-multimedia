//! The browser sidebar, in two modes that buttons in the window's header switch:
//!   * **Files**: the video library's places (Videos, Downloads, the home
//!     folder or the chosen ones, plus plugged-in drives) with a search across
//!     them, then a folder browser (breadcrumb, sub-folders, list or grid with
//!     thumbnails, fuzzy search, kind chips). Activating a video plays it and
//!     queues the folder; the context menu also offers "add to playlist".
//!   * **Playlist**: the current play queue (mirrors the shell's mpv playlist),
//!     a flat list with the playing entry highlighted; remove / clear / save /
//!     load act here.
//!
//! The two lists are distinct: `entries` (Files browse listing) and `queue`
//! (the playlist). The shell owns the real mpv playlist; it pushes the queue via
//! `SetPlaylist` and the playing path via `SetCurrentFile`, and the sidebar
//! emits `PlayFromList` / `Enqueue` / `RemoveEntry` / `Clear`.
//!
//! State lives in an `Rc<BrowserState>` shared with the builder functions
//! (`chrome`, `views`) and signal closures. The interface is cleared and built
//! again, since the layout changes whole between list, grid and empty states;
//! only the marks of a row (playing, selected) are repainted in place.

mod chrome;
mod fileops;
mod library;
mod navigation;
mod scrub;
mod views;

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use adw::prelude::*;
use big_media_data::i18n::{i18n, ni18n};
use big_media_data::settings::{Settings, keys};
use big_media_runtime::media::playlist::{EntryKind, PlaylistEntry};
use big_relm4_components::layout::widget_container::clear_box_children;
use gtk::{gio, glib};
use relm4::{Component, ComponentParts, ComponentSender};

use crate::video::ui::video_shell::focus_first;

/// "N video" or "N videos", in the person's language.
fn video_count_text(count: usize) -> String {
    ni18n("{} video", "{} videos", count as u64).replace("{}", &count.to_string())
}

/// Search-filter debounce.
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(150);

/// Which entry kinds the chip row keeps visible.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FilterKind {
    /// Folders and videos (default).
    #[default]
    All,
    /// Folder-navigation rows only.
    Folders,
    /// Video rows only.
    Videos,
}

/// The two modes of the sidebar, switched in the window's header: browse the
/// disk (Files) or the current play queue (Playlist).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SidebarMode {
    /// Folder browser: navigate the disk and start playback.
    #[default]
    Files,
    /// The current play queue (what the shell loaded into mpv).
    Playlist,
}

/// What the window tells the panel.
#[derive(Debug)]
pub enum VideoBrowserSidebarInput {
    /// Where the playing video is, in seconds (for the playlist's end time).
    SetPosition(f64),
    /// The play queue changed under the tab being shown (an add, a "play
    /// next"): update it without switching tabs.
    SetQueue(Vec<String>),
    /// Replace the listing with a flat set of paths opened externally (open
    /// dialog / drag-drop / IPTV / m3u). `folder` is the directory to present as
    /// the browse context (breadcrumb + sub-folders), or `None` for an ad-hoc
    /// set (multiple files / remote stream) shown as a plain list.
    SetPlaylist {
        paths: Vec<String>,
        folder: Option<String>,
    },
    /// What the TV channel at `url` is called, before it is listed.
    NameChannel { url: String, title: String },
    /// The currently-playing file changed; re-light the matching row.
    SetCurrentFile(Option<String>),
    /// Switch the active mode (driven by the two main-window header buttons).
    SetMode(SidebarMode),
    /// Read the browsed folder again, after its files or the settings changed.
    RefreshFolder,
}

/// What the panel asks the window for.
#[derive(Debug)]
pub enum VideoBrowserSidebarOutput {
    /// Activate a video: make `paths` the playlist and start at `start`.
    PlayFromList { paths: Vec<String>, start: usize },
    /// Open a playlist file as the play queue, as an opened file would be.
    OpenPlaylist(String),
    /// Append these paths to the mpv playlist without disrupting playback
    /// (Files "add to playlist" / the header add button).
    Enqueue(Vec<String>),
    /// Put `path` right after the playing entry (adding it if absent), and
    /// start it when `now`: "Play Next", or a video found elsewhere.
    PlayNext { path: String, now: bool },
    /// Show the other tab ("Choose From a Folder" on an empty playlist): the
    /// shell keeps its header buttons in step.
    ShowTab(SidebarMode),
    /// What was opened chose this tab, whether or not the panel shows.
    TurnedTo(SidebarMode),
    /// The playlist row for `path` was moved to position `to` (dragged, or
    /// Alt+Up/Down): the queue already shows it there.
    MoveEntry { path: String, to: usize },
    /// Remove this path from the mpv playlist (if present); the sidebar already
    /// dropped it from its own queue.
    RemoveEntry(String),
    /// The playlist was cleared.
    Clear,
    /// Add these files to the video converter.
    SendToConverter(Vec<String>),
    /// Move these files to the trash; the shell offers an Undo.
    TrashFiles(Vec<String>),
    /// Files renamed or moved on disk, `(old path, new path)`: the queue
    /// follows them.
    Renamed(Vec<(String, String)>),
    /// Tell the person something (a file-op error).
    Notify(String),
    /// The Repeat mode changed (`no` / `file` / `playlist`); already persisted.
    SetLoopMode(String),
    /// Shuffle was toggled; already persisted.
    SetShuffle(bool),
}

/// Where the keyboard goes once the list is built again, when the old one
/// had it.
#[derive(Debug)]
enum Refocus {
    /// The playing video, or the first row.
    List,
    /// The video at this position, or the last one before it.
    Row(u32),
    /// The video with this path.
    File(String),
}

/// The state of the panel, which the builders and the signal handlers share.
pub(crate) struct BrowserState {
    /// Holds the panel, emptied and built again by `rebuild`. Weak, because the
    /// signal handlers of the widgets inside hold this state.
    container: glib::WeakRef<gtk::Box>,
    /// Player settings (view mode, sort, toggles), read and written here.
    settings: Settings,
    /// For what the panel asks the window for.
    sender: ComponentSender<VideoBrowserSidebar>,
    /// Active mode: Files (folder browser) vs Playlist (the play queue).
    mode: Cell<SidebarMode>,
    /// Files mode: the videos in the browsed folder.
    entries: RefCell<Vec<String>>,
    /// Playlist mode: the current play queue (mirrors the shell's mpv playlist).
    queue: RefCell<Vec<String>>,
    /// Browsed folder (`Some` enables breadcrumb + sub-folder rows).
    folder: RefCell<Option<String>>,
    /// Sub-folders of `folder`, enumerated off the main thread alongside the
    /// file scan (so `build_store` never does a blocking `read_dir` on the GTK
    /// loop). Valid for the current `folder`; refreshed on every navigation.
    subfolders: RefCell<Vec<String>>,
    /// Path of the playing file, for the current-row highlight.
    current_path: RefCell<Option<String>>,
    /// Index of `current_path` within the active list (`-1` = none).
    pos: Cell<i64>,
    /// The index highlighted before, whose row is repainted too.
    prev_pos: Cell<i64>,
    /// Backing model of the active view (`None` between rebuilds).
    store: RefCell<Option<gio::ListStore>>,
    /// The active view, whose bound rows are repainted in place.
    view: RefCell<Option<glib::WeakRef<gtk::Widget>>>,
    refocus: RefCell<Option<Refocus>>,
    /// Number of leading folder rows (offset from `pos` to the store index).
    folder_entry_count: Cell<u32>,
    /// Wrapping counter bumped on each folder navigation to cancel in-flight scans.
    scan_generation: Cell<u64>,
    /// How many files the last recursive scan found, when that hit
    /// `SCAN_LIMIT` and the listing shows fewer.
    truncated_total: Cell<Option<usize>>,
    /// The last folder scanned could not be opened.
    unreadable: Cell<Option<std::io::ErrorKind>>,
    /// Files mode: whether multi-select (triage) mode is on.
    select_mode: Cell<bool>,
    /// Files mode: the set of selected video paths (for batch actions).
    selection: RefCell<HashSet<String>>,
    /// Live count label in the batch action bar (updated on each toggle).
    select_count_label: RefCell<Option<gtk::Label>>,
    /// Active kind chip.
    filter_kind: Cell<FilterKind>,
    /// Lowercased search query (read by the custom filter).
    search_text: RefCell<String>,
    /// Generation token for the search debounce.
    search_gen: Cell<u64>,
    /// Active view filter, so chips + search can re-run it.
    filter: RefCell<Option<gtk::CustomFilter>>,
    /// Files mode: the library's search results.
    results: RefCell<Option<glib::WeakRef<gtk::Box>>>,
    /// Files mode, no folder open: the places, hidden while searching.
    places: RefCell<Option<glib::WeakRef<gtk::ScrolledWindow>>>,
    /// Files mode: choosing the library's folders.
    customizing: Cell<bool>,
    /// Videos found by scanning library folders the index daemon does not
    /// cover, kept for a while so each key typed does not rescan them. Only a
    /// search's worker locks it; the main loop puts a new one in its place.
    scanned: RefCell<Arc<Mutex<library::Scans>>>,
    /// How many videos each place holds, once the daemon counted them.
    counts: RefCell<std::collections::HashMap<String, usize>>,
    /// Files mode: how many videos the open folder shows.
    count_label: RefCell<Option<glib::WeakRef<gtk::Label>>>,
    /// Playlist mode: the count, total length and end time over the list.
    summary: RefCell<Option<glib::WeakRef<gtk::Label>>>,
    /// Length of each queued video once probed, for the summary.
    lengths: RefCell<std::collections::HashMap<String, f64>>,
    /// What the videos of the list on screen are called.
    names: RefCell<views::Names>,
    /// The URL of the last TV channel, and its name.
    channel: RefCell<Option<(String, String)>>,
    /// Where the playing video is, in seconds.
    position: Cell<f64>,
}

impl BrowserState {
    /// Any `playlist-view` value but "grid" shows the list.
    fn is_grid_view(&self) -> bool {
        self.settings.get_string(keys::PLAYLIST_VIEW) == "grid"
    }

    /// Upgrade the weak container ref; `None` only mid-teardown.
    fn container(&self) -> Option<gtk::Box> {
        self.container.upgrade()
    }

    /// Toplevel window (file dialog parent); `None` before the sidebar is mapped.
    fn window(&self) -> Option<gtk::Window> {
        self.container()?.root().and_downcast::<gtk::Window>()
    }

    /// The list shown by the active mode (Files folder listing vs play queue).
    fn active_list(&self) -> std::cell::Ref<'_, Vec<String>> {
        match self.mode.get() {
            SidebarMode::Files => self.entries.borrow(),
            SidebarMode::Playlist => self.queue.borrow(),
        }
    }

    fn active_items(&self) -> Vec<String> {
        self.active_list().clone()
    }

    /// The active list's entry at `index`.
    fn item_at(&self, index: usize) -> Option<String> {
        self.active_list().get(index).cloned()
    }

    /// The row of the video at `path`, listed at `index`.
    fn entry(&self, index: usize, path: &str) -> PlaylistEntry {
        PlaylistEntry {
            path: path.to_owned(),
            kind: EntryKind::Video,
            index,
            display_name: self.name(path),
        }
    }

    fn name(&self, path: &str) -> String {
        match &*self.channel.borrow() {
            Some((url, title)) if url == path => title.clone(),
            _ => self.names.borrow().name(path),
        }
    }

    /// Recompute `pos` from `current_path` against the active list.
    fn recompute_pos(&self) {
        let pos = self
            .current_path
            .borrow()
            .as_ref()
            .and_then(|cur| self.active_list().iter().position(|p| p == cur))
            .map_or(-1, |i| i as i64);
        self.pos.set(pos);
    }

    /// The line over the playlist: how many, how long, and when the last one
    /// ends. Lengths not yet known are probed off the main loop (the probe is
    /// cached, so each file is read once).
    fn build_summary(self: &Rc<Self>, items: &[String]) {
        let label = gtk::Label::builder()
            .xalign(0.0)
            .margin_start(12)
            .margin_end(12)
            .margin_bottom(4)
            .css_classes(["dimmed", "caption"])
            .build();
        self.summary.replace(Some(label.downgrade()));
        if let Some(container) = self.container() {
            container.append(&label);
        }
        self.refresh_summary();
        let missing: Vec<String> = {
            let lengths = self.lengths.borrow();
            items
                .iter()
                .filter(|path| !lengths.contains_key(*path))
                .cloned()
                .collect()
        };
        if missing.is_empty() {
            return;
        }
        let state = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let found = gio::spawn_blocking(move || {
                missing
                    .into_iter()
                    .map(|path| {
                        let length =
                            big_media_runtime::media::playlist::probe_metadata_cached(&path)
                                .and_then(|meta| meta.duration_secs)
                                .unwrap_or(0.0);
                        (path, length)
                    })
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default();
            if let Some(state) = state.upgrade() {
                state.lengths.borrow_mut().extend(found);
                state.refresh_summary();
            }
        });
    }

    /// Redraw the summary from the search, or the lengths known and the
    /// position.
    fn refresh_summary(&self) {
        let Some(label) = self
            .summary
            .borrow()
            .as_ref()
            .and_then(glib::WeakRef::upgrade)
        else {
            return;
        };
        if let Some(matches) = self.matches_text() {
            label.set_label(&matches);
            return;
        }
        let queue = self.queue.borrow();
        let count = video_count_text(queue.len());
        let lengths = self.lengths.borrow();
        let known: Option<Vec<f64>> = queue
            .iter()
            .map(|path| lengths.get(path).copied())
            .collect();
        // A stream (length 0) has no end to name.
        let Some(known) = known.filter(|known| known.iter().all(|length| *length > 0.0)) else {
            label.set_label(&count);
            return;
        };
        let total: f64 = known.iter().sum();
        let mut text = format!(
            "{count} · {}",
            big_media_components::time::duration_hms(total)
        );
        if let Ok(current) = usize::try_from(self.pos.get())
            && current < known.len()
        {
            let left = known[current] - self.position.get().min(known[current])
                + known[current + 1..].iter().sum::<f64>();
            if let Some(end) = glib::DateTime::now_local()
                .ok()
                .and_then(|now| now.add_seconds(left).ok())
                .and_then(|end| end.format("%H:%M").ok())
            {
                text.push_str(" · ");
                text.push_str(&i18n("ends at {}").replace("{}", &end));
            }
        }
        label.set_label(&text);
    }

    /// Move the queue entry `from` to `to`, in place: the rows between are
    /// renumbered without rebuilding, so the list keeps its scroll and focus.
    fn move_in_queue(&self, from: usize, to: usize) {
        let path = {
            let mut queue = self.queue.borrow_mut();
            if from >= queue.len() || to >= queue.len() || from == to {
                return;
            }
            let path = queue.remove(from);
            queue.insert(to, path.clone());
            path
        };
        self.recompute_pos();
        self.prev_pos.set(self.pos.get());
        if let Some(store) = self.store.borrow().as_ref() {
            let queue = self.queue.borrow();
            let (low, high) = (from.min(to), from.max(to));
            let rows: Vec<glib::BoxedAnyObject> = (low..=high)
                .map(|index| glib::BoxedAnyObject::new(self.entry(index, &queue[index])))
                .collect();
            let offset = self.folder_entry_count.get();
            store.splice(offset + low as u32, (high - low + 1) as u32, &rows);
        }
        let _ = self
            .sender
            .output(VideoBrowserSidebarOutput::MoveEntry { path, to });
    }

    /// Re-run the active view filter (after a chip or search change).
    fn refilter(&self) {
        if let Some(filter) = self.filter.borrow().as_ref() {
            filter.changed(gtk::FilterChange::Different);
        }
        match self.mode.get() {
            SidebarMode::Files => self.refresh_folder_count(),
            SidebarMode::Playlist => self.refresh_summary(),
        }
    }

    /// Say over the open folder how many videos it lists.
    fn refresh_folder_count(&self) {
        let label = (self.count_label.borrow().as_ref()).and_then(glib::WeakRef::upgrade);
        if let Some(label) = label {
            label.set_label(
                &self.matches_text().unwrap_or_else(|| {
                    chrome::folder_count_text(self, self.entries.borrow().len())
                }),
            );
        }
    }

    /// How many videos of the list the search left, or that nothing in it
    /// matches; `None` without a search.
    fn matches_text(&self) -> Option<String> {
        if self.search_text.borrow().is_empty() {
            return None;
        }
        let view = (self.view.borrow().as_ref()).and_then(glib::WeakRef::upgrade)?;
        let (videos, rows) = views::shown_counts(&view);
        Some(if rows == 0 {
            i18n("Nothing here matches the search")
        } else if videos == 0 {
            String::new()
        } else {
            video_count_text(videos)
        })
    }

    /// Clear and rebuild the sidebar for its mode.
    fn rebuild(self: &Rc<Self>) {
        let Some(container) = self.container() else {
            return;
        };
        self.keep_focus(&container);
        self.store.replace(None);
        self.view.replace(None);
        self.filter.replace(None);
        self.recompute_pos();
        clear_box_children(&container);
        // The search entry is built anew, empty: so is what it filters by, or
        // the list would stay filtered under an empty box.
        self.search_text.borrow_mut().clear();
        self.search_gen.set(self.search_gen.get().wrapping_add(1));

        match self.mode.get() {
            SidebarMode::Files => self.rebuild_files(),
            SidebarMode::Playlist => self.rebuild_playlist(),
        }
        // No list was built to take it.
        if self.refocus.take().is_some() {
            focus_first(container.upcast_ref());
        }
    }

    /// Remember, before the widgets of `container` go away, that the keyboard
    /// was in them: GTK would give it to the first button left.
    fn keep_focus(&self, container: &gtk::Box) {
        if self.refocus.borrow().is_none() && container.focus_child().is_some() {
            self.refocus.replace(Some(Refocus::List));
        }
    }

    /// Files mode: breadcrumb + search + kind chips + the folder browser.
    fn rebuild_files(self: &Rc<Self>) {
        let is_grid = self.is_grid_view();
        let recursive_on = self.settings.get_bool(keys::PLAYLIST_FOLDER_RECURSIVE);
        let folder_opt = self.folder.borrow().clone();
        let items = self.entries.borrow().clone();

        if self.customizing.get() {
            library::build_customize(self);
            return;
        }
        // No folder open: the library's places, and a search across them.
        let Some(folder) = folder_opt.as_ref() else {
            let search_entry = chrome::build_search(self);
            search_entry.set_placeholder_text(Some(&i18n("Search your videos…")));
            library::build_places(self);
            if let Some(container) = self.container() {
                container.append(&library::build_results(self));
                // Back from a folder, the focus went with the folder's list:
                // into the search, where typing searches the library.
                let lost = container
                    .root()
                    .and_then(|root| root.focus())
                    .is_none_or(|focus| !focus.is_ancestor(&container));
                if (lost || self.refocus.take().is_some()) && container.is_mapped() {
                    self.refocus.replace(None);
                    search_entry.grab_focus();
                }
            }
            chrome::add_key_controller(self, &search_entry);
            return;
        };
        chrome::build_breadcrumb(self, folder);
        let search_entry = chrome::build_search(self);
        chrome::build_chips(self);

        chrome::build_count_summary(self, items.len());

        let (store, folder_count) = views::build_store(
            self,
            &items,
            recursive_on,
            folder_opt.as_ref(),
            &self.subfolders.borrow(),
        );
        let scroll = if is_grid {
            views::build_grid_view(self, store, folder_count)
        } else {
            views::build_list_view(self, store, folder_count)
        };
        self.prev_pos.set(self.pos.get());
        if let Some(container) = self.container() {
            container.append(&scroll);
            container.append(&library::build_results(self));
        }

        // Triage batch-action bar pinned at the bottom while selecting.
        if self.select_mode.get() {
            fileops::build_batch_bar(self);
        }

        chrome::add_key_controller(self, &search_entry);
    }

    /// Playlist mode: search + the compact ordered play queue (numbered rows,
    /// thumbnail, duration, remove button; playing entry marked), distinct from
    /// the Files grid/list.
    fn rebuild_playlist(self: &Rc<Self>) {
        let items = self.queue.borrow().clone();

        // An empty playlist has nothing to filter.
        if items.is_empty() {
            chrome::build_playlist_empty_state(self);
            return;
        }
        let search_entry = chrome::build_search(self);

        self.build_summary(&items);
        if items.len() >= 2 && !self.settings.get_bool(keys::PLAYLIST_REORDER_HINT_SEEN) {
            chrome::build_reorder_hint(self);
        }

        let (store, _) = views::build_store(self, &items, false, None, &[]);
        let scroll = views::build_queue_view(self, store);
        self.prev_pos.set(self.pos.get());
        if let Some(container) = self.container() {
            container.append(&scroll);
        }

        chrome::add_key_controller(self, &search_entry);
    }

    /// Move the playing mark from the row it was on to the current one.
    fn update_highlight(&self) {
        let old_pos = self.prev_pos.get();
        let new_pos = self.pos.get();
        self.prev_pos.set(new_pos);
        if old_pos != new_pos {
            for index in [old_pos, new_pos] {
                if let Ok(index) = usize::try_from(index) {
                    self.repaint_row(index);
                }
            }
        }
    }

    /// Whether the keyboard is on a row of the active view, or in one.
    fn focus_in_view(&self) -> bool {
        self.view
            .borrow()
            .as_ref()
            .and_then(glib::WeakRef::upgrade)
            .is_some_and(|view| view.focus_child().is_some())
    }

    fn repaint_row(&self, index: usize) {
        let view = self.view.borrow().as_ref().and_then(glib::WeakRef::upgrade);
        if let Some(view) = view {
            views::repaint_row(self, &view, index);
        }
    }

    /// Route a row activation: folders navigate, videos play the whole listing.
    fn activate(self: &Rc<Self>, model: &gtk::SelectionModel, position: u32) {
        let Some(item) = model.item(position) else {
            return;
        };
        let Ok(obj) = item.downcast::<glib::BoxedAnyObject>() else {
            return;
        };
        let entry: std::cell::Ref<PlaylistEntry> = obj.borrow();
        match entry.kind {
            EntryKind::ParentFolder | EntryKind::Folder => {
                let path = entry.path.clone();
                drop(entry);
                self.navigate_to_folder(&path);
            }
            EntryKind::Video => {
                let idx = entry.index;
                let path = entry.path.clone();
                drop(entry);
                // In triage (select) mode a click toggles selection, not play.
                if self.select_mode.get() {
                    self.toggle_selection(&path);
                    return;
                }
                let paths = self.active_items();
                self.current_path.replace(Some(path));
                self.recompute_pos();
                self.update_highlight();
                let _ = self
                    .sender
                    .output(VideoBrowserSidebarOutput::PlayFromList { paths, start: idx });
            }
        }
    }

    /// Take `mode` for the next rebuild, a turn the header buttons did not ask
    /// for.
    fn turn_to(&self, mode: SidebarMode) {
        self.mode.set(mode);
        let _ = self
            .sender
            .output(VideoBrowserSidebarOutput::TurnedTo(mode));
    }

    /// Switch the active mode and rebuild (no-op if already in it).
    fn switch_mode(self: &Rc<Self>, mode: SidebarMode) {
        if self.mode.get() != mode {
            self.mode.set(mode);
            self.rebuild();
        }
    }

    /// Enter/leave multi-select (triage) mode; leaving clears the selection.
    fn set_select_mode(self: &Rc<Self>, on: bool) {
        if !on {
            self.selection.borrow_mut().clear();
        }
        self.select_mode.set(on);
        self.rebuild();
    }

    /// Toggle a path's membership in the selection and refresh its row + the
    /// batch-bar count, without a full rebuild.
    fn toggle_selection(self: &Rc<Self>, path: &str) {
        let count = {
            let mut sel = self.selection.borrow_mut();
            if !sel.remove(path) {
                sel.insert(path.to_string());
            }
            sel.len()
        };
        if let Some(label) = self.select_count_label.borrow().as_ref() {
            label.set_label(&fileops::selection_count_text(count));
        }
        let index = self.entries.borrow().iter().position(|p| p == path);
        if let Some(index) = index {
            self.repaint_row(index);
        }
    }

    /// List `entries` in Files. The selection keeps only what is still listed:
    /// the actions on it act on nothing else.
    fn list_entries(&self, entries: Vec<String>) {
        self.selection
            .borrow_mut()
            .retain(|path| entries.contains(path));
        self.entries.replace(entries);
    }

    /// Whether `path` is in the current selection.
    fn is_selected(&self, path: &str) -> bool {
        self.selection.borrow().contains(path)
    }
}

/// Relm4 folder-browser sidebar component.
pub struct VideoBrowserSidebar {
    state: Rc<BrowserState>,
}

impl Component for VideoBrowserSidebar {
    type Init = Settings;
    type Input = VideoBrowserSidebarInput;
    type Output = VideoBrowserSidebarOutput;
    type CommandOutput = ();
    type Root = gtk::Box;
    type Widgets = ();

    fn init_root() -> Self::Root {
        gtk::Box::new(gtk::Orientation::Vertical, 0)
    }

    fn init(
        settings: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let state = Rc::new(BrowserState {
            container: root.downgrade(),
            settings,
            sender,
            mode: Cell::new(SidebarMode::Files),
            entries: RefCell::new(Vec::new()),
            queue: RefCell::new(Vec::new()),
            folder: RefCell::new(None),
            subfolders: RefCell::new(Vec::new()),
            current_path: RefCell::new(None),
            pos: Cell::new(-1),
            prev_pos: Cell::new(-1),
            store: RefCell::new(None),
            view: RefCell::new(None),
            refocus: RefCell::new(None),
            folder_entry_count: Cell::new(0),
            scan_generation: Cell::new(0),
            truncated_total: Cell::new(None),
            unreadable: Cell::new(None),
            select_mode: Cell::new(false),
            selection: RefCell::new(HashSet::new()),
            select_count_label: RefCell::new(None),
            filter_kind: Cell::new(FilterKind::All),
            search_text: RefCell::default(),
            search_gen: Cell::new(0),
            results: RefCell::new(None),
            places: RefCell::new(None),
            customizing: Cell::new(false),
            scanned: RefCell::default(),
            counts: RefCell::default(),
            count_label: RefCell::new(None),
            summary: RefCell::new(None),
            lengths: RefCell::default(),
            names: RefCell::default(),
            channel: RefCell::default(),
            position: Cell::new(0.0),
            filter: RefCell::new(None),
        });
        state.rebuild();
        state.restore_last_folder();
        ComponentParts {
            model: Self { state },
            widgets: (),
        }
    }

    fn update(&mut self, message: Self::Input, _sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            VideoBrowserSidebarInput::SetPlaylist { paths, folder } => {
                // The shell loaded files → they become the play queue. When a
                // browse folder is given (single-file open), also show it in
                // Files mode; otherwise reveal the queue in Playlist mode.
                self.state.queue.replace(paths.clone());
                if let Some(folder) = folder {
                    // A scan still running for the folder shown before is stale.
                    self.state
                        .scan_generation
                        .set(self.state.scan_generation.get().wrapping_add(1));
                    self.state.folder.replace(Some(folder));
                    self.state.list_entries(paths);
                    self.state.subfolders.replace(Vec::new());
                    self.state.truncated_total.set(None);
                    self.state.unreadable.set(None);
                    self.state.turn_to(SidebarMode::Files);
                    self.state.rebuild();
                    // Enumerate sub-folders off-thread, then re-run the listing
                    // (the synchronous rebuild above shows files only; this fills
                    // the browse context without blocking the loop on `read_dir`).
                    self.state.refresh_subfolders();
                } else {
                    self.state.turn_to(SidebarMode::Playlist);
                    self.state.rebuild();
                }
            }
            VideoBrowserSidebarInput::NameChannel { url, title } => {
                self.state.channel.replace(Some((url, title)));
            }
            VideoBrowserSidebarInput::SetPosition(seconds) => {
                self.state.position.set(seconds);
                self.state.refresh_summary();
            }
            VideoBrowserSidebarInput::SetQueue(paths) => {
                self.state.queue.replace(paths);
                if self.state.mode.get() == SidebarMode::Playlist {
                    self.state.rebuild();
                }
            }
            VideoBrowserSidebarInput::SetCurrentFile(path) => {
                self.state.current_path.replace(path);
                self.state.recompute_pos();
                self.state.update_highlight();
            }
            VideoBrowserSidebarInput::SetMode(mode) => self.state.switch_mode(mode),
            VideoBrowserSidebarInput::RefreshFolder => self.state.refresh_current_folder(),
        }
    }
}

/// Schedule a debounced search-filter update: bump the generation token, then
/// commit the query + refilter only if no newer keystroke superseded it.
pub(crate) fn schedule_search(state: &Rc<BrowserState>, query: String) {
    let generation = state.search_gen.get().wrapping_add(1);
    state.search_gen.set(generation);
    let state = state.clone();
    glib::timeout_add_local_once(SEARCH_DEBOUNCE, move || {
        if state.search_gen.get() != generation {
            return;
        }
        state.search_text.borrow_mut().clone_from(&query);
        state.refilter();
        if state.mode.get() == SidebarMode::Files {
            library::refresh(&state, query);
        }
    });
}

#[cfg(test)]
mod lifetime_tests {
    use super::*;
    use relm4::ComponentController;

    /// The state keeps the view's filter, which reads the state: a strong
    /// capture there kept the state, its settings, sender and lists alive
    /// after the sidebar closed.
    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn closed_sidebar_releases_its_state() {
        gtk::init().unwrap();
        adw::init().unwrap();
        let context = glib::MainContext::default();
        let settle = || {
            while context.pending() {
                context.iteration(false);
            }
        };
        for cycle in 0..25 {
            let window = gtk::Window::new();
            let controller = VideoBrowserSidebar::builder()
                .launch(Settings::memory_only())
                .detach();
            window.set_child(Some(controller.widget()));
            controller.emit(VideoBrowserSidebarInput::SetPlaylist {
                paths: vec!["/videos/a.mkv".into(), "/videos/b.mkv".into()],
                folder: None,
            });
            settle();
            let state = Rc::downgrade(&controller.model().state);
            assert!(
                state.upgrade().is_some_and(|s| s.filter.borrow().is_some()),
                "the playlist view and its filter are built"
            );
            window.destroy();
            drop(window);
            drop(controller);
            for _ in 0..100 {
                settle();
                if state.upgrade().is_none() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(
                state.upgrade().is_none(),
                "state retained after cycle {cycle}"
            );
        }
    }

    /// Runs the main loop until `done`, for at most five seconds.
    fn settle_until(done: impl Fn() -> bool) -> bool {
        let context = glib::MainContext::default();
        for _ in 0..1000 {
            while context.pending() {
                context.iteration(false);
            }
            if done() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn selection_stays_in_its_folder() {
        gtk::init().unwrap();
        adw::init().unwrap();
        let root = tempfile::tempdir().unwrap();
        let [first, second] = ["first", "second"].map(|name| root.path().join(name));
        for folder in [&first, &second] {
            std::fs::create_dir(folder).unwrap();
            std::fs::write(folder.join("a.mp4"), b"").unwrap();
            std::fs::write(folder.join("b.mp4"), b"").unwrap();
        }
        let controller = VideoBrowserSidebar::builder()
            .launch(Settings::memory_only())
            .detach();
        let state = &controller.model().state.clone();
        let open = |folder: &std::path::Path| {
            state.navigate_to_folder(&folder.to_string_lossy());
            let lists = |path: &String| std::path::Path::new(path).starts_with(folder);
            assert!(settle_until(|| state.entries.borrow().iter().any(lists)));
        };
        let chosen = first.join("a.mp4").to_string_lossy().into_owned();

        open(&first);
        state.set_select_mode(true);
        state.toggle_selection(&chosen);
        std::fs::remove_file(first.join("b.mp4")).unwrap();
        state.refresh_current_folder();
        assert!(settle_until(|| state.entries.borrow().len() == 1));
        assert!(state.is_selected(&chosen), "the same folder, read again");

        open(&second);
        assert!(state.selection.borrow().is_empty());
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn path_scrolls_to_open_folder() {
        gtk::init().unwrap();
        adw::init().unwrap();
        let root = tempfile::tempdir().unwrap();
        let folder = (0..12).fold(root.path().to_owned(), |path, at| {
            path.join(format!("folder {at}"))
        });
        std::fs::create_dir_all(&folder).unwrap();
        let controller = VideoBrowserSidebar::builder()
            .launch(Settings::memory_only())
            .detach();
        let state = &controller.model().state.clone();
        state.navigate_to_folder(&folder.to_string_lossy());
        assert!(settle_until(|| state.count_label.borrow().is_some()));

        let window = gtk::Window::builder()
            .default_width(360)
            .default_height(400)
            .child(controller.widget())
            .build();
        window.present();
        let last = big_gtk_kit::widget_tree::descendants(&window)
            .find(|it| it.has_css_class("breadcrumb-current"))
            .unwrap();
        assert!(settle_until(|| {
            let place = last.compute_bounds(&window);
            place.is_some_and(|it| it.x() > 0.0 && it.x() + it.width() <= 360.0)
        }));
        window.destroy();
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn grid_keeps_its_cards_through_search() {
        gtk::init().unwrap();
        adw::init().unwrap();
        let folder = tempfile::tempdir().unwrap();
        for name in ["album", "season"] {
            std::fs::create_dir(folder.path().join(name)).unwrap();
        }
        let files = ["film.mkv", "film.mp4", "film-1.mp4"].map(|name| {
            let path = folder.path().join(name);
            std::fs::write(&path, "").unwrap();
            path.to_string_lossy().into_owned()
        });
        let controller = VideoBrowserSidebar::builder()
            .launch(Settings::memory_only())
            .detach();
        let state = &controller.model().state.clone();
        state.navigate_to_folder(&folder.path().to_string_lossy());
        assert!(settle_until(|| state.count_label.borrow().is_some()));
        state.settings.put_string(keys::PLAYLIST_VIEW, "grid");
        controller.emit(VideoBrowserSidebarInput::SetPlaylist {
            paths: files.to_vec(),
            folder: Some(folder.path().to_string_lossy().into_owned()),
        });
        state.pos.set(0);
        let window = gtk::Window::builder()
            .default_width(360)
            .default_height(400)
            .child(controller.widget())
            .build();
        window.present();
        let cards = || {
            big_gtk_kit::widget_tree::descendants(&window)
                .filter(|it| it.has_css_class("playlist-card") && it.is_mapped())
                .count()
        };
        assert!(settle_until(|| cards() == 6));
        for query in ["f", "fi", ""] {
            schedule_search(state, query.to_owned());
            assert!(settle_until(|| *state.search_text.borrow() == query));
        }
        assert!(settle_until(|| cards() == 6));
        let (_, natural, _, _) = window.measure(gtk::Orientation::Horizontal, -1);
        assert!(natural <= 360, "the cards widened the panel to {natural}");
        window.destroy();
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn playlist_stays_while_folder_refreshes() {
        gtk::init().unwrap();
        adw::init().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let folder_path = folder.path().to_string_lossy().into_owned();
        let controller = VideoBrowserSidebar::builder()
            .launch(Settings::memory_only())
            .detach();
        let state = &controller.model().state.clone();
        state.navigate_to_folder(&folder_path);
        assert!(settle_until(|| state.count_label.borrow().is_some()));
        controller.emit(VideoBrowserSidebarInput::SetPlaylist {
            paths: vec!["/videos/a.mkv".into(), "/videos/b.mkv".into()],
            folder: None,
        });
        assert!(settle_until(|| state.mode.get() == SidebarMode::Playlist));
        let shown = controller.widget().first_child();
        state.counts.borrow_mut().insert(folder_path, 0);

        std::fs::write(folder.path().join("restored.mp4"), b"").unwrap();
        controller.emit(VideoBrowserSidebarInput::RefreshFolder);
        assert!(settle_until(|| state.entries.borrow().len() == 1));
        assert_eq!(controller.widget().first_child(), shown);
        assert!(state.counts.borrow().is_empty(), "counted again when shown");
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn channel_is_listed_by_its_name() {
        gtk::init().unwrap();
        adw::init().unwrap();
        let controller = VideoBrowserSidebar::builder()
            .launch(Settings::memory_only())
            .detach();
        let state = &controller.model().state.clone();
        let url = "http://192.0.2.1/live/42.m3u8";
        controller.emit(VideoBrowserSidebarInput::NameChannel {
            url: url.into(),
            title: "News".into(),
        });
        controller.emit(VideoBrowserSidebarInput::SetPlaylist {
            paths: vec![url.into(), "/videos/trip.mkv".into()],
            folder: None,
        });
        assert!(settle_until(|| state.mode.get() == SidebarMode::Playlist));
        for (path, name) in [(url, "News"), ("/videos/trip.mkv", "trip")] {
            assert_eq!(state.entry(0, path).display_name, name);
        }
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn playlist_search_tells_what_it_left() {
        gtk::init().unwrap();
        adw::init().unwrap();
        let controller = VideoBrowserSidebar::builder()
            .launch(Settings::memory_only())
            .detach();
        let state = &controller.model().state.clone();
        controller.emit(VideoBrowserSidebarInput::SetPlaylist {
            paths: vec!["/videos/beach.mkv".into(), "/videos/trip.mkv".into()],
            folder: None,
        });
        assert!(settle_until(|| state.mode.get() == SidebarMode::Playlist));
        let told = || {
            let label = (state.summary.borrow().as_ref()).and_then(glib::WeakRef::upgrade);
            label.unwrap().label().to_string()
        };
        for (query, text) in [
            ("trip", video_count_text(1)),
            ("snow", i18n("Nothing here matches the search")),
            ("", video_count_text(2)),
        ] {
            schedule_search(state, query.to_owned());
            assert!(settle_until(|| told() == text), "{query}: {}", told());
        }
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn reopens_last_folder_when_present() {
        gtk::init().unwrap();
        adw::init().unwrap();
        let context = glib::MainContext::default();
        let existing = std::env::temp_dir().to_string_lossy().into_owned();
        let missing = format!("{existing}/missing-folder-{}", std::process::id());
        for (saved, expected) in [
            (existing.as_str(), Some(existing.as_str())),
            (missing.as_str(), None),
            ("", None),
        ] {
            let settings = Settings::memory_only();
            settings.put_string(keys::PLAYLIST_LAST_FOLDER, saved);
            let controller = VideoBrowserSidebar::builder().launch(settings).detach();
            for _ in 0..100 {
                while context.pending() {
                    context.iteration(false);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(
                controller.model().state.folder.borrow().as_deref(),
                expected,
                "saved {saved:?}"
            );
        }
    }
}
