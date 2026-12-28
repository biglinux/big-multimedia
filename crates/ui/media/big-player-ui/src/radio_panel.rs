//! Relm4 radio tab: saved "My Stations" list, Radio Browser search/explore,
//! genre filter, add-station dialog.
//!
//! Rendering: one virtualized [`MediaListView`](crate::media_list) carries both
//! sections (My Stations + Explore) as a single recycling `ListView`, so only
//! the ~visible rows become widgets and only their favicons are fetched (in
//! `bind`, off-thread, cached). Replacing the data is a model swap, not a widget
//! rebuild; a track change rebinds only the realized rows. The old
//! build-all `ListBox` + per-row favicon fetch storm is gone.
//!
//! Push-model: API search/discovery (off-thread) + explore disk cache are
//! internal. Streaming + the now-playing panel are SHELL concerns: a row
//! activation emits `RadioPanelOutput::PlayStation`. Station persistence is the
//! shell's DB (emit Save/DeleteStation, RequestStations; receive
//! RefreshStations). Manual `impl Component` idiom; mirrors `podcast_panel.rs`.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use relm4::{Component, ComponentParts, ComponentSender};

use crate::favicon_cache::{load_explore_cache, save_explore_cache};
use crate::media_list::MediaListView;
use crate::search_notice::SearchNotice;
use big_media_data::db::models::RadioStation;
use big_media_data::i18n::gettext_noop;
use big_media_data::radio::RadioExploreEntry;

/// The radio icon, shipped in the audio resources (`icons/scalable/actions`)
/// so it is symbolic and takes the palette's text color in every icon theme.
pub const RADIO_ICON: &str = "big-radio-symbolic";

/// Radio Browser genre tags and their names on screen: the genre filter lists
/// them, and a station's row names those of its tags found here.
const GENRES: [(&str, &str); 38] = [
    ("pop", gettext_noop("Pop")),
    ("rock", gettext_noop("Rock")),
    ("news", gettext_noop("News")),
    ("classical", gettext_noop("Classical")),
    ("talk", gettext_noop("Talk")),
    ("dance", gettext_noop("Dance")),
    ("hits", gettext_noop("Hits")),
    ("oldies", gettext_noop("Oldies")),
    ("jazz", gettext_noop("Jazz")),
    ("electronic", gettext_noop("Electronic")),
    ("hip hop", gettext_noop("Hip-Hop")),
    ("80s", gettext_noop("80s")),
    ("90s", gettext_noop("90s")),
    ("country", gettext_noop("Country")),
    ("top 40", gettext_noop("Top 40")),
    ("classic rock", gettext_noop("Classic Rock")),
    ("blues", gettext_noop("Blues")),
    ("house", gettext_noop("House")),
    ("metal", gettext_noop("Metal")),
    ("reggae", gettext_noop("Reggae")),
    ("latin", gettext_noop("Latin")),
    ("folk", gettext_noop("Folk")),
    ("ambient", gettext_noop("Ambient")),
    ("indie", gettext_noop("Indie")),
    ("soul", gettext_noop("Soul")),
    ("punk", gettext_noop("Punk")),
    ("r&b", gettext_noop("R&B")),
    ("alternative", gettext_noop("Alternative")),
    ("christian", gettext_noop("Christian")),
    ("reggaeton", gettext_noop("Reggaeton")),
    ("world", gettext_noop("World Music")),
    ("mpb", gettext_noop("MPB")),
    ("sertanejo", gettext_noop("Sertanejo")),
    ("gospel", gettext_noop("Gospel")),
    ("forró", gettext_noop("Forró")),
    ("samba", gettext_noop("Samba")),
    ("pagode", gettext_noop("Pagode")),
    ("flashback", gettext_noop("Flashback")),
];

mod methods;
mod widgets;

use methods::QueryKind;

/// Row tag: a saved "My Stations" entry (delete action).
pub(super) const TAG_SAVED: u32 = 1;
/// Row tag: an Explore result (add action).
pub(super) const TAG_EXPLORE: u32 = 2;

