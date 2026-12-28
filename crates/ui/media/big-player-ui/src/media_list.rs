//! Virtualized media list shared by the radio and podcast panels.
//!
//! Uses the GTK4 recycling view (the same idiom as the big-shell menu's
//! `AppView`) so the panels never build hundreds of row widgets up front or
//! fetch artwork for rows that are off screen: a `GListModel` of lightweight
//! `MediaListRowModel` row models feeds a `ListView` through a
//! `SignalListItemFactory`, so only the ~visible rows ever become widgets and
//! only their images are fetched (lazily, in `bind`, cancelled on recycle).
//! Replacing the contents touches only the rows that differ, never a widget
//! rebuild; the now-playing highlight touches only the realized rows.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib};

use big_media_components::initials_avatar::initials_texture;

use crate::favicon_cache::FaviconLruCache;

/// Blocking, disk-cached byte fetcher for a remote row image. Run off-thread by
/// the view for visible rows only; `Send + Sync` so it can cross to a worker and
/// a closure so callers can capture per-request state (e.g. provider headers).
pub type ImageFetcher = Arc<dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync>;

/// Why the list of a folder is empty when reading the folder failed.
#[must_use]
pub fn unreadable_folder_text(error: std::io::ErrorKind) -> String {
    use big_media_data::i18n::i18n;
    if error == std::io::ErrorKind::NotFound {
        i18n("This folder is not there any more. If it is on a drive, connect the drive.")
    } else {
        i18n("This folder could not be opened. Check its permissions.")
    }
}

/// How a row's leading image is sourced.
#[derive(Clone)]
pub enum RowImage {
    /// A generated initials avatar (no network).
    Initials {
        /// Text the initials are derived from.
        text: String,
        /// Pixel size of the avatar.
        size: i32,
    },
    /// A remote image with an initials fallback shown until it loads. `fetch`
    /// is the (blocking, disk-cached) byte fetcher run off-thread for VISIBLE
    /// rows only.
    Remote {
        /// Image URL.
        url: String,
        /// Initials fallback shown until the image loads.
        initials: String,
        /// Pixel size of the image.
        size: i32,
        /// Blocking byte fetcher (run off-thread), e.g. disk-cached favicon. A
        /// closure (not a bare `fn`) so callers can capture per-request state
        /// such as provider HTTP headers; `Send + Sync` because the view runs it
        /// on a worker thread.
        fetch: ImageFetcher,
    },
    /// A themed icon name.
    Icon {
        /// Themed icon name.
        name: String,
        /// Pixel size of the icon.
        size: i32,
    },
}

impl RowImage {
    fn size(&self) -> i32 {
        match self {
            Self::Initials { size, .. } | Self::Remote { size, .. } | Self::Icon { size, .. } => {
                *size
            }
        }
    }

    /// Whether both draw the same picture. The fetcher is left out: it decides
    /// how the bytes arrive, not what they show.
    fn shows_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Initials { text, size }, Self::Initials { text: t, size: s }) => {
                text == t && size == s
            }
            (
                Self::Remote {
                    url,
                    initials,
                    size,
                    ..
                },
                Self::Remote {
                    url: u,
                    initials: i,
                    size: s,
                    ..
                },
            ) => url == u && initials == i && size == s,
            (Self::Icon { name, size }, Self::Icon { name: n, size: s }) => name == n && size == s,
            (Self::Initials { .. } | Self::Remote { .. } | Self::Icon { .. }, _) => false,
        }
    }
}

/// One row's display and action payload. A `header` row renders as a
/// non-activatable section heading (inline grouping); everything else is an item
/// row.
#[derive(Clone)]
pub struct MediaRow {
    /// Stable key (stream/feed URL), matched against what plays. Two rows may
    /// share it: a playlist can name one stream twice.
    pub id: String,
    /// Primary row label.
    pub title: String,
    /// Optional secondary line.
    pub subtitle: Option<String>,
    /// Leading image source.
    pub image: RowImage,
    /// `Some(text)` → this is a section header, not an item.
    pub header: Option<String>,
    /// Favicon URL carried for actions (radio "add to my stations"); else empty.
    pub favicon: String,
    /// Group name carried for actions; else empty.
    pub group: String,
    /// Panel-defined discriminator so one `build_suffix` can tell row kinds
    /// apart (e.g. saved vs explore, subscribed vs search result).
    pub tag: u32,
}

