//! What the list, the grid and the playlist have in common: the names shown,
//! the filter, the selection and the keys.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use big_media_app::files::file_name;
use big_media_data::i18n::i18n;
use big_media_engines::url::media_path;
use big_media_runtime::media::playlist::{self, EntryKind, PlaylistEntry};
use gtk::{gio, glib};

use super::super::{BrowserState, FilterKind, Refocus};
use super::rows::{describe_new_items, mark_unbound_rows};

/// What videos are called in a list: without the extension, unless files of one
/// folder differ only in it.
#[derive(Default)]
pub(crate) struct Names {
    /// The paths of those, each once, without it.
    alike: HashSet<PathBuf>,
}

impl Names {
    pub(crate) fn of(paths: &[String]) -> Self {
        let mut seen = HashSet::with_capacity(paths.len());
        let paths = paths.iter().map(|path| without_extension(path));
        Self {
            alike: paths.filter_map(|path| seen.replace(path)).collect(),
        }
    }

    pub(crate) fn name(&self, path: &str) -> String {
        if !self.alike.is_empty() && self.alike.contains(&without_extension(path)) {
            file_name(&media_path(path))
        } else {
            playlist::display_name(path)
        }
    }
}

fn without_extension(path: &str) -> PathBuf {
    media_path(path).with_file_name(playlist::display_name(path))
}

/// Build the backing store: parent + sub-folder rows (flat mode only) followed
/// by the video rows. Returns the store and the leading folder-row count. The
/// `subfolders` come from `BrowserState` (enumerated off the main thread by the
/// folder scan) so this never does a blocking `read_dir` on the GTK loop.
pub(crate) fn build_store(
    state: &BrowserState,
    items: &[String],
    recursive_on: bool,
    folder: Option<&String>,
    subfolders: &[String],
) -> (gio::ListStore, u32) {
    let store = gio::ListStore::new::<glib::BoxedAnyObject>();

    // Recursive mode flattens the tree → no parent/sub folders to surface.
    if !recursive_on && let Some(folder) = folder {
        let folder_path = media_path(folder);
        if let Some(parent) = folder_path.parent() {
            store.append(&glib::BoxedAnyObject::new(PlaylistEntry {
                path: big_media_engines::url::path_text(parent).into_owned(),
                kind: EntryKind::ParentFolder,
                index: 0,
                display_name: i18n("Parent folder"),
            }));
        }
        for sub in subfolders {
            store.append(&glib::BoxedAnyObject::new(PlaylistEntry {
                path: sub.clone(),
                kind: EntryKind::Folder,
                index: 0,
                display_name: file_name(&media_path(sub)),
            }));
        }
    }

    let folder_count = store.n_items();
    state.names.replace(Names::of(items));
    for (i, path) in items.iter().enumerate() {
        store.append(&glib::BoxedAnyObject::new(state.entry(i, path)));
    }
    (store, folder_count)
}

/// The views' selection over `store` through the browser's filter, returned
/// with it: nothing is chosen until the person chooses, and a chosen row can
/// be let go.
pub(super) fn build_selection(
    state: &Rc<BrowserState>,
    store: &gio::ListStore,
) -> (gtk::SingleSelection, gtk::CustomFilter) {
    let filter = build_filter(state);
    let model = gtk::FilterListModel::new(Some(store.clone()), Some(filter.clone()));
    let selection = gtk::SingleSelection::builder()
        .model(&model)
        .autoselect(false)
        .can_unselect(true)
        .build();
    (selection, filter)
}

/// A factory that gives each list item the child `build_child` makes, and
/// keeps the marks of those that leave the list or are new to it right.
pub(super) fn child_factory<W: IsA<gtk::Widget>>(
    state: &Rc<BrowserState>,
    build_child: fn(&Rc<BrowserState>) -> W,
) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    describe_new_items(state, &factory);
    mark_unbound_rows(&factory);
    let state = state.clone();
    factory.connect_setup(move |_, item| {
        if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
            item.set_child(Some(&build_child(&state)));
        }
    });
    factory
}

/// Custom filter combining the kind chip and the fuzzy search query. The
/// state keeps this filter, so the filter holds the state weakly.
fn build_filter(state: &Rc<BrowserState>) -> gtk::CustomFilter {
    let state = Rc::downgrade(state);
    gtk::CustomFilter::new(move |obj| {
        let (Some(state), Some(entry_object)) =
            (state.upgrade(), obj.downcast_ref::<glib::BoxedAnyObject>())
        else {
            return false;
        };
        let entry: std::cell::Ref<PlaylistEntry> = entry_object.borrow();
        is_shown(&entry, state.filter_kind.get(), &state.search_text.borrow())
    })
}

