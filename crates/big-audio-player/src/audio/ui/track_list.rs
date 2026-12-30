//! The queue's track list: one drawn `ItemView`.
//!
//! Drawn because `GtkColumnView` keeps thousands of widgets alive for a long
//! queue. The columns, their words, their order and what a press on a heading
//! means live here; the panel says how the playing track is known and what a
//! drag or a drop carries.

use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::rc::Rc;

use adw::prelude::*;
use big_item_view::{
    Column as ViewColumn, ColumnHeader, ColumnShows, Geometry, ItemContent, ItemPresenter, ItemView,
};
use big_media_app::mpris::PlaybackStatus;
use big_media_components::playlist_order::natural_cmp;
use gtk::{gdk, gio, glib};

use big_media_data::db::models::Track;
use big_media_data::i18n::i18n;

/// A column the queue can show. The order is each column's id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Column {
    /// The row's place in the queue.
    Position,
    Title,
    Artist,
    Album,
    Duration,
    Genre,
    Year,
    Bitrate,
    Format,
    Rating,
    /// The panel's button at the end of a row.
    Action,
}

impl Column {
    pub(super) const ALL: [Self; 11] = [
        Self::Position,
        Self::Title,
        Self::Artist,
        Self::Album,
        Self::Duration,
        Self::Genre,
        Self::Year,
        Self::Bitrate,
        Self::Format,
        Self::Rating,
        Self::Action,
    ];

    pub(super) fn id(self) -> u32 {
        self as u32
    }

    pub(super) fn from_id(id: u32) -> Option<Self> {
        Self::ALL.get(id as usize).copied()
    }

    /// The column's name in the saved layout, the same in every language.
    fn key(self) -> &'static str {
        match self {
            Self::Position => "position",
            Self::Title => "title",
            Self::Artist => "artist",
            Self::Album => "album",
            Self::Duration => "duration",
            Self::Genre => "genre",
            Self::Year => "year",
            Self::Bitrate => "bitrate",
            Self::Format => "format",
            Self::Rating => "rating",
            Self::Action => "action",
        }
    }

    pub(super) fn title(self) -> String {
        match self {
            Self::Position => "#".to_owned(),
            Self::Title => i18n("Title"),
            Self::Artist => i18n("Artist"),
            Self::Album => i18n("Album"),
            Self::Duration => i18n("Duration"),
            Self::Genre => i18n("Genre"),
            Self::Year => i18n("Year"),
            Self::Bitrate => i18n("Bitrate"),
            Self::Format => i18n("Format"),
            Self::Rating => i18n("Rating"),
            Self::Action => String::new(),
        }
    }

    fn default_width(self) -> i32 {
        match self {
            Self::Position => 44,
            Self::Title => 200,
            Self::Artist | Self::Album => 150,
            Self::Duration => 84,
            Self::Format => 72,
            Self::Genre => 100,
            Self::Year => 60,
            Self::Bitrate | Self::Rating => 90,
            Self::Action => 36,
        }
    }

    fn xalign(self) -> f32 {
        match self {
            Self::Position | Self::Duration | Self::Year | Self::Bitrate => 1.0,
            Self::Action => 0.5,
            _ => 0.0,
        }
    }

    /// Whether the list can be sorted by it, and the person can hide it.
    fn is_data(self) -> bool {
        !matches!(self, Self::Position | Self::Action)
    }

    /// The words the column shows for `track` at queue `position`.
    pub(super) fn cell(self, track: &Track, position: u32) -> String {
        match self {
            Self::Position => (position + 1).to_string(),
            Self::Title => track.display_title().into_owned(),
            Self::Artist => track.display_artist().to_owned(),
            Self::Album => track.display_album().to_owned(),
            Self::Duration if track.duration_secs > 0.0 => {
                big_media_components::time::playback_time(track.duration_secs)
            }
            Self::Genre => track.genre.clone().unwrap_or_default(),
            Self::Year => track.year.map_or_default(|year| year.to_string()),
            Self::Bitrate => track.bitrate.map_or_default(|bps| {
                big_media_components::audio::labels::bitrate_kbps_label_from_bps(bps.into())
            }),
            Self::Format => track.format.clone().unwrap_or_default(),
            Self::Duration | Self::Rating | Self::Action => String::new(),
        }
    }

    /// How two tracks compare by this column, ascending.
    pub(super) fn compare(self, a: &Track, b: &Track) -> Ordering {
        let text = |key: fn(&Track) -> &str| natural_cmp(key(a), key(b));
        match self {
            Self::Title => natural_cmp(&a.display_title(), &b.display_title()),
            Self::Artist => text(Track::display_artist),
            Self::Album => text(Track::display_album),
            Self::Duration => a.duration_secs.total_cmp(&b.duration_secs),
            Self::Genre => text(|t| t.genre.as_deref().unwrap_or("")),
            Self::Year => a.year.unwrap_or(0).cmp(&b.year.unwrap_or(0)),
            Self::Bitrate => a.bitrate.unwrap_or(0).cmp(&b.bitrate.unwrap_or(0)),
            Self::Format => text(|t| t.format.as_deref().unwrap_or("")),
            Self::Rating => a.rating.cmp(&b.rating),
            Self::Position | Self::Action => Ordering::Equal,
        }
    }
}