/// Messages accepted by [`RadioPanel`].
#[derive(Debug)]
pub enum RadioPanelInput {
    /// Shell pushed the saved-station list (initial load or after a CRUD persist).
    RefreshStations(Vec<RadioStation>),
    /// Render the explore results cached by the last session.
    ShowCachedExplore(Vec<RadioExploreEntry>),
    /// Async query finished, keyed by generation; stale gens are dropped.
    SearchFinished {
        /// Generation this result belongs to.
        generation: u32,
        /// Whether this was a popular/explore load (empty keeps the screen).
        popular: bool,
        /// Fetched results, or `None` on connection failure.
        results: Option<Vec<RadioExploreEntry>>,
    },
    /// Shell pushed the current playing URL + stream flag (drives row highlight).
    NowPlayingChanged {
        /// URL now playing.
        url: String,
        /// Whether the source is a live stream.
        is_stream: bool,
    },
    /// Debounced search-entry text changed (internal route).
    SearchQueryChanged(String),
    /// Run the actual search after the debounce elapsed (internal route).
    RunSearch(String),
    /// Genre dropdown selection (None = All Genres → popular).
    GenreSelected(Option<String>),
    /// Load the stations of the genre the menu shows, popular ones for none.
    LoadPopular,
    /// Run the last query again after it failed.
    TryAgain,
    /// A station/explore row was activated → emit PlayStation.
    PlayClicked(String),
    /// Delete a saved station by its stream URL (resolves the DB id internally).
    DeleteStationByUrl(String),
    /// Add an explore/dialog station to My Stations (optimistic + emit).
    AddStation(RadioStation),
    /// Open the add-station dialog.
    AddDialogRequested,
    /// Record toggle: `true` = start, `false` = stop.
    RecordToggle(bool),
    /// Shell started (`true`) or stopped (`false`) recording the playing stream.
    RecordingChanged(bool),
}

/// Intents emitted by the radio panel for the shell.
#[derive(Debug)]
pub enum RadioPanelOutput {
    /// Play a stream (shell loads mpv, shows now-playing panel, sets is_stream).
    PlayStation {
        /// Stream URL.
        url: String,
        /// Station display name.
        name: String,
        /// The station's icon, empty when it has none.
        favicon: String,
    },
    /// Start recording the current stream.
    RecordStream,
    /// Stop recording the current stream.
    StopRecording,
    /// Persist a new saved station.
    SaveStation {
        /// Display name.
        name: String,
        /// Stream URL.
        url: String,
        /// Favicon URL.
        favicon: String,
        /// Group name (may be empty).
        group_name: String,
    },
    /// Delete a saved station by id.
    DeleteStation(i64),
    /// Ask the shell to (re)load saved stations from the DB.
    RequestStations,
}

/// Relm4 radio tab component.
pub struct RadioPanel {
    list: MediaListView,
    scroll: gtk::ScrolledWindow,
    empty_state: gtk::Box,
    spinner: adw::Spinner,
    skeleton: gtk::Box,
    notice: SearchNotice,
    stations: Vec<RadioStation>,
    explore_data: Vec<RadioExploreEntry>,
    /// Saved stream URLs, shared into the row-suffix builder so the Explore
    /// "add" button reflects the current saved set at bind time.
    saved_urls: Rc<RefCell<HashSet<String>>>,
    filter: String,
    /// Tag of the genre the menu shows.
    genre: Option<String>,
    /// The last query started; the Explore section and the notice are its answer.
    query: QueryKind,
    search_gen: u32,
    search_debounce: big_gtk_kit::timer::OnceTimer,
    /// The stream playing now; empty while a file plays. Its row alone offers
    /// recording, which captures whatever plays.
    playing_stream: Rc<RefCell<String>>,
    /// Whether the shell is recording the playing stream.
    recording: Rc<Cell<bool>>,
}

impl Drop for RadioPanel {
    fn drop(&mut self) {
        self.search_debounce.cancel();
    }
}

impl Component for RadioPanel {
    type Init = ();
    type Input = RadioPanelInput;
    type Output = RadioPanelOutput;
    type CommandOutput = ();
    type Root = gtk::Box;
    type Widgets = ();

    fn init_root() -> Self::Root {
        gtk::Box::new(gtk::Orientation::Vertical, 0)
    }