impl MediaRow {
    /// A section-header row.
    #[must_use]
    pub fn header(text: impl Into<String>) -> Self {
        Self {
            id: String::new(),
            title: String::new(),
            subtitle: None,
            image: RowImage::Icon {
                name: String::new(),
                size: 0,
            },
            header: Some(text.into()),
            favicon: String::new(),
            group: String::new(),
            tag: 0,
        }
    }

    fn is_header(&self) -> bool {
        self.header.is_some()
    }

    /// Whether a widget showing `self` already shows `other`, its buttons aside.
    fn shows_same(&self, other: &Self) -> bool {
        self.id == other.id
            && self.title == other.title
            && self.subtitle == other.subtitle
            && self.header == other.header
            && self.favicon == other.favicon
            && self.group == other.group
            && self.tag == other.tag
            && self.image.shows_same(&other.image)
    }
}

mod imp {
    use std::cell::RefCell;

    use gtk::glib;
    use gtk::subclass::prelude::*;

    use super::MediaRow;

    #[derive(Default)]
    pub struct MediaListRowModel {
        pub row: RefCell<Option<MediaRow>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MediaListRowModel {
        const NAME: &'static str = "BigPlayerMediaRowModel";
        type Type = super::MediaListRowModel;
    }

    impl ObjectImpl for MediaListRowModel {}
}

glib::wrapper! {
    /// GObject wrapper holding one [`MediaRow`] for the list model.
    pub struct MediaListRowModel(ObjectSubclass<imp::MediaListRowModel>);
}

impl MediaListRowModel {
    fn new(row: MediaRow) -> Self {
        let media_row_model: Self = glib::Object::new();
        *media_row_model.imp().row.borrow_mut() = Some(row);
        media_row_model
    }

    fn row(&self) -> MediaRow {
        self.imp()
            .row
            .borrow()
            .clone()
            .expect("MediaListRowModel initialized")
    }

    fn shows_same(&self, row: &MediaRow) -> bool {
        self.imp()
            .row
            .borrow()
            .as_ref()
            .is_some_and(|shown| shown.shows_same(row))
    }
}

/// Builds the action buttons of a row.
type SuffixBuilder = Rc<dyn Fn(&MediaRow) -> Vec<gtk::Widget>>;

/// CSS class of an item row, for the stylesheet.
const ROW_CLASS: &str = "media-list-row";
/// CSS class applied to the currently-playing row.
const NOW_PLAYING_CLASS: &str = "radio-now-playing";

/// A recycling media list. Replace its contents with [`set_items`](Self::set_items);
/// update the highlight with [`set_now_playing`](Self::set_now_playing).
pub struct MediaListView {
    /// The `ListView`; the caller parks it in a `ScrolledWindow`.
    pub widget: gtk::Widget,
    store: gtk::gio::ListStore,
    now_playing: Rc<RefCell<String>>,
    /// The list items the factory set up, to find the one holding the focus.
    list_items: Rc<RefCell<Vec<glib::WeakRef<gtk::ListItem>>>>,
    build_suffix: SuffixBuilder,
}

impl MediaListView {
    /// Build a virtualized list. `on_activate(row)` fires on row activation (never
    /// for headers); `build_suffix(row)` returns the per-row action buttons,
    /// rebuilt on each (visible) bind and each [`set_items`](Self::set_items).
    pub fn new(
        on_activate: impl Fn(&MediaRow) + 'static,
        build_suffix: impl Fn(&MediaRow) -> Vec<gtk::Widget> + 'static,
    ) -> Self {
        let store = gtk::gio::ListStore::new::<MediaListRowModel>();
        let selection = gtk::NoSelection::new(Some(store.clone()));
        let now_playing = Rc::new(RefCell::new(String::new()));
        let image_cache = Rc::new(RefCell::new(FaviconLruCache::default()));
        let factory = gtk::SignalListItemFactory::new();
        let list_items = Rc::new(RefCell::new(Vec::new()));
        let build_suffix: SuffixBuilder = Rc::new(build_suffix);
        wire_factory(
            &factory,
            &now_playing,
            &image_cache,
            &list_items,
            Rc::clone(&build_suffix),
        );

        let view = gtk::ListView::builder()
            .model(&selection)
            .factory(&factory)
            .single_click_activate(true)
            .css_classes(["navigation-sidebar", "media-list"])
            .build();
        let store_for_activate = store.clone();
        view.connect_activate(move |_, position| {
            if let Some(media_row_model) = store_for_activate
                .item(position)
                .and_downcast::<MediaListRowModel>()
            {
                let row = media_row_model.row();
                if !row.is_header() {
                    on_activate(&row);
                }
            }
        });

        Self {
            widget: view.upcast(),
            store,
            now_playing,
            list_items,
            build_suffix,
        }
    }