/// The entry of the saved layout that names the hidden columns; no column's key.
const HIDDEN_COLUMNS: &str = "hidden";

/// The space on each side of a cell's words.
const CELL_PADDING: i32 = 12;

/// The queue's columns: which, in what order, how wide, sorted by which.
#[derive(Clone, Debug)]
pub(super) struct Columns {
    order: Vec<Column>,
    hidden: Vec<Column>,
    widths: Vec<i32>,
    sort: Option<(Column, gtk::SortType)>,
}

impl Columns {
    /// The queue: its place, title, artist, duration and a remove button.
    pub(super) fn queue() -> Self {
        Self {
            order: Column::ALL.to_vec(),
            hidden: vec![
                Column::Album,
                Column::Genre,
                Column::Year,
                Column::Bitrate,
                Column::Format,
                Column::Rating,
            ],
            widths: Column::ALL
                .iter()
                .map(|column| column.default_width())
                .collect(),
            sort: None,
        }
    }

    pub(super) fn shown(&self, column: Column) -> bool {
        !self.hidden.contains(&column)
    }

    /// The columns the person can show or hide, in order.
    pub(super) fn toggleable(&self) -> impl Iterator<Item = Column> + '_ {
        self.order
            .iter()
            .copied()
            .filter(|column| column.is_data() && *column != Column::Title)
    }

    pub(super) fn toggle(&mut self, column: Column) {
        if let Some(at) = self.hidden.iter().position(|hidden| *hidden == column) {
            self.hidden.remove(at);
        } else if column.is_data() && column != Column::Title {
            self.hidden.push(column);
        }
    }

    pub(super) fn resize(&mut self, column: Column, width: i32) {
        if let Some(slot) = self.widths.get_mut(column.id() as usize) {
            // Title takes what the others leave, so a width of its own would
            // only push them out of a narrower window.
            if column != Column::Title {
                *slot = width.clamp(24, 800);
            }
        }
    }

    /// Move `column` to `to`, counted among the shown columns.
    pub(super) fn reorder(&mut self, column: Column, to: u32) {
        let shown: Vec<Column> = self
            .order
            .iter()
            .copied()
            .filter(|c| self.shown(*c))
            .collect();
        let Some(&target) = shown.get(to as usize) else {
            return;
        };
        let (Some(from), Some(at)) = (
            self.order.iter().position(|c| *c == column),
            self.order.iter().position(|c| *c == target),
        ) else {
            return;
        };
        let moved = self.order.remove(from);
        self.order.insert(at, moved);
    }

    /// Sort by `column`: ascending, or turned round when sorted by it already.
    /// `None` for a column that does not sort.
    pub(super) fn sort_by(&mut self, column: Column) -> Option<(Column, gtk::SortType)> {
        if !column.is_data() {
            return None;
        }
        let direction = match self.sort {
            Some((sorted, gtk::SortType::Ascending)) if sorted == column => {
                gtk::SortType::Descending
            }
            _ => gtk::SortType::Ascending,
        };
        self.sort = Some((column, direction));
        self.sort
    }

    /// Forget the heading `tracks` are sorted by unless they still are. True
    /// when it was forgotten.
    fn drop_stale_sort(&mut self, tracks: &[Track]) -> bool {
        let is_stale = self.sort.is_some_and(|(column, way)| {
            let wrong = match way {
                gtk::SortType::Descending => Ordering::Less,
                _ => Ordering::Greater,
            };
            !tracks.is_sorted_by(|a, b| column.compare(a, b) != wrong)
        });
        if is_stale {
            self.sort = None;
        }
        is_stale
    }

    /// The layout the settings keep: `key=width` for each column, in order,
    /// then `hidden=key+key…`.
    pub(super) fn layout_spec(&self) -> String {
        let widths: Vec<String> = self
            .order
            .iter()
            .map(|column| format!("{}={}", column.key(), self.widths[column.id() as usize]))
            .collect();
        let hidden: Vec<&str> = self.hidden.iter().map(|column| column.key()).collect();
        format!("{},{HIDDEN_COLUMNS}={}", widths.join(","), hidden.join("+"))
    }

    /// Take a saved layout. A column it does not name keeps its width and
    /// whether it shows, after the column it follows by default; without a
    /// `hidden` entry, as saved before there was one, so does every column.
    pub(super) fn apply_layout(&mut self, spec: &str) {
        let mut named: Vec<Column> = Vec::new();
        let mut hidden = None;
        for (name, value) in spec.split(',').filter_map(|entry| entry.split_once('=')) {
            if name == HIDDEN_COLUMNS {
                hidden = Some(value);
                continue;
            }
            // Widths saved before the stable keys are named by the heading.
            let column = Column::ALL
                .into_iter()
                .find(|c| !name.is_empty() && (c.key() == name || c.title() == name));
            if let Some(column) = column {
                if let Ok(width) = value.parse::<i32>() {
                    self.resize(column, width);
                }
                if !named.contains(&column) {
                    named.push(column);
                }
            }
        }
        if let Some(hidden) = hidden {
            let hidden: Vec<&str> = hidden.split('+').collect();
            for &column in &named {
                if self.shown(column) == hidden.contains(&column.key()) {
                    self.toggle(column);
                }
            }
        }
        let mut before = None;
        for column in Column::ALL {
            if !named.contains(&column) {
                let after = before.and_then(|before| named.iter().position(|c| *c == before));
                named.insert(after.map_or(0, |at| at + 1), column);
            }
            before = Some(column);
        }
        self.order = named;
    }

    /// The view's shape for these columns, none narrower than what
    /// `widest_words` says it must show.
    pub(super) fn geometry(&self, widest_words: impl Fn(Column) -> i32) -> Geometry {
        let mut geometry = Geometry::rows(0);
        // 48 px from one row to the next: a long list of short rows is hard
        // to follow across its columns.
        geometry.margin = (2, 6);
        geometry.padding = CELL_PADDING;
        geometry.columns = self
            .order
            .iter()
            .copied()
            .filter(|column| self.shown(*column))
            .map(|column| ViewColumn {
                id: column.id(),
                title: column.title(),
                shows: match column {
                    Column::Title => ColumnShows::Primary,
                    Column::Rating => ColumnShows::Stars(0),
                    Column::Action => ColumnShows::Button("edit-delete-symbolic"),
                    other => ColumnShows::Cell(other.id() as usize),
                },
                width: self.widths[column.id() as usize]
                    .max(widest_words(column) + 2 * CELL_PADDING),
                expand: column == Column::Title,
                xalign: column.xalign(),
                sort: self
                    .sort
                    .filter(|(sorted, _)| *sorted == column)
                    .map(|(_, way)| way),
            })
            .collect();
        geometry
    }
}