    fn init(
        _init: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let (toolbar, search_entry, genre_dropdown, add_button) = widgets::build_toolbar();
        root.append(&toolbar);
        root.append(
            &gtk::Separator::builder()
                .css_classes(["sidebar-separator"])
                .build(),
        );

        let empty_state = widgets::build_empty_state(&sender);
        let spinner = adw::Spinner::builder()
            .halign(gtk::Align::Center)
            .width_request(32)
            .height_request(32)
            .margin_top(16)
            .margin_bottom(16)
            .visible(false)
            .build();
        let skeleton = widgets::build_skeleton();
        let s = sender.input_sender().clone();
        let notice = SearchNotice::new(move || {
            let _ = s.send(RadioPanelInput::TryAgain);
        });
        // Scrolls so a short window can hold these states, and hides while none
        // of them shows: an empty scrolled window still takes its scrollbar's height.
        let states = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let states_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .child(&states)
            .build();
        for state in [
            empty_state.upcast_ref::<gtk::Widget>(),
            spinner.upcast_ref(),
            skeleton.upcast_ref(),
            notice.root.upcast_ref(),
        ] {
            states.append(state);
            let states_scroll = states_scroll.downgrade();
            state.connect_visible_notify(move |state| {
                let (Some(scroll), Some(states)) = (states_scroll.upgrade(), state.parent()) else {
                    return;
                };
                scroll.set_visible(
                    big_gtk_kit::widget_tree::children(&states).any(|state| state.get_visible()),
                );
            });
        }
        root.append(&states_scroll);

        let saved_urls: Rc<RefCell<HashSet<String>>> = Rc::new(RefCell::new(HashSet::new()));
        let playing_stream = Rc::new(RefCell::new(String::new()));
        let recording = Rc::new(Cell::new(false));
        let list = MediaListView::new(
            {
                let sender = sender.clone();
                move |row| {
                    let _ = sender
                        .input_sender()
                        .send(RadioPanelInput::PlayClicked(row.id.clone()));
                }
            },
            widgets::row_suffix_builder(&sender, &saved_urls, &playing_stream, &recording),
        );
        let scroll = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&list.widget)
            .visible(false)
            .build();
        root.append(&scroll);

        widgets::wire_toolbar(&search_entry, &genre_dropdown, &add_button, &sender);

        // Saved stations belong to the shell; discovery starts when this tab is shown.
        let _ = sender.output(RadioPanelOutput::RequestStations);
        let s = sender.input_sender().clone();
        let initialized = std::cell::Cell::new(false);
        root.connect_map(move |_| {
            if initialized.replace(true) {
                return;
            }
            let s = s.clone();
            glib::spawn_future_local(async move {
                let cached = gio::spawn_blocking(load_explore_cache)
                    .await
                    .unwrap_or_default();
                if !cached.is_empty() && s.send(RadioPanelInput::ShowCachedExplore(cached)).is_err()
                {
                    return;
                }
                let _ = s.send(RadioPanelInput::LoadPopular);
            });
        });