    /// Replace the list contents. Rows that stay the same at either end of the
    /// list keep their widgets, so the scroll position and the keyboard focus
    /// stay with them; only their action buttons are built again.
    /// A replaced row that held the focus gets it back when it is still listed,
    /// in its own section first (a saved station may also be in Explore).
    pub fn set_items(&self, rows: Vec<MediaRow>) {
        let shown = self.store.n_items();
        let new_len = u32::try_from(rows.len()).unwrap_or(u32::MAX);
        let same = |position: u32, row: &MediaRow| {
            self.store
                .item(position)
                .and_downcast::<MediaListRowModel>()
                .is_some_and(|model| model.shows_same(row))
        };
        let start = (0..shown)
            .zip(&rows)
            .take_while(|(position, row)| same(*position, row))
            .fold(0, |kept, _| kept + 1);
        let kept_end = (start..shown)
            .rev()
            .zip(rows[start as usize..].iter().rev())
            .take_while(|(position, row)| same(*position, row))
            .fold(0, |kept, _| kept + 1);
        let removed = start..shown - kept_end;
        let added = start..new_len - kept_end;

        self.rebuild_suffixes(&removed);
        if removed.is_empty() && added.is_empty() {
            return;
        }
        let focused = self
            .focused_row()
            .filter(|(position, _, _)| removed.contains(position))
            .and_then(|(_, id, tag)| {
                rows.iter()
                    .position(|row| row.id == id && row.tag == tag)
                    .or_else(|| rows.iter().position(|row| row.id == id))
            });
        let models: Vec<MediaListRowModel> = rows
            .into_iter()
            .skip(added.start as usize)
            .take(added.len())
            .map(MediaListRowModel::new)
            .collect();
        self.store
            .splice(removed.start, removed.end - removed.start, &models);
        if let Some(position) = focused.and_then(|p| u32::try_from(p).ok())
            && let Some(view) = self.widget.downcast_ref::<gtk::ListView>()
        {
            view.scroll_to(position, gtk::ListScrollFlags::FOCUS, None);
        }
    }

    /// Show the list from its first row, for contents the person just asked for.
    pub fn scroll_to_top(&self) {
        if let Some(view) = self.widget.downcast_ref::<gtk::ListView>()
            && !self.is_empty()
        {
            view.scroll_to(0, gtk::ListScrollFlags::NONE, None);
        }
    }