/// The track a queue item holds.
pub(super) fn track_of(item: &glib::Object) -> Option<std::cell::Ref<'_, Track>> {
    Some(
        item.downcast_ref::<glib::BoxedAnyObject>()?
            .borrow::<Track>(),
    )
}

/// Press the `star`th star of the row at `position`: that rating shows at
/// once, or none when it was the track's already. The track's id and new
/// rating for the shell to keep; `None` for a track outside the library, whose
/// rating nothing would keep.
pub(super) fn press_star(store: &gio::ListStore, position: u32, star: i32) -> Option<(i64, i32)> {
    let item = store
        .item(position)?
        .downcast::<glib::BoxedAnyObject>()
        .ok()?;
    let mut track = item.borrow_mut::<Track>();
    if !track.in_library() {
        return None;
    }
    track.rating = if track.rating == star { 0 } else { star };
    Some((track.id, track.rating))
}

/// What dragging these positions carries.
pub(super) type Drag = Box<dyn Fn(&[u32]) -> Option<gdk::ContentProvider>>;
/// Take a drop on a position (the end when `None`).
pub(super) type Receive = Box<dyn Fn(Option<u32>, &glib::Value) -> bool>;

/// What the queue does beyond showing tracks.
pub(super) struct Behavior {
    /// How an item plays: `Stopped` for every one but the current.
    pub(super) playback: Box<dyn Fn(&glib::Object) -> PlaybackStatus>,
    pub(super) drag: Option<Drag>,
    pub(super) drop: Option<Receive>,
}