/// How many videos the filter lets `view` list, and how many rows in all.
pub(crate) fn shown_counts(view: &gtk::Widget) -> (usize, usize) {
    let model = match view.downcast_ref::<gtk::ListView>() {
        Some(list) => list.model(),
        None => view
            .downcast_ref::<gtk::GridView>()
            .and_then(gtk::GridView::model),
    };
    let Some(model) = model else {
        return (0, 0);
    };
    // A selection model says its items are plain objects.
    let videos = model
        .iter::<glib::Object>()
        .flatten()
        .filter_map(|row| row.downcast::<glib::BoxedAnyObject>().ok())
        .filter(|row| row.borrow::<PlaylistEntry>().kind == EntryKind::Video)
        .count();
    (videos, model.n_items() as usize)
}

/// Whether the kind chip and the (lowercased) search let `entry` show.
fn is_shown(entry: &PlaylistEntry, chip: FilterKind, query: &str) -> bool {
    let kind_shown = match entry.kind {
        EntryKind::ParentFolder | EntryKind::Folder => chip != FilterKind::Videos,
        EntryKind::Video => chip != FilterKind::Folders,
    };
    if !kind_shown || query.is_empty() {
        return kind_shown;
    }
    // The way up is no match for a name.
    if entry.kind == EntryKind::ParentFolder {
        return false;
    }
    let name = entry.display_name.to_lowercase();
    name.contains(query) || playlist::fuzzy_match(query, &name).is_some()
}

/// [`finish_view`] for a list: a click plays the row, and the current entry
/// is scrolled into view.
pub(super) fn finish_list_view(
    state: &Rc<BrowserState>,
    list: &gtk::ListView,
    selection: &gtk::SingleSelection,
    store: gio::ListStore,
    filter: gtk::CustomFilter,
    folder_count: u32,
) -> gtk::ScrolledWindow {
    list.connect_activate({
        let state = state.clone();
        move |list, pos| {
            if let Some(model) = list.model() {
                state.activate(&model, pos);
            }
        }
    });
    let list_weak = list.downgrade();
    finish_view(
        state,
        list,
        selection,
        store,
        filter,
        folder_count,
        move |target| {
            if let Some(list) = list_weak.upgrade() {
                list.scroll_to(target, gtk::ListScrollFlags::FOCUS, None);
            }
        },
    )
}

/// Space on a focused row plays or pauses, and marks the row while videos are
/// being chosen. GTK would only select the row, which shows nothing here.
fn space_on_rows(state: &Rc<BrowserState>) -> gtk::EventControllerKey {
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let state = Rc::downgrade(state);
    keys.connect_key_pressed(move |keys, key, _, modifiers| {
        let row = keys
            .widget()
            .and_then(|view| view.focus_child())
            .filter(gtk::Widget::has_focus);
        let (Some(row), Some(state)) = (row, state.upgrade()) else {
            return glib::Propagation::Proceed;
        };
        if !matches!(key, gtk::gdk::Key::space | gtk::gdk::Key::KP_Space)
            || modifiers.intersects(gtk::accelerator_get_default_mod_mask())
        {
            return glib::Propagation::Proceed;
        }
        if state.select_mode.get() {
            row.activate();
        } else {
            let _ = row.activate_action("win.play-pause", None);
        }
        glib::Propagation::Stop
    });
    keys
}