    /// Build the action buttons of the realized rows again, except of those at
    /// `replaced`, which are about to be bound anew. A button that held the
    /// focus passes it to the one that takes its place.
    fn rebuild_suffixes(&self, replaced: &std::ops::Range<u32>) {
        let focus = self.widget.root().and_then(|root| root.focus());
        let list_items: Vec<gtk::ListItem> = self
            .list_items
            .borrow()
            .iter()
            .filter_map(glib::WeakRef::upgrade)
            .collect();
        for list_item in list_items {
            let Some(model) = list_item.item().and_downcast::<MediaListRowModel>() else {
                continue;
            };
            let row = model.row();
            if row.is_header() || replaced.contains(&list_item.position()) {
                continue;
            }
            let Some((_, _, suffix)) = list_item
                .child()
                .and_downcast::<gtk::Box>()
                .and_then(|row_box| row_parts(&row_box))
            else {
                continue;
            };
            let old: Vec<gtk::Widget> = big_gtk_kit::widget_tree::children(&suffix).collect();
            let new = (self.build_suffix)(&row);
            for widget in &new {
                suffix.append(widget);
            }
            let focused = old
                .iter()
                .rposition(|widget| focus.as_ref() == Some(widget))
                .map(|index| old.len() - index);
            // Counted from the end: the record button comes and goes in front.
            if let Some(from_end) = focused {
                let successor = new.len().checked_sub(from_end).and_then(|at| new.get(at));
                if !successor.is_some_and(WidgetExt::grab_focus)
                    && let Some(cell) = list_item.child().and_then(|row| row.parent())
                {
                    cell.grab_focus();
                }
            }
            for widget in old {
                suffix.remove(&widget);
            }
        }
    }

    /// The position, id and tag of the item row holding the keyboard focus.
    fn focused_row(&self) -> Option<(u32, String, u32)> {
        let focus = self.widget.root()?.focus()?;
        let list_item = self
            .list_items
            .borrow()
            .iter()
            .filter_map(glib::WeakRef::upgrade)
            .find(|list_item| {
                list_item
                    .child()
                    .and_then(|row| row.parent())
                    .is_some_and(|cell| focus == cell || focus.is_ancestor(&cell))
            })?;
        let model = list_item.item().and_downcast::<MediaListRowModel>()?;
        let row = model.imp().row.borrow();
        row.as_ref()
            .filter(|row| !row.is_header())
            .map(|row| (list_item.position(), row.id.clone(), row.tag))
    }

    /// Number of rows currently in the model.
    #[must_use]
    pub fn len(&self) -> u32 {
        self.store.n_items()
    }

    /// Whether the list is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.store.n_items() == 0
    }

    /// Set the now-playing id and refresh the highlight on the realized rows
    /// only (no rebuild, no full-tree walk).
    pub fn set_now_playing(&self, id: &str) {
        id.clone_into(&mut self.now_playing.borrow_mut());
        let list_items = self.list_items.borrow();
        let rows = list_items
            .iter()
            .filter_map(glib::WeakRef::upgrade)
            .filter_map(|list_item| list_item.child().and_downcast::<gtk::Box>());
        for row in rows {
            let playing = !id.is_empty() && row.widget_name() == id;
            toggle_class(&row, NOW_PLAYING_CLASS, playing);
        }
    }
}