/// What the queue view asks about its tracks.
pub(super) struct TrackPresenter {
    behavior: Behavior,
}

impl ItemPresenter for TrackPresenter {
    fn content(&self, position: u32, item: &glib::Object, out: &mut ItemContent) {
        let Some(track) = track_of(item) else {
            return;
        };
        out.title = track.display_title().into_owned();
        let playback = (self.behavior.playback)(item);
        out.emphasized = playback != PlaybackStatus::Stopped;
        out.cells = Column::ALL
            .iter()
            .map(|column| column.cell(&track, position))
            .collect();
        if let Some(marker) = playback_marker(playback) {
            marker.clone_into(&mut out.cells[Column::Position.id() as usize]);
        }
        out.ratings = vec![u8::try_from(track.rating.clamp(0, 5)).unwrap_or(0)];
        let mut said = Vec::new();
        if !track.display_artist().is_empty() {
            said.push(track.display_artist().to_owned());
        }
        if track.duration_secs > 0.0 {
            said.push(big_media_components::time::playback_time(
                track.duration_secs,
            ));
        }
        if track.rating > 0 {
            said.push(i18n("{} of 5 stars").replace("{}", &track.rating.to_string()));
        }
        match playback {
            PlaybackStatus::Playing => said.push(i18n("Playing")),
            PlaybackStatus::Paused => said.push(i18n("Paused")),
            PlaybackStatus::Stopped => {}
        }
        out.accessible_description = (!said.is_empty()).then(|| said.join(", "));
    }

    fn title(&self, _position: u32, item: &glib::Object) -> String {
        track_of(item).map_or_default(|track| track.display_title().into_owned())
    }

    fn drag_content(&self, positions: &[u32]) -> Option<gdk::ContentProvider> {
        self.behavior.drag.as_ref()?(positions)
    }

    fn accepts_drop(&self, _target: Option<u32>) -> bool {
        self.behavior.drop.is_some()
    }

    fn receive_drop(
        &self,
        target: Option<u32>,
        value: &glib::Value,
        _action: gdk::DragAction,
    ) -> bool {
        self.behavior
            .drop
            .as_ref()
            .is_some_and(|drop| drop(target, value))
    }
}

/// The glyph that takes the current track's number in the `#` column; the
/// row's description says the state, so assistive technology never reads it.
/// U+FE0E keeps the emoji font from drawing it in color.
fn playback_marker(playback: PlaybackStatus) -> Option<&'static str> {
    match playback {
        PlaybackStatus::Playing => Some("\u{25B6}\u{FE0E}"),
        PlaybackStatus::Paused => Some("\u{23F8}\u{FE0E}"),
        PlaybackStatus::Stopped => None,
    }
}

/// One list: the view, its headings, and the columns behind them.
pub(super) struct TrackList {
    pub(super) view: ItemView,
    pub(super) header: ColumnHeader,
    pub(super) columns: Rc<RefCell<Columns>>,
}