/// Wire a selection model + scroll-to-current onto a freshly built view, and
/// record the store + folder offset on the shared state.
pub(super) fn finish_view<V: IsA<gtk::Widget>>(
    state: &Rc<BrowserState>,
    view: &V,
    selection: &gtk::SingleSelection,
    store: gio::ListStore,
    filter: gtk::CustomFilter,
    folder_count: u32,
    scroll_to: impl Fn(u32) + 'static,
) -> gtk::ScrolledWindow {
    state.store.replace(Some(store.clone()));
    state.filter.replace(Some(filter));
    state
        .view
        .replace(Some(view.upcast_ref::<gtk::Widget>().downgrade()));
    state.folder_entry_count.set(folder_count);
    view.add_controller(space_on_rows(state));

    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .child(view)
        .build();

    // The current entry, read when the view is shown: playback may have
    // moved on while the sidebar was closed.
    let n_items = store.n_items();
    let selection = selection.clone();
    let state_weak = Rc::downgrade(state);
    let refocus = state.refocus.take();
    let view_weak = view.downgrade();
    let show_current = move || {
        let Some(state) = state_weak.upgrade() else {
            return;
        };
        let current = u32::try_from(state.pos.get())
            .ok()
            .map(|current| folder_count + current)
            .filter(|current| *current < n_items);
        if let Some(current) = current {
            selection.set_selected(current);
        }
        let target = match refocus {
            Some(Refocus::Row(row)) => Some((folder_count + row).min(n_items.saturating_sub(1))),
            Some(Refocus::File(ref path)) => store
                .iter::<glib::BoxedAnyObject>()
                .flatten()
                .position(|row| row.borrow::<PlaylistEntry>().path == *path)
                .and_then(|row| u32::try_from(row).ok()),
            Some(Refocus::List) => current.or(Some(0)),
            None => current,
        };
        if let Some(target) = target {
            glib::timeout_add_local_once(Duration::from_millis(100), move || {
                scroll_to(target);
                // Scrolling only names the row; the keyboard may be elsewhere.
                if let Some(view) = view_weak.upgrade().filter(|_| refocus.is_some()) {
                    view.grab_focus();
                }
            });
        }
    };
    // A list scrolled before it is ever shown keeps that estimated layout:
    // with the sidebar closed, the rows above the first drawn one stayed
    // blank until the user scrolled. Wait for the map.
    if view.is_mapped() {
        show_current();
    } else {
        let handler = Rc::new(Cell::new(None));
        let pending = RefCell::new(Some(show_current));
        handler.set(Some(view.connect_map({
            let handler = handler.clone();
            move |view| {
                if let Some(id) = handler.take() {
                    view.disconnect(id);
                }
                if let Some(show_current) = pending.take() {
                    show_current();
                }
            }
        })));
    }
    scroll
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn filtered_rows_are_counted() {
        gtk::init().unwrap();
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        for (kind, name) in [
            (EntryKind::Folder, "Trips"),
            (EntryKind::Video, "Trip"),
            (EntryKind::Video, "Beach"),
        ] {
            store.append(&glib::BoxedAnyObject::new(PlaylistEntry {
                path: String::new(),
                kind,
                index: 0,
                display_name: name.to_owned(),
            }));
        }
        let filter = gtk::CustomFilter::new(|row| {
            let row = row.downcast_ref::<glib::BoxedAnyObject>().unwrap();
            is_shown(&row.borrow(), FilterKind::All, "trip")
        });
        let shown = gtk::FilterListModel::new(Some(store), Some(filter));
        let selection = gtk::SingleSelection::new(Some(shown));
        let factory = gtk::SignalListItemFactory::new();
        let list = gtk::ListView::new(Some(selection.clone()), Some(factory.clone()));
        let grid = gtk::GridView::new(Some(selection), Some(factory));
        assert_eq!(shown_counts(list.upcast_ref()), (1, 2));
        assert_eq!(shown_counts(grid.upcast_ref()), (1, 2));
    }

    #[test]
    fn names_tell_files_apart() {
        let paths = ["/v/film.mkv", "/v/film.mp4", "/v/trip.mkv", "/w/trip.mkv"].map(String::from);
        let names = Names::of(&paths);
        assert_eq!(
            paths.each_ref().map(|path| names.name(path)),
            ["film.mkv", "film.mp4", "trip", "trip"]
        );
    }

    #[test]
    fn search_filters_folders_too() {
        let entry = |kind, name: &str| PlaylistEntry {
            path: String::new(),
            kind,
            index: 0,
            display_name: name.to_owned(),
        };
        let folder = entry(EntryKind::Folder, "Holidays");
        let parent = entry(EntryKind::ParentFolder, "Parent folder");
        let video = entry(EntryKind::Video, "Holiday Trip");
        for (entry, chip, query, shown) in [
            (&folder, FilterKind::All, "", true),
            (&folder, FilterKind::All, "holi", true),
            (&folder, FilterKind::All, "beach", false),
            (&folder, FilterKind::Videos, "holi", false),
            (&parent, FilterKind::All, "", true),
            (&parent, FilterKind::All, "folder", false),
            (&video, FilterKind::All, "trip", true),
            (&video, FilterKind::Folders, "trip", false),
        ] {
            let name = &entry.display_name;
            assert_eq!(
                is_shown(entry, chip, query),
                shown,
                "{name} {chip:?} {query}"
            );
        }
    }
}