/// Wire the factory's setup/bind/unbind. Setup builds the row shell once; bind
/// fills it from the bound `MediaListRowModel` and starts the image fetch for
/// visible rows only; unbind cancels the fetch and clears per-bind widgets.
fn wire_factory(
    factory: &gtk::SignalListItemFactory,
    now_playing: &Rc<RefCell<String>>,
    image_cache: &Rc<RefCell<FaviconLruCache>>,
    list_items: &Rc<RefCell<Vec<glib::WeakRef<gtk::ListItem>>>>,
    build_suffix: SuffixBuilder,
) {
    let list_items = list_items.clone();
    factory.connect_setup(move |_, list_item| {
        let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let mut list_items = list_items.borrow_mut();
        list_items.retain(|kept| kept.upgrade().is_some());
        list_items.push(list_item.downgrade());
        let image = gtk::Image::builder()
            .pixel_size(24)
            .valign(gtk::Align::Center)
            .build();
        let title = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        let subtitle = gtk::Label::builder()
            .xalign(0.0)
            .visible(false)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["dim-label", "caption"])
            .build();
        let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
        text.set_hexpand(true);
        text.set_valign(gtk::Align::Center);
        text.append(&title);
        text.append(&subtitle);
        let suffix = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        suffix.set_valign(gtk::Align::Center);
        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(10)
            .css_classes([ROW_CLASS])
            .build();
        row.append(&image);
        row.append(&text);
        row.append(&suffix);
        list_item.set_child(Some(&row));
    });

    factory.connect_bind({
        let now_playing = now_playing.clone();
        let image_cache = image_cache.clone();
        move |_, list_item| {
            let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let Some(media_row_model) = list_item.item().and_downcast::<MediaListRowModel>() else {
                return;
            };
            let Some(row_box) = list_item.child().and_downcast::<gtk::Box>() else {
                return;
            };
            let media_row = media_row_model.row();
            let Some((image, text, suffix)) = row_parts(&row_box) else {
                return;
            };
            let Some(title) = text.first_child().and_downcast::<gtk::Label>() else {
                return;
            };
            let Some(subtitle) = text.last_child().and_downcast::<gtk::Label>() else {
                return;
            };

            // Section header: a heading, not activatable, no image/suffix.
            if let Some(heading) = &media_row.header {
                row_box.set_widget_name("");
                list_item.set_accessible_label(heading);
                list_item.set_activatable(false);
                image.set_visible(false);
                suffix.set_visible(false);
                title.set_label(heading);
                title.set_css_classes(&["heading"]);
                subtitle.set_visible(false);
                toggle_class(&row_box, NOW_PLAYING_CLASS, false);
                return;
            }

            list_item.set_activatable(true);
            row_box.set_widget_name(&media_row.id);
            list_item.set_accessible_label(&media_row.title);
            image.set_visible(true);
            suffix.set_visible(true);
            title.set_css_classes(&[]);
            title.set_label(&media_row.title);
            match &media_row.subtitle {
                Some(text) if !text.is_empty() => {
                    subtitle.set_label(text);
                    subtitle.set_visible(true);
                }
                _ => subtitle.set_visible(false),
            }
            bind_image(&image, &media_row.image, &image_cache, list_item);

            // Rebuild the action buttons for this bind (visible rows only).
            while let Some(child) = suffix.first_child() {
                suffix.remove(&child);
            }
            for widget in build_suffix(&media_row) {
                suffix.append(&widget);
            }

            let playing = {
                let current = now_playing.borrow();
                !current.is_empty() && *current == media_row.id
            };
            toggle_class(&row_box, NOW_PLAYING_CLASS, playing);
        }
    });

    factory.connect_unbind(|_, list_item| {
        let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        // An in-flight image fetch for this slot is dropped at completion (its
        // bound-row check fails once the slot rebinds); just clear per-bind
        // widgets here.
        if let Some(row_box) = list_item.child().and_downcast::<gtk::Box>() {
            let Some((_, _, suffix)) = row_parts(&row_box) else {
                return;
            };
            while let Some(child) = suffix.first_child() {
                suffix.remove(&child);
            }
        }
    });
}

/// (image, text-box, suffix-box) from a row built in `setup`.
fn row_parts(row_box: &gtk::Box) -> Option<(gtk::Image, gtk::Box, gtk::Box)> {
    let image = row_box.first_child().and_downcast::<gtk::Image>()?;
    let text = image.next_sibling().and_downcast::<gtk::Box>()?;
    let suffix = row_box.last_child().and_downcast::<gtk::Box>()?;
    Some((image, text, suffix))
}