        ComponentParts {
            model: Self {
                list,
                scroll,
                empty_state,
                spinner,
                skeleton,
                notice,
                stations: Vec::new(),
                explore_data: Vec::new(),
                saved_urls,
                filter: String::new(),
                genre: None,
                query: QueryKind::Popular,
                search_gen: 0,
                search_debounce: big_gtk_kit::timer::OnceTimer::new(),
                playing_stream,
                recording,
            },
            widgets: (),
        }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, root: &Self::Root) {
        match message {
            RadioPanelInput::RefreshStations(stations) => {
                self.stations = stations;
                self.sync_saved_urls();
                self.rebuild_list();
            }
            RadioPanelInput::ShowCachedExplore(results) => {
                self.explore_data = results;
                self.rebuild_list();
            }
            RadioPanelInput::SearchFinished {
                generation,
                popular,
                results,
            } => {
                if generation != self.search_gen {
                    return;
                }
                self.hide_loading();
                match results {
                    Some(r) if !r.is_empty() => {
                        self.explore_data.clone_from(&r);
                        if popular {
                            gio::spawn_blocking(move || save_explore_cache(&r));
                        }
                        self.rebuild_list();
                    }
                    Some(_) if popular => {}
                    Some(_) => {
                        self.explore_data.clear();
                        self.show_no_match();
                        self.rebuild_list();
                    }
                    None => {
                        // Popular stations saved by the last session are still
                        // popular stations; any other list answered another query.
                        if !popular {
                            self.explore_data.clear();
                        }
                        if self.explore_data.is_empty() {
                            self.show_unreachable();
                        }
                        self.rebuild_list();
                    }
                }
            }
            RadioPanelInput::NowPlayingChanged { url, is_stream } => {
                *self.playing_stream.borrow_mut() = if is_stream { url } else { String::new() };
                // Rebinds the visible rows, moving the record button with the stream.
                self.rebuild_list();
            }
            RadioPanelInput::RecordingChanged(recording) => {
                self.recording.set(recording);
                self.rebuild_list();
            }
            RadioPanelInput::SearchQueryChanged(query) => {
                self.search_debounce.cancel();
                self.filter.clone_from(&query);
                if query.is_empty() {
                    if matches!(self.query, QueryKind::Name(_)) {
                        self.browse(&sender);
                    }
                    self.rebuild_list();
                    self.list.scroll_to_top();
                    return;
                }
                self.rebuild_list();
                self.list.scroll_to_top();
                let s = sender.input_sender().clone();
                self.search_debounce
                    .arm(std::time::Duration::from_millis(500), move || {
                        let _ = s.send(RadioPanelInput::RunSearch(query));
                    });
            }
            RadioPanelInput::RunSearch(query) => {
                self.start_query(QueryKind::Name(query), &sender);
            }
            RadioPanelInput::GenreSelected(genre) => {
                self.genre = genre;
                self.browse(&sender);
                self.rebuild_list();
            }
            RadioPanelInput::LoadPopular => self.start_query(self.genre_query(), &sender),
            RadioPanelInput::TryAgain => self.start_query(self.query.clone(), &sender),
            RadioPanelInput::PlayClicked(url) => {
                let (name, favicon) = self.station(&url);
                let _ = sender.output(RadioPanelOutput::PlayStation { url, name, favicon });
            }
            RadioPanelInput::DeleteStationByUrl(url) => {
                if let Some(station) = self.stations.iter().find(|s| s.url == url) {
                    let _ = sender.output(RadioPanelOutput::DeleteStation(station.id));
                }
                self.stations.retain(|station| station.url != url);
                self.sync_saved_urls();
                self.rebuild_list();
            }
            RadioPanelInput::AddStation(station) => {
                let _ = sender.output(RadioPanelOutput::SaveStation {
                    name: station.name.clone(),
                    url: station.url.clone(),
                    favicon: station.favicon.clone(),
                    group_name: station.group_name.clone(),
                });
                self.stations.push(station);
                self.sync_saved_urls();
                self.rebuild_list();
            }
            RadioPanelInput::AddDialogRequested => widgets::present_add_dialog(root, &sender),
            RadioPanelInput::RecordToggle(start) => {
                let _ = sender.output(if start {
                    RadioPanelOutput::RecordStream
                } else {
                    RadioPanelOutput::StopRecording
                });
            }
        }
    }
}

impl RadioPanel {
    /// Refresh the shared saved-URL set the Explore "add" button reads.
    fn sync_saved_urls(&self) {
        let mut set = self.saved_urls.borrow_mut();
        set.clear();
        set.extend(self.stations.iter().map(|station| station.url.clone()));
    }

    /// Build the combined [`MediaRow`](crate::media_list::MediaRow) list (My Stations + Explore sections) and
    /// swap it into the view; toggle the empty/loading state.
    fn rebuild_list(&self) {
        let rows = self.build_rows();
        let has_content = !rows.is_empty();
        self.list.set_items(rows);
        self.list.set_now_playing(&self.playing_stream.borrow());

        let loading = self.spinner.get_visible();
        self.empty_state.set_visible(
            self.stations.is_empty()
                && self.filter.is_empty()
                && self.explore_data.is_empty()
                && !self.notice.root.get_visible()
                && !loading,
        );
        self.scroll.set_visible(has_content);
    }
}