/// What a list tells its panel.
pub(super) enum ListEvent {
    /// Sorted by a heading: the panel reorders its tracks with this order.
    Sorted(Column, gtk::SortType),
    /// The columns' widths, order or which show changed: save them.
    Layout(String),
    /// The star pressed on a row.
    Rate(u32, i32),
    /// The row's button pressed.
    Action(u32),
}

impl TrackList {
    pub(super) fn new(
        columns: Columns,
        behavior: Behavior,
        accessible_label: &str,
        on_event: impl Fn(ListEvent) + 'static,
    ) -> Self {
        let columns = Rc::new(RefCell::new(columns));
        let presenter = Rc::new(TrackPresenter { behavior });
        let view = ItemView::new(presenter, columns.borrow().geometry(|_| 0));
        show_columns(&view, &columns.borrow());
        view.set_stripes(true);
        view.set_vexpand(true);
        view.set_enable_rubberband(false);
        view.set_single_click_activate(false);
        view.update_property(&[gtk::accessible::Property::Label(accessible_label)]);
        let header = ColumnHeader::new(&view);
        let list = Self {
            view,
            header,
            columns,
        };
        list.wire(Rc::new(on_event));
        list
    }

    fn wire(&self, on_event: Rc<dyn Fn(ListEvent)>) {
        let (columns, view) = (Rc::clone(&self.columns), self.view.downgrade());
        let event = Rc::clone(&on_event);
        self.header.connect_sort_requested(move |_, id| {
            let sorted =
                Column::from_id(id).and_then(|column| columns.borrow_mut().sort_by(column));
            if let (Some((column, way)), Some(view)) = (sorted, view.upgrade()) {
                show_columns(&view, &columns.borrow());
                event(ListEvent::Sorted(column, way));
            }
        });
        let (columns, view) = (Rc::clone(&self.columns), self.view.downgrade());
        let event = Rc::clone(&on_event);
        self.header.connect_column_resized(move |_, id, width| {
            let Some(column) = Column::from_id(id) else {
                return;
            };
            columns.borrow_mut().resize(column, width);
            if let Some(view) = view.upgrade() {
                show_columns(&view, &columns.borrow());
                save_layout(&columns, &*event);
            }
        });
        let (columns, view) = (Rc::clone(&self.columns), self.view.downgrade());
        let event = Rc::clone(&on_event);
        self.header.connect_column_moved(move |_, id, to| {
            if let (Some(column), Some(view)) = (Column::from_id(id), view.upgrade()) {
                columns.borrow_mut().reorder(column, to);
                show_columns(&view, &columns.borrow());
                save_layout(&columns, &*event);
            }
        });
        let (columns, view) = (Rc::clone(&self.columns), self.view.downgrade());
        let event = Rc::clone(&on_event);
        self.header.connect_context_menu(move |header, _, x, y| {
            if let Some(view) = view.upgrade() {
                show_column_menu(header, &view, &columns, &event, x, y);
            }
        });
        let event = Rc::clone(&on_event);
        self.view
            .connect_cell_pressed(move |view, position, id, value| {
                match Column::from_id(id) {
                    Some(Column::Rating) => {
                        event(ListEvent::Rate(position, i32::try_from(value).unwrap_or(0)));
                        view.refresh(position..position + 1);
                    }
                    Some(Column::Action) => event(ListEvent::Action(position)),
                    _ => {}
                }
                view.grab_focus();
            });
    }

    /// Show the rows of `model`, their places whole however many come.
    pub(super) fn set_model(&self, model: &gtk::MultiSelection) {
        self.view.set_model(Some(model));
        let (columns, view) = (Rc::clone(&self.columns), self.view.downgrade());
        let digits = Cell::new(place_digits(model.n_items()));
        model.connect_items_changed(move |model, _, _, _| {
            let needed = place_digits(model.n_items());
            if digits.replace(needed) != needed
                && let Some(view) = view.upgrade()
            {
                show_columns(&view, &columns.borrow());
            }
        });
        show_columns(&self.view, &self.columns.borrow());
    }