/// Set the row image: initials/icon are instant; a remote image shows its
/// initials fallback immediately, serves the mem cache, and otherwise fetches
/// off-thread for this VISIBLE row, guarded by a per-slot token so a recycle
/// drops the stale result.
fn bind_image(
    image: &gtk::Image,
    source: &RowImage,
    cache: &Rc<RefCell<FaviconLruCache>>,
    list_item: &gtk::ListItem,
) {
    image.set_pixel_size(source.size().max(1));
    match source {
        RowImage::Initials { text, size } => {
            set_initials(image, text, *size);
        }
        RowImage::Icon { name, .. } => {
            image.set_icon_name(Some(name));
        }
        RowImage::Remote {
            url,
            initials,
            size,
            fetch,
        } => {
            if let Some(texture) = cache.borrow_mut().0.get(url) {
                image.set_paintable(Some(texture));
                return;
            }
            set_initials(image, initials, *size);
            if url.is_empty() {
                return;
            }
            let image_weak = image.downgrade();
            let cache = cache.clone();
            let cache_key = url.clone();
            let fetch_url = url.clone();
            let size = *size;
            let fetch = fetch.clone();
            let list_item_weak = list_item.downgrade();
            big_media_components::player_chrome::spawn_blocking_result(
                move || {
                    fetch(&fetch_url).and_then(|image_bytes| bytes_to_texture(&image_bytes, size))
                },
                move |texture| {
                    let Some(texture) = texture else { return };
                    // Cache under the fetched URL regardless of recycling.
                    cache.borrow_mut().0.put(cache_key.clone(), texture.clone());
                    // Drop the visible set if this slot has since recycled to a
                    // different row (no per-slot token needed: the bound
                    // MediaListRowModel changes on rebind).
                    let still_bound = list_item_weak
                        .upgrade()
                        .and_then(|item| item.item())
                        .and_downcast::<MediaListRowModel>()
                        .is_some_and(|media_row_model| {
                            matches!(
                                media_row_model.row().image,
                                RowImage::Remote { url, .. } if url == cache_key
                            )
                        });
                    if !still_bound {
                        return;
                    }
                    if let Some(image) = image_weak.upgrade() {
                        image.set_paintable(Some(&texture));
                    }
                },
            );
        }
    }
}

fn set_initials(image: &gtk::Image, text: &str, size: i32) {
    if let Some(texture) = initials_texture(text, size.max(1)) {
        image.set_paintable(Some(&texture));
    } else {
        image.set_icon_name(Some("audio-x-generic-symbolic"));
    }
}

fn bytes_to_texture(image_bytes: &[u8], size: i32) -> Option<gdk::Texture> {
    big_media_components::media::images::bytes_to_thumbnail(image_bytes, size.max(1))
}