#[cfg(test)]
mod lifetime_tests {
    use super::*;
    use relm4::ComponentController;

    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn radio_discovery_waits_for_first_map() {
        gtk::init().unwrap();
        adw::init().unwrap();
        let app = adw::Application::builder()
            .application_id("br.com.biglinux.RadioMapTest")
            .build();
        app.register(gio::Cancellable::NONE).unwrap();
        let _relm = relm4::RelmApp::<()>::from_app(app);
        let panel = RadioPanel::builder().launch(()).detach();
        let context = glib::MainContext::default();
        for _ in 0..100 {
            while context.pending() {
                context.iteration(false);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(
            panel.model().search_gen,
            0,
            "hidden radio started a network query"
        );
        let window = gtk::Window::builder().child(panel.widget()).build();
        window.present();
        for _ in 0..100 {
            while context.pending() {
                context.iteration(false);
            }
            if panel.model().search_gen > 0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(panel.widget().is_mapped());
        assert_eq!(
            panel.model().search_gen,
            1,
            "first map did not start discovery"
        );
        window.set_visible(false);
        window.present();
        while context.pending() {
            context.iteration(false);
        }
        assert_eq!(panel.model().search_gen, 1, "remapping restarted discovery");
        window.destroy();
    }

    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn radio_teardown_cancels_pending_search() {
        gtk::init().unwrap();
        adw::init().unwrap();
        let app = adw::Application::builder()
            .application_id("br.com.biglinux.RadioLifetimeTest")
            .build();
        app.register(gio::Cancellable::NONE).unwrap();
        let _relm = relm4::RelmApp::<()>::from_app(app);
        let panel = RadioPanel::builder().launch(()).detach();
        panel.emit(RadioPanelInput::SearchQueryChanged("pending search".into()));
        let context = glib::MainContext::default();
        while context.pending() {
            context.iteration(false);
        }
        let search = panel.model().search_debounce.clone();
        assert!(
            search.is_pending(),
            "the search waits for the typing to stop"
        );
        drop(panel);
        for _ in 0..100 {
            while context.pending() {
                context.iteration(false);
            }
            if !search.is_pending() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(
            !search.is_pending(),
            "radio debounce survived its component"
        );
    }

    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn radio_lists_only_what_was_asked() {
        gtk::init().unwrap();
        adw::init().unwrap();
        let app = adw::Application::builder()
            .application_id("br.com.biglinux.RadioQueryTest")
            .build();
        app.register(gio::Cancellable::NONE).unwrap();
        let _relm = relm4::RelmApp::<()>::from_app(app);
        let panel = RadioPanel::builder().launch(()).detach();
        let context = glib::MainContext::default();
        let settle = || {
            while context.pending() {
                context.iteration(false);
            }
        };
        let answer = |results: Option<&[&str]>| {
            settle();
            let (generation, popular) = {
                let model = panel.model();
                (model.search_gen, matches!(model.query, QueryKind::Popular))
            };
            panel.emit(RadioPanelInput::SearchFinished {
                generation,
                popular,
                results: results.map(|names| {
                    let station = |name: &&str| {
                        let url = format!("http://radio.test/{name}");
                        (
                            (*name).to_owned(),
                            url,
                            String::new(),
                            String::new(),
                            String::new(),
                        )
                    };
                    names.iter().map(station).collect()
                }),
            });
            settle();
        };
        let explored = || -> Vec<String> {
            let model = panel.model();
            model.explore_data.iter().map(|e| e.0.clone()).collect()
        };
        let notice = || panel.model().notice.root.get_visible();
        let loading = || panel.model().skeleton.get_visible();

        panel.emit(RadioPanelInput::GenreSelected(Some("rock".into())));
        answer(Some(&["Rock One"]));
        assert_eq!(explored(), ["Rock One"]);

        panel.emit(RadioPanelInput::SearchQueryChanged("zzz".into()));
        panel.emit(RadioPanelInput::RunSearch("zzz".into()));
        answer(Some(&[]));
        assert!(notice() && !loading(), "a search without a match says so");

        panel.emit(RadioPanelInput::RunSearch("zzz".into()));
        settle();
        assert!(loading() && !notice());
        panel.emit(RadioPanelInput::SearchQueryChanged(String::new()));
        settle();
        assert!(matches!(&panel.model().query, QueryKind::Tag(tag) if tag == "rock"));
        answer(Some(&["Rock Two"]));
        assert_eq!(explored(), ["Rock Two"]);
        assert!(!loading() && !notice());

        panel.emit(RadioPanelInput::GenreSelected(Some("pop".into())));
        answer(None);
        assert!(explored().is_empty(), "rock stations under the pop genre");
        assert!(notice() && !loading());
        panel.emit(RadioPanelInput::TryAgain);
        answer(Some(&["Pop One"]));
        assert_eq!(explored(), ["Pop One"]);
        assert!(!notice());
    }
}