    /// The queue holds `tracks`: a heading they are no longer sorted by loses
    /// its arrow.
    pub(super) fn follow_order(&self, tracks: &[Track]) {
        if self.columns.borrow_mut().drop_stale_sort(tracks) {
            show_columns(&self.view, &self.columns.borrow());
        }
    }

    /// Restore a saved layout without saving it back.
    pub(super) fn apply_layout(&self, spec: &str) {
        self.columns.borrow_mut().apply_layout(spec);
        show_columns(&self.view, &self.columns.borrow());
    }

    /// The headings over the list scrolled under them.
    pub(super) fn page(&self, scroll: &gtk::ScrolledWindow) -> gtk::Box {
        let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        page.append(&self.header);
        page.append(scroll);
        page
    }
}

/// Lay `view` out in `columns`, at the size its font has now. The place in the
/// queue and an hours-long duration always show whole.
fn show_columns(view: &ItemView, columns: &Columns) {
    let width = |text: &str| view.create_pango_layout(Some(text)).pixel_size().0;
    let last_place = "0".repeat(place_digits(view.model().map_or(0, |rows| rows.n_items())));
    view.set_geometry(columns.geometry(|column| match column {
        Column::Position => width(&last_place),
        Column::Duration => width("00:00:00").max(width(&column.title())),
        _ => 0,
    }));
}

/// The digits of the last place in a queue of `rows`.
fn place_digits(rows: u32) -> usize {
    rows.max(1).ilog10() as usize + 1
}

fn save_layout(columns: &RefCell<Columns>, event: &dyn Fn(ListEvent)) {
    let spec = columns.borrow().layout_spec();
    event(ListEvent::Layout(spec));
}