fn toggle_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str) -> MediaRow {
        MediaRow {
            id: id.to_owned(),
            title: id.to_owned(),
            subtitle: None,
            image: RowImage::Initials {
                text: id.to_owned(),
                size: 24,
            },
            header: None,
            favicon: String::new(),
            group: String::new(),
            tag: 0,
        }
    }

    fn rows(ids: impl IntoIterator<Item = u32>) -> Vec<MediaRow> {
        ids.into_iter().map(|id| row(&id.to_string())).collect()
    }

    fn iterate_for(milliseconds: u64) {
        let context = glib::MainContext::default();
        let end = std::time::Instant::now() + std::time::Duration::from_millis(milliseconds);
        while std::time::Instant::now() < end {
            while context.pending() {
                context.iteration(false);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn shown_in_window(list: &MediaListView) -> (gtk::Window, gtk::Adjustment) {
        let scroll = gtk::ScrolledWindow::builder().child(&list.widget).build();
        let window = gtk::Window::builder()
            .default_width(300)
            .default_height(400)
            .child(&scroll)
            .build();
        window.present();
        iterate_for(300);
        (window, scroll.vadjustment())
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn unchanged_rows_keep_scroll_and_focus() {
        gtk::init().unwrap();
        let button_label = Rc::new(RefCell::new("Record"));
        let list = MediaListView::new(|_| {}, {
            let button_label = button_label.clone();
            move |_| vec![gtk::Button::with_label(&button_label.borrow()).upcast()]
        });
        list.set_items(rows(0..100));
        let (window, scrolled) = shown_in_window(&list);
        let view = list.widget.downcast_ref::<gtk::ListView>().unwrap();
        view.scroll_to(50, gtk::ListScrollFlags::FOCUS, None);
        iterate_for(200);
        scrolled.set_value(scrolled.value() + 60.0);
        iterate_for(200);
        let before = scrolled.value();
        assert!(before > 0.0);
        let focus = || GtkWindowExt::focus(&window).unwrap();
        let cell = focus();

        *button_label.borrow_mut() = "Stop";
        list.set_items(rows(0..100));
        iterate_for(200);
        assert_eq!(scrolled.value(), before);
        assert_eq!(focus(), cell);
        let row_box = cell.first_child().and_downcast::<gtk::Box>().unwrap();
        let suffix = row_parts(&row_box).unwrap().2;
        let button = suffix.first_child().and_downcast::<gtk::Button>().unwrap();
        assert_eq!(button.label().as_deref(), Some("Stop"));

        assert!(button.grab_focus());
        list.set_items(rows(0..101));
        iterate_for(200);
        assert_eq!(list.len(), 101);
        assert_eq!(focus(), suffix.first_child().unwrap());

        list.set_items(rows((0..20).chain(30..40)));
        iterate_for(200);
        assert_eq!(list.len(), 30);
        let shown: Vec<String> = (0..30)
            .filter_map(|at| list.store.item(at).and_downcast::<MediaListRowModel>())
            .map(|model| model.row().id)
            .collect();
        let expected: Vec<String> = (0..20)
            .chain(30..40)
            .map(|id: u32| id.to_string())
            .collect();
        assert_eq!(shown, expected);
        list.set_items(Vec::new());
        assert!(list.is_empty());
        window.destroy();
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn activated_row_is_the_chosen_one() {
        gtk::init().unwrap();
        let activated = Rc::new(RefCell::new(Vec::new()));
        let list = MediaListView::new(
            {
                let activated = Rc::clone(&activated);
                move |row| activated.borrow_mut().push(row.title.clone())
            },
            |_| Vec::new(),
        );
        list.set_items(
            ["First", "Second"]
                .map(|title| MediaRow {
                    title: title.to_owned(),
                    ..row("http://tv.test/channel")
                })
                .into(),
        );
        let view = list.widget.downcast_ref::<gtk::ListView>().unwrap();
        view.emit_by_name::<()>("activate", &[&1_u32]);
        assert_eq!(*activated.borrow(), ["Second"]);
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn fetched_picture_shows_on_its_row() {
        gtk::init().unwrap();
        let picture = gtk::gdk::MemoryTexture::new(
            1,
            1,
            gtk::gdk::MemoryFormat::R8g8b8a8,
            &glib::Bytes::from_static(&[255, 0, 0, 255]),
            4,
        )
        .save_to_png_bytes()
        .to_vec();
        let list = MediaListView::new(|_| {}, |_| Vec::new());
        list.set_items(vec![MediaRow {
            image: RowImage::Remote {
                url: "http://logo.test/logo.png".into(),
                initials: "One".into(),
                size: 24,
                fetch: Arc::new(move |_| {
                    std::thread::sleep(std::time::Duration::from_millis(1000));
                    Some(picture.clone())
                }),
            },
            ..row("http://tv.test/channel")
        }]);
        let picture_shown = || {
            let list_items = list.list_items.borrow();
            let row_box = list_items[0].upgrade().unwrap().child();
            let row_box = row_box.and_downcast::<gtk::Box>().unwrap();
            row_parts(&row_box).unwrap().0.paintable()
        };
        let (window, _) = shown_in_window(&list);
        let initials = picture_shown();
        let mut waited = 0;
        while picture_shown() == initials && waited < 5000 {
            iterate_for(100);
            waited += 100;
        }
        assert_ne!(picture_shown(), initials);
        window.destroy();
    }
}