/// Which columns are shown, as checks under the heading pressed.
fn show_column_menu(
    header: &ColumnHeader,
    view: &ItemView,
    columns: &Rc<RefCell<Columns>>,
    on_event: &Rc<dyn Fn(ListEvent)>,
    x: f64,
    y: f64,
) {
    let menu = gio::Menu::new();
    let actions = gio::SimpleActionGroup::new();
    for column in columns.borrow().toggleable().collect::<Vec<_>>() {
        let name = format!("column-{}", column.id());
        let action = gio::SimpleAction::new_stateful(
            &name,
            None,
            &columns.borrow().shown(column).to_variant(),
        );
        let (columns, view) = (Rc::clone(columns), view.downgrade());
        let event = Rc::clone(on_event);
        action.connect_activate(move |action, _| {
            columns.borrow_mut().toggle(column);
            action.set_state(&columns.borrow().shown(column).to_variant());
            if let Some(view) = view.upgrade() {
                show_columns(&view, &columns.borrow());
            }
            save_layout(&columns, &*event);
        });
        actions.add_action(&action);
        menu.append(Some(&column.title()), Some(&format!("columns.{name}")));
    }
    let popover =
        big_relm4_components::layout::hamburger_menu::popover_menu(Some(menu.upcast_ref()));
    popover.insert_action_group("columns", Some(&actions));
    popover.set_has_arrow(false);
    popover.set_parent(header);
    popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    big_gtk_kit::popover::auto_unparent_on_close(&popover);
    popover.popup();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(title: &str, rating: i32) -> Track {
        let mut track = Track::new_external_path_with_title("/music/a.flac", Some(title.into()));
        track.rating = rating;
        track
    }

    /// What the queue draws and says for its first row in `playback`.
    fn queue_row(playback: PlaybackStatus) -> ItemContent {
        let presenter = TrackPresenter {
            behavior: Behavior {
                playback: Box::new(move |_| playback),
                drag: None,
                drop: None,
            },
        };
        let item = glib::BoxedAnyObject::new(track("Song", 0)).upcast();
        let mut out = ItemContent::default();
        presenter.content(0, &item, &mut out);
        out
    }

    #[test]
    fn current_track_keeps_its_marker_while_paused() {
        let position = Column::Position.id() as usize;
        for (playback, marker, state) in [
            (PlaybackStatus::Playing, "\u{25B6}\u{FE0E}", "Playing"),
            (PlaybackStatus::Paused, "\u{23F8}\u{FE0E}", "Paused"),
        ] {
            let row = queue_row(playback);
            assert!(row.emphasized, "{state}");
            assert_eq!(row.cells[position], marker);
            let description = row.accessible_description.unwrap_or_default();
            assert!(description.ends_with(state), "{description}");
        }
        let row = queue_row(PlaybackStatus::Stopped);
        assert!(!row.emphasized);
        assert_eq!(row.cells[position], "1");
    }

    #[test]
    fn untagged_description_skips_empty_artist() {
        let row = queue_row(PlaybackStatus::Paused);
        assert_eq!(row.accessible_description.as_deref(), Some("Paused"));
        let row = queue_row(PlaybackStatus::Stopped);
        assert_eq!(row.accessible_description, None);
    }

    #[test]
    fn duration_over_hour_shows_hours() {
        let mut long = track("Long", 0);
        long.duration_secs = 3661.0;
        assert_eq!(Column::Duration.cell(&long, 0), "1:01:01");
        long.duration_secs = 0.0;
        assert_eq!(Column::Duration.cell(&long, 0), "");
    }

    #[test]
    fn heading_click_cycles_sort_order() {
        let mut columns = Columns::queue();
        assert_eq!(columns.sort_by(Column::Position), None);
        assert_eq!(
            columns.sort_by(Column::Artist),
            Some((Column::Artist, gtk::SortType::Ascending))
        );
        assert_eq!(
            columns.sort_by(Column::Artist),
            Some((Column::Artist, gtk::SortType::Descending))
        );
        assert_eq!(
            columns.sort_by(Column::Title),
            Some((Column::Title, gtk::SortType::Ascending))
        );
    }

    #[test]
    fn reordered_queue_loses_sort() {
        let mut columns = Columns::queue();
        let (a, b) = (track("a", 0), track("b", 0));
        columns.sort_by(Column::Title);
        assert!(!columns.drop_stale_sort(&[a.clone(), a.clone(), b.clone()]));
        assert!(columns.drop_stale_sort(&[b.clone(), a.clone()]));
        assert_eq!(
            columns.sort_by(Column::Title),
            Some((Column::Title, gtk::SortType::Ascending)),
            "the next press starts over"
        );
        columns.sort_by(Column::Title);
        assert!(!columns.drop_stale_sort(&[b.clone(), a.clone()]));
        assert!(columns.drop_stale_sort(&[a, b]));
    }

    #[test]
    fn titles_ignore_case_ratings_numeric() {
        assert_eq!(
            Column::Title.compare(&track("abc", 0), &track("ABD", 0)),
            Ordering::Less
        );
        assert_eq!(
            Column::Rating.compare(&track("a", 4), &track("b", 2)),
            Ordering::Greater
        );
    }

    #[test]
    fn widths_round_trip_title_stays_visible() {
        let mut columns = Columns::queue();
        columns.resize(Column::Artist, 210);
        let spec = columns.layout_spec();
        let mut restored = Columns::queue();
        restored.apply_layout(&spec);
        assert_eq!(restored.widths, columns.widths);
        restored.apply_layout("Artist=abc,Nothing=99,=5");
        assert_eq!(restored.widths, columns.widths);
        assert_eq!(
            spec,
            "position=44,title=200,artist=210,album=150,duration=84,genre=100,\
             year=60,bitrate=90,format=72,rating=90,action=36,\
             hidden=album+genre+year+bitrate+format+rating"
        );
        restored.apply_layout("Album=180,#=50");
        assert_eq!(restored.widths[Column::Album.id() as usize], 180);
        assert_eq!(restored.widths[Column::Position.id() as usize], 50);

        columns.toggle(Column::Title);
        assert!(columns.shown(Column::Title));
        columns.toggle(Column::Album);
        assert!(columns.shown(Column::Album));
        columns.toggle(Column::Album);
        assert!(!columns.shown(Column::Album));
    }

    fn shown(columns: &Columns) -> Vec<Column> {
        let order = columns.order.iter().copied();
        order.filter(|column| columns.shown(*column)).collect()
    }

    /// Guards: the columns shown and their order.
    #[test]
    fn saved_layout_restores_order_and_hidden() {
        let mut columns = Columns::queue();
        columns.toggle(Column::Album);
        columns.toggle(Column::Duration);
        columns.reorder(Column::Artist, 0);
        let mut restored = Columns::queue();
        restored.apply_layout(&columns.layout_spec());
        assert_eq!(restored.order, columns.order);
        assert_eq!(
            shown(&restored),
            [
                Column::Artist,
                Column::Position,
                Column::Title,
                Column::Album,
                Column::Action
            ]
        );

        for column in Column::ALL {
            if !columns.shown(column) {
                columns.toggle(column);
            }
        }
        restored.apply_layout(&columns.layout_spec());
        assert_eq!(shown(&restored).len(), Column::ALL.len());
    }

    /// Guards: values of earlier and later versions load.
    #[test]
    fn foreign_layouts_keep_every_column() {
        let default = shown(&Columns::queue());
        // Only widths, as saved before the hidden columns were.
        let mut widths_only = Columns::queue();
        widths_only.apply_layout(
            "position=44,title=300,artist=210,album=150,duration=84,genre=100,\
             year=60,bitrate=90,format=72,rating=90,action=36",
        );
        assert_eq!(shown(&widths_only), default);
        assert_eq!(widths_only.widths[Column::Artist.id() as usize], 210);
        // Title takes what the others leave.
        assert_eq!(widths_only.widths[Column::Title.id() as usize], 200);

        // Unknown and repeated columns, and columns that cannot be hidden.
        let mut later = Columns::queue();
        later.apply_layout("mood=70,artist=150,title=200,artist=160,hidden=mood+title+artist+");
        assert_eq!(
            shown(&later),
            [
                Column::Position,
                Column::Duration,
                Column::Action,
                Column::Title,
            ]
        );
        assert_eq!(later.order.len(), Column::ALL.len());

        // A width that cannot be read loses only itself.
        let mut damaged = Columns::queue();
        damaged.apply_layout("title=200,artist=1x,album=,hidden=artist");
        assert!(!damaged.shown(Column::Artist) && damaged.shown(Column::Album));
        assert_eq!(
            damaged.widths[Column::Artist.id() as usize],
            Columns::queue().widths[Column::Artist.id() as usize]
        );

        for spec in ["", "hidden=", "hidden", ",=,"] {
            let mut columns = Columns::queue();
            columns.apply_layout(spec);
            assert_eq!(shown(&columns), default, "{spec}");
            assert_eq!(columns.order, Column::ALL, "{spec}");
        }
    }

    #[test]
    fn moved_heading_keeps_hidden_columns() {
        let mut columns = Columns::queue();
        // Shown: #, Title, Artist, Duration, (button). Artist to the front.
        columns.reorder(Column::Artist, 0);
        assert_eq!(
            shown(&columns)[..3],
            [Column::Artist, Column::Position, Column::Title]
        );
        assert_eq!(columns.order.len(), Column::ALL.len());
    }

    #[test]
    fn place_digits_follow_queue() {
        assert_eq!([0, 9, 10, 99, 100].map(place_digits), [1, 1, 2, 2, 3]);
    }

    #[test]
    fn geometry_places_stars_and_button() {
        let mut columns = Columns::queue();
        columns.toggle(Column::Rating);
        let geometry = columns.geometry(|column| match column {
            Column::Position | Column::Duration => 100,
            _ => 0,
        });
        let width = |id: Column| {
            geometry
                .columns
                .iter()
                .find(|c| c.id == id.id())
                .unwrap()
                .width
        };
        assert_eq!(width(Column::Duration), 100 + 2 * CELL_PADDING);
        assert_eq!(width(Column::Position), 100 + 2 * CELL_PADDING);
        assert_eq!(width(Column::Artist), Column::Artist.default_width());
        let shows: Vec<ColumnShows> = geometry.columns.iter().map(|c| c.shows).collect();
        assert!(shows.contains(&ColumnShows::Primary));
        assert!(shows.contains(&ColumnShows::Stars(0)));
        assert!(shows.contains(&ColumnShows::Button("edit-delete-symbolic")));
        assert_eq!(geometry.icon_size, 0);
    }
}
