//! The IPTV browser: a provider dropdown (over the saved `IptvProviderStore`),
//! a dialog to manage the providers, a search, a reload button and the grouped
//! channel list with logos and favorites. Playing a channel emits
//! `VideoIptvBrowserOutput::PlayChannel`; the shell gives its URL to mpv, and
//! the browser keeps no playback state.
//!
//! Every network or disk read runs on a worker thread and posts its result back
//! as a `VideoIptvBrowserInput`. `load_generation` grows with each load, so the
//! result for a provider the person has left is dropped.

mod cache;
pub mod channel_list;
pub mod favorites;
pub mod fetcher;
mod logos;
mod providers_dialog;
mod xtream;

use big_gtk_kit::tooltip;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use big_relm4_components::feedback::announce::announce_from_window;
use big_relm4_components::task::spawn_blocking_result;
use relm4::{Component, ComponentParts, ComponentSender};

use big_media_data::i18n::i18n;
use big_media_engines::url::ListOrigin;
use big_media_runtime::media::iptv::keyring::{SecretService, Vault};

use big_media_runtime::media::iptv::{
    IptvChannel, IptvProvider, IptvProviderStore, left_out_notice, parse_channel_list,
};

use channel_list::ChannelListView;
use fetcher::{
    ChannelUrls, FetchError, FetchedChannels, channel_urls, fetch_provider_channels,
    provider_identifier,
};

/// Messages into the IPTV browser.
#[derive(Debug)]
pub enum VideoIptvBrowserInput {
    /// The panel is on screen for the first time.
    Opened,
    /// The provider dropdown changed to `index` (load it, cache-first).
    ProviderSelected(usize),
    /// The refresh button was clicked (re-fetch the current provider).
    Refresh,
    /// The live search query changed.
    Search(String),
    /// Open the providers-management dialog.
    ManageProviders,
    /// Ask for the first provider.
    AddProvider,
    /// The providers dialog took the provider at this index out of the store.
    ProviderRemoved(usize),
    /// The providers dialog closed → refresh the dropdown, and reload the
    /// selected provider if it was edited.
    ProvidersChanged,
    /// A channel row was activated → forward the play intent to the shell.
    PlayChannel { url: String, title: String },
    /// A favorite star toggled → re-sync the list's favorites view.
    FavoriteToggled,
    /// Cached channels resolved off-thread for load `generation`.
    CachedResolved {
        generation: u64,
        channels: Vec<IptvChannel>,
    },
    /// Network channels resolved off-thread for load `generation`.
    NetworkResolved {
        generation: u64,
        channels: Result<FetchedChannels, FetchError>,
    },
    /// Plain-text secrets moved into the keyring: `(index, original,
    /// protected)` each.
    Protected {
        protected: Vec<(usize, IptvProvider, IptvProvider)>,
    },
    /// A channel could not play: the keyring kept its provider's password.
    KeyringUnavailable,
    /// The shell has the channel and says from here how it plays.
    ChannelHandedOver,
}

/// Intents emitted by the browser for the shell to act on.
#[derive(Debug)]
pub enum VideoIptvBrowserOutput {
    /// The person chose a channel; its account is being read, and what they
    /// open meanwhile wins over it.
    ChannelChosen,
    /// Play this channel (with a display title) in the main player; the
    /// provider's list named it.
    PlayChannel {
        urls: ChannelUrls,
        title: String,
        origin: ListOrigin,
    },
}

/// Relm4 IPTV browser component.
pub struct VideoIptvBrowser {
    /// Persistent provider store (loaded at init, reloaded on CRUD close).
    store: Rc<RefCell<IptvProviderStore>>,
    /// Grouped channel list view (owned widget builder, not a relm4 child).
    list_view: ChannelListView,
    /// The provider file was there but could not be read when the player
    /// started; the store then refuses to save over it.
    store_unreadable: bool,
    /// Provider dropdown model + widget (kept for repopulation on CRUD close).
    provider_model: gtk::StringList,
    provider_dropdown: gtk::DropDown,
    /// Blocked while the dropdown is refilled, whose caller loads the provider.
    provider_selection: gtk::glib::SignalHandlerId,
    /// Index in the store of the provider the dropdown names.
    selected: usize,
    /// In the place of the channels while there is no provider.
    empty: adw::StatusPage,
    channels: gtk::Box,
    search: gtk::SearchEntry,
    /// Status caption (cached/loading/error messaging).
    status: gtk::Label,
    /// Shown while a provider's password stays in the file for want of a
    /// keyring.
    keyring_status: gtk::Label,
    /// How opening the chosen channel goes, hidden while there is nothing to say.
    playing_status: gtk::Label,
    /// A move into the keyring is running; a second would store twice.
    protecting: bool,
    /// Monotonic load token; off-thread results for an older value are dropped.
    load_generation: u64,
    /// The provider `load_generation` loads or last loaded, and what its
    /// server answered, which a slower cached copy must not hide.
    loading: Option<IptvProvider>,
    answer: NetworkAnswer,
    /// The provider whose rows are on screen: a row plays with its account,
    /// whatever the dropdown has moved to since.
    shown: Option<IptvProvider>,
    /// Bumped by each activation and provider change; a keyring lookup that
    /// finishes for an older value is dropped.
    activation: Rc<Cell<u64>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NetworkAnswer {
    Pending,
    Listed,
    Failed,
}

impl Component for VideoIptvBrowser {
    type Init = ();
    type Input = VideoIptvBrowserInput;
    type Output = VideoIptvBrowserOutput;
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
        let store = Rc::new(RefCell::new(IptvProviderStore::load()));
        let store_unreadable = store
            .borrow()
            .save_status()
            .is_some_and(|status| status.phase == big_media_data::deferred::Phase::Failed);

        let empty = empty_page(&sender);
        root.append(&empty);
        let channels = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&channels);

        let provider_row_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .margin_start(12)
            .margin_end(12)
            .margin_top(8)
            .build();
        let provider_label = gtk::Label::builder()
            .label(i18n("Provider"))
            .css_classes(["heading"])
            .xalign(0.0)
            .build();
        provider_row_box.append(&provider_label);

        let provider_model = gtk::StringList::new(&[]);
        let provider_dropdown = big_relm4_components::input::dropdown::build_drop_down(
            gtk::DropDown::builder()
                .model(&provider_model)
                .hexpand(true),
        );
        ellipsize_choice(&provider_dropdown);
        // GtkDropDown names itself after the selected item, which leaves an
        // empty list without a name: the heading beside it names it always.
        provider_dropdown.update_property(&[gtk::accessible::Property::Label(&i18n("Provider"))]);
        big_gtk_kit::accessible::relate(
            &provider_dropdown,
            gtk::AccessibleRelation::LabelledBy,
            &[provider_label.upcast_ref()],
        );
        provider_row_box.append(&provider_dropdown);

        let manage_providers_button = gtk::Button::builder().label(i18n("Manage…")).build();
        provider_row_box.append(&manage_providers_button);

        let refresh_provider_button = tooltip::icon_button(
            "view-refresh-symbolic",
            &i18n("Reload from provider"),
            &["image-button"],
        );
        provider_row_box.append(&refresh_provider_button);
        channels.append(&provider_row_box);

        let search = gtk::SearchEntry::builder()
            .placeholder_text(i18n("Search channels"))
            .margin_start(12)
            .margin_end(12)
            .margin_top(8)
            .build();
        search.update_property(&[gtk::accessible::Property::Label(&i18n("Search channels"))]);
        channels.append(&search);

        let status = gtk::Label::builder()
            .wrap(true)
            .xalign(0.0)
            .margin_start(12)
            .margin_end(12)
            .css_classes(["dimmed", "caption"])
            .build();
        status
            .bind_property("label", &status, "visible")
            .transform_to(|_, label: &str| Some(!label.is_empty()))
            .sync_create()
            .build();
        channels.append(&status);

        let keyring_status = gtk::Label::builder()
            .label(i18n(
                "Some provider passwords are still in a plain text file. Unlock your keyring, then reload the channels.",
            ))
            .wrap(true)
            .selectable(true)
            .xalign(0.0)
            .margin_start(12)
            .margin_end(12)
            .css_classes(["caption", "warning"])
            .visible(false)
            .build();
        channels.append(&keyring_status);
        let playing_status = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .margin_start(12)
            .margin_end(12)
            .margin_top(6)
            .css_classes(["caption"])
            .visible(false)
            .build();
        channels.append(&playing_status);

        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .min_content_height(420)
            .margin_start(12)
            .margin_end(12)
            .margin_top(8)
            .margin_bottom(12)
            .build();
        let list_view = ChannelListView::new(sender.clone());
        list_view.status.set_margin_start(12);
        list_view.status.set_margin_end(12);
        channels.append(&list_view.status);
        scrolled.set_child(Some(&list_view.root));
        channels.append(&scrolled);

        let provider_selection = wire_widget_signals(
            &manage_providers_button,
            &refresh_provider_button,
            &search,
            &provider_dropdown,
            &sender,
        );

        // A provider's list can be tens of megabytes and its server sees each
        // request, so nothing is loaded for a panel nobody opened.
        let opened = Cell::new(false);
        let on_map = sender.input_sender().clone();
        root.connect_map(move |_| {
            if !opened.replace(true) {
                let _ = on_map.send(VideoIptvBrowserInput::Opened);
            }
        });

        let mut model = Self {
            store,
            store_unreadable,
            list_view,
            provider_model,
            provider_dropdown,
            provider_selection,
            selected: 0,
            empty,
            channels,
            search,
            status,
            keyring_status,
            playing_status,
            protecting: false,
            load_generation: 0,
            loading: None,
            answer: NetworkAnswer::Pending,
            shown: None,
            activation: Rc::default(),
        };
        model.protect_plaintext(&sender);
        model.repopulate_provider_dropdown();

        ComponentParts { model, widgets: () }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, root: &Self::Root) {
        match message {
            VideoIptvBrowserInput::Opened => self.load_provider(self.selected, false, &sender),
            VideoIptvBrowserInput::ProviderSelected(index) => {
                self.selected = index;
                self.load_provider(index, false, &sender);
            }
            VideoIptvBrowserInput::Refresh => {
                self.protect_plaintext(&sender);
                self.load_provider(self.selected, true, &sender);
            }
            VideoIptvBrowserInput::Search(query) => self.list_view.apply_filter(&query),
            VideoIptvBrowserInput::ManageProviders => self.open_providers_dialog(root, &sender),
            VideoIptvBrowserInput::AddProvider => {
                providers_dialog::present_first_provider(root, self.store.clone(), sender);
            }
            VideoIptvBrowserInput::ProviderRemoved(index) => {
                if index == self.selected {
                    self.selected = 0;
                    self.loading = None;
                } else if index < self.selected {
                    self.selected -= 1;
                }
            }
            VideoIptvBrowserInput::ProvidersChanged => {
                self.protect_plaintext(&sender);
                self.on_providers_changed(&sender);
            }
            VideoIptvBrowserInput::PlayChannel { url, title } => {
                self.play_channel(url, title, root, &sender);
            }
            VideoIptvBrowserInput::FavoriteToggled => self.list_view.resplice(),
            VideoIptvBrowserInput::CachedResolved {
                generation,
                channels,
            } => {
                if generation != self.load_generation || self.answer == NetworkAnswer::Listed {
                    return;
                }
                self.show_rows_of_loading(channels);
                if self.answer == NetworkAnswer::Pending {
                    self.status
                        .set_label(&i18n("Showing cached channels, updating…"));
                }
            }
            VideoIptvBrowserInput::NetworkResolved {
                generation,
                channels,
            } => self.on_network_resolved(generation, channels),
            VideoIptvBrowserInput::Protected { protected } => {
                self.protecting = false;
                // The same accounts, so their rows stay and need no reload.
                for (_, original, provider) in &protected {
                    for held in [&mut self.loading, &mut self.shown].into_iter().flatten() {
                        if held.same_entry(original) {
                            held.clone_from(provider);
                        }
                    }
                }
                let total = protected.len();
                let orphaned = self.store.borrow_mut().apply_protected(protected);
                if orphaned.len() < total {
                    self.store.borrow_mut().save();
                }
                self.follow_plaintext();
                if !orphaned.is_empty() {
                    spawn_blocking_result(
                        move || {
                            for secret_id in &orphaned {
                                if let Err(error) = SecretService.clear(secret_id) {
                                    log::warn!("an unused IPTV keyring item stays: {error}");
                                }
                            }
                        },
                        |()| {},
                    );
                }
            }
            VideoIptvBrowserInput::KeyringUnavailable => {
                self.show_playing_status(&fetch_error_text(&FetchError::Keyring));
            }
            VideoIptvBrowserInput::ChannelHandedOver => self.show_playing_status(""),
        }
    }
}

impl VideoIptvBrowser {
    /// The providers as edited, for resolving saved channels off the main loop.
    #[must_use]
    pub fn providers(&self) -> Vec<IptvProvider> {
        self.store.borrow().providers.clone()
    }

    /// Move the secrets a provider still holds in plain text, typed into an
    /// older build or carried in an older file, into the keyring.
    fn protect_plaintext(&mut self, sender: &ComponentSender<Self>) {
        let unprotected = self.store.borrow().unprotected();
        if unprotected.is_empty() {
            self.store.borrow().retry_save();
            self.follow_plaintext();
        }
        if self.protecting || unprotected.is_empty() {
            return;
        }
        self.protecting = true;
        let sender = sender.clone();
        big_media_runtime::saving::acknowledged_task(
            true,
            move || {
                let mut protected = Vec::new();
                for (index, original) in unprotected {
                    let mut provider = original.clone();
                    match provider.protect_secret(&SecretService) {
                        Ok(()) => {}
                        // The keyring cannot take this value; it may take the next.
                        Err(error) if error.kind() == std::io::ErrorKind::InvalidInput => continue,
                        Err(_) => break,
                    }
                    // A redacted M3U URL names the cache differently; the old
                    // file would never be read or replaced again.
                    let cached_as = provider_identifier(&original);
                    if provider_identifier(&provider) != cached_as {
                        cache::retire(&cached_as);
                    }
                    protected.push((index, original, provider));
                }
                Ok(protected)
            },
            move |result| {
                let protected = result.unwrap_or_default();
                let _ = sender
                    .input_sender()
                    .send(VideoIptvBrowserInput::Protected { protected });
            },
        );
    }

    /// Warn while a provider keeps its password in plain text, until the file
    /// without it is written.
    fn follow_plaintext(&self) {
        if !self.store.borrow().unprotected().is_empty() {
            self.keyring_status.set_visible(true);
            return;
        }
        let status = self.keyring_status.downgrade();
        once_saved(&self.store, move || {
            if let Some(status) = status.upgrade() {
                status.set_visible(false);
            }
        });
    }

    fn show_playing_status(&self, text: &str) {
        self.playing_status.set_label(text);
        self.playing_status.set_visible(!text.is_empty());
        if !text.is_empty() {
            announce_from_window(
                &self.playing_status,
                text,
                gtk::AccessibleAnnouncementPriority::Medium,
            );
        }
    }

    /// Hand the channel at `url` of the selected provider to the shell, with
    /// the Xtream account's credentials read back from the keyring, and close
    /// the dialog over the video, which also covers what the player reports.
    fn play_channel(
        &self,
        url: String,
        title: String,
        root: &gtk::Box,
        sender: &ComponentSender<Self>,
    ) {
        let Some(provider) = self.shown.clone() else {
            return;
        };
        self.show_playing_status(&i18n("Opening the channel…"));
        let origin = provider.source.list_origin();
        let sender = sender.clone();
        let _ = sender.output(VideoIptvBrowserOutput::ChannelChosen);
        let activation = Rc::clone(&self.activation);
        activation.set(activation.get() + 1);
        let this_activation = activation.get();
        let root = root.downgrade();
        spawn_blocking_result(
            move || channel_urls(&provider, &url, &SecretService),
            move |urls: std::io::Result<ChannelUrls>| match urls {
                _ if activation.get() != this_activation => {}
                Ok(urls) => {
                    let _ = sender
                        .input_sender()
                        .send(VideoIptvBrowserInput::ChannelHandedOver);
                    let _ = sender.output(VideoIptvBrowserOutput::PlayChannel {
                        urls,
                        title,
                        origin,
                    });
                    let dialog = root
                        .upgrade()
                        .and_then(|root| root.ancestor(adw::Dialog::static_type()))
                        .and_downcast::<adw::Dialog>();
                    if let Some(dialog) = dialog {
                        dialog.close();
                    }
                }
                Err(_) => {
                    let _ = sender
                        .input_sender()
                        .send(VideoIptvBrowserInput::KeyringUnavailable);
                }
            },
        );
    }

    /// Refresh the dropdown model from the current store, on the selected
    /// provider.
    fn repopulate_provider_dropdown(&self) {
        // StringList has no retain; splice replaces the range [0, n_items).
        let n = self.provider_model.n_items();
        let names: Vec<String> = self
            .store
            .borrow()
            .providers
            .iter()
            .map(|p| p.name.clone())
            .collect();
        let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
        self.provider_dropdown
            .block_signal(&self.provider_selection);
        self.provider_model.splice(0, n, &name_refs);
        if let Ok(selected) = u32::try_from(self.selected)
            && selected < self.provider_model.n_items()
        {
            self.provider_dropdown.set_selected(selected);
        }
        self.provider_dropdown
            .unblock_signal(&self.provider_selection);

        // One whose file could not be read is told of over the channels.
        let is_empty = names.is_empty() && !self.store_unreadable;
        let had_focus = self.empty.focus_child().is_some();
        self.empty.set_visible(is_empty);
        self.channels.set_visible(!is_empty);
        if had_focus && !is_empty {
            self.search.grab_focus();
        }
    }

    /// Present the providers-management dialog over the browser root.
    fn open_providers_dialog(&self, root: &gtk::Box, sender: &ComponentSender<Self>) {
        providers_dialog::present_providers_dialog(root, self.store.clone(), sender.clone());
    }

    /// Refresh the dropdown after a CRUD edit, and load the selected provider
    /// when it is not the one loaded last.
    fn on_providers_changed(&mut self, sender: &ComponentSender<Self>) {
        // The shared model already contains these edits; disk persistence may
        // still be pending. Reloading now would replace them with older bytes.
        self.repopulate_provider_dropdown();
        let unchanged = {
            let store = self.store.borrow();
            let selected = store.providers.get(self.selected);
            selected
                .zip(self.loading.as_ref())
                .is_some_and(|(selected, loaded)| selected.same_entry(loaded))
        };
        if !unchanged {
            self.load_provider(self.selected, false, sender);
        }
    }

    /// Take the rows of `shown` off the list.
    fn clear_rows(&mut self) {
        self.shown = None;
        self.list_view.set_channels(Vec::new());
    }

    /// Load a provider's channels: show the cached copy immediately (unless a
    /// forced reload), then fetch fresh in the background. The rows on screen
    /// stay meanwhile only if they are this provider's. Both fetches run
    /// off-thread and post back to this component, tagged with the current load
    /// generation so a superseded selection's results are discarded.
    fn load_provider(&mut self, index: usize, force_network: bool, sender: &ComponentSender<Self>) {
        // Nothing a load still running returns, for another provider or a
        // removed one, may come back.
        self.load_generation += 1;
        self.activation.set(self.activation.get() + 1);
        self.show_playing_status("");
        let provider = self.store.borrow().providers.get(index).cloned();
        let Some(provider) = provider else {
            self.loading = None;
            self.clear_rows();
            if self.store_unreadable {
                self.status.set_label(&i18n(
                    "Your list of providers could not be read, and providers you add now will not be saved. Repair or delete the file iptv-providers.toml, then restart the player.",
                ));
            }
            return;
        };
        if !(self.shown.as_ref()).is_some_and(|shown| shown.same_entry(&provider)) {
            self.clear_rows();
        }
        self.list_view
            .set_headers(&provider.user_agent, &provider.referer);

        let generation = self.load_generation;
        self.loading = Some(provider.clone());
        self.answer = NetworkAnswer::Pending;
        let provider_id = provider_identifier(&provider);

        if force_network {
            self.status.set_label(&i18n("Reloading channels…"));
        } else {
            self.status.set_label(&i18n("Loading channels…"));
            spawn_cached_load(
                provider_id.clone(),
                provider.source.list_origin(),
                generation,
                sender,
            );
        }
        spawn_network_load(provider, provider_id, generation, sender);
    }

    /// Show `channels` as the rows of the provider being loaded.
    fn show_rows_of_loading(&mut self, channels: Vec<IptvChannel>) {
        self.shown.clone_from(&self.loading);
        let starrable = self
            .shown
            .as_ref()
            .is_none_or(|provider| !provider.lists_secret_urls());
        self.list_view.set_starrable(starrable);
        self.list_view.set_channels(channels);
    }

    /// Apply a finished network fetch (only for the current generation): replace
    /// the list on success, or surface a fallback message on failure.
    fn on_network_resolved(
        &mut self,
        generation: u64,
        fetched: Result<FetchedChannels, FetchError>,
    ) {
        if generation != self.load_generation {
            return;
        }
        match fetched {
            Ok(FetchedChannels {
                channels,
                favorite_renames,
            }) => {
                let mut status = Vec::new();
                if channels.truncated {
                    status.push(
                        i18n("Showing the first {} channels; the list has more.")
                            .replace("{}", &channels.entries.len().to_string()),
                    );
                }
                status.extend(left_out_notice(false, channels.skipped));
                self.list_view.rename_favorites(favorite_renames);
                self.show_rows_of_loading(channels.entries);
                self.answer = NetworkAnswer::Listed;
                self.status.set_label(&status.join(" "));
            }
            Err(error) => {
                self.answer = NetworkAnswer::Failed;
                let mut status = fetch_error_text(&error);
                if self.shown.is_some() {
                    status.push(' ');
                    status.push_str(&i18n("The channels below are from an earlier list."));
                }
                self.status.set_label(&status);
            }
        }
    }
}

fn empty_page(sender: &ComponentSender<VideoIptvBrowser>) -> adw::StatusPage {
    let add = gtk::Button::builder()
        .label(i18n("Add Provider"))
        .halign(gtk::Align::Center)
        .css_classes(["suggested-action", "pill"])
        .build();
    let input = sender.input_sender().clone();
    add.connect_clicked(move |_| _ = input.send(VideoIptvBrowserInput::AddProvider));
    adw::StatusPage::builder()
        .icon_name("tv-symbolic")
        .title(i18n("No Providers Yet"))
        .description(i18n(
            "Your TV provider gives you a web address, an M3U file or an Xtream Codes account with its channels.",
        ))
        .child(&add)
        .vexpand(true)
        .build()
}

/// Run `written` once the providers as they are now are in the file. A failed
/// save keeps waiting: a retry may still write them.
fn once_saved(store: &Rc<RefCell<IptvProviderStore>>, written: impl FnOnce() + 'static) {
    let Some(revision) = store.borrow().save_status().map(|status| status.revision) else {
        return;
    };
    let store = Rc::clone(store);
    let (wake, changes) = async_channel::bounded(1);
    let watch = big_media_data::background::watch(move || {
        let _ = wake.try_send(());
    });
    gtk::glib::spawn_future_local(async move {
        let _watch = watch;
        loop {
            let Some(status) = store.borrow().save_status() else {
                return;
            };
            if status.saved_revision >= revision {
                break;
            }
            if changes.recv().await.is_err() {
                return;
            }
        }
        written();
    });
}

/// What went wrong, in words the person can act on.
pub(crate) fn fetch_error_text(error: &FetchError) -> String {
    match error {
        FetchError::Unreachable => {
            i18n("Could not reach the provider. Check the address and your connection.")
        }
        FetchError::Status(401 | 403) => i18n(
            "The provider refused access. Check the user name and password, or the User-Agent the provider asks for.",
        ),
        FetchError::Status(status) if *status >= 500 => {
            i18n("The provider's server failed (error {}). Try again later.")
                .replace("{}", &status.to_string())
        }
        FetchError::Status(status) => {
            i18n("The provider answered with error {}.").replace("{}", &status.to_string())
        }
        FetchError::TooLarge => i18n("The channel list is larger than {} MB.").replace(
            "{}",
            &(big_media_runtime::media::iptv::MAX_PLAYLIST_BYTES / 1_000_000).to_string(),
        ),
        FetchError::Empty => i18n("The provider sent no channels."),
        FetchError::LoginRejected => i18n("The provider rejected the user name or password."),
        FetchError::AccountInactive(status) => {
            i18n("This account is not active (the provider says: {}).").replace("{}", status)
        }
        FetchError::FileUnreadable => i18n("Could not read the playlist file."),
        FetchError::Keyring => i18n(
            "Could not read this provider's password from your keyring. Unlock your keyring, then reload the channels.",
        ),
        FetchError::NoProvider => i18n(
            "This playlist has IPTV channels from a provider that is not set up. Add the provider under TV Channels (IPTV), then open the playlist again.",
        ),
    }
}

/// Read + parse the cached playlist off-thread, posting it back to the
/// component tagged with `generation`.
fn spawn_cached_load(
    provider_id: String,
    origin: ListOrigin,
    generation: u64,
    sender: &ComponentSender<VideoIptvBrowser>,
) {
    let sender = sender.clone();
    spawn_blocking_result(
        move || {
            cache::read(&provider_id).map(|content| parse_channel_list(&content, origin).entries)
        },
        move |channels| {
            if let Some(channels) = channels {
                let _ = sender
                    .input_sender()
                    .send(VideoIptvBrowserInput::CachedResolved {
                        generation,
                        channels,
                    });
            }
        },
    );
}

/// Fetch + parse the provider's playlist over the network off-thread (caching
/// the raw body on success), posting the result back tagged with `generation`.
fn spawn_network_load(
    provider: IptvProvider,
    provider_id: String,
    generation: u64,
    sender: &ComponentSender<VideoIptvBrowser>,
) {
    let sender = sender.clone();
    spawn_blocking_result(
        move || fetch_provider_channels(&provider, &provider_id),
        move |channels| {
            let _ = sender
                .input_sender()
                .send(VideoIptvBrowserInput::NetworkResolved {
                    generation,
                    channels,
                });
        },
    );
}

/// Let the drop-down be narrower than its choice: GTK's own factory asks for the
/// whole text, and a provider's name can be wider than the window.
fn ellipsize_choice(dropdown: &gtk::DropDown) {
    let Some(factory) = dropdown
        .factory()
        .and_downcast::<gtk::SignalListItemFactory>()
    else {
        return;
    };
    factory.connect_bind(|_, item| {
        let row = item
            .downcast_ref::<gtk::ListItem>()
            .and_then(gtk::ListItem::child);
        let label = row
            .and_then(|row| row.first_child())
            .and_downcast::<gtk::Label>();
        if let Some(label) = label {
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        }
    });
}

/// Wire the static widget signals (manage/refresh/search/dropdown) to component
/// inputs, returning the dropdown's selection handler.
fn wire_widget_signals(
    manage_providers_button: &gtk::Button,
    refresh_provider_button: &gtk::Button,
    search: &gtk::SearchEntry,
    provider_dropdown: &gtk::DropDown,
    sender: &ComponentSender<VideoIptvBrowser>,
) -> gtk::glib::SignalHandlerId {
    let manage_sender = sender.clone();
    manage_providers_button.connect_clicked(move |_| {
        let _ = manage_sender
            .input_sender()
            .send(VideoIptvBrowserInput::ManageProviders);
    });

    let refresh_sender = sender.clone();
    refresh_provider_button.connect_clicked(move |_| {
        let _ = refresh_sender
            .input_sender()
            .send(VideoIptvBrowserInput::Refresh);
    });

    let search_sender = sender.clone();
    search.connect_search_changed(move |entry| {
        let _ = search_sender
            .input_sender()
            .send(VideoIptvBrowserInput::Search(entry.text().to_string()));
    });

    let dropdown_sender = sender.clone();
    provider_dropdown.connect_selected_notify(move |dropdown| {
        let _ = dropdown_sender
            .input_sender()
            .send(VideoIptvBrowserInput::ProviderSelected(
                dropdown.selected() as usize
            ));
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use relm4::ComponentController;

    /// Iterate until `done`, at most five seconds.
    fn wait_until(done: impl Fn() -> bool) -> bool {
        let context = gtk::glib::MainContext::default();
        for _ in 0..500 {
            while context.pending() {
                context.iteration(false);
            }
            if done() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        false
    }

    /// A browser over `providers_file`, in the scratch home only: it refuses a
    /// home that already has providers.
    fn browser(providers_file: &str) -> relm4::component::Connector<VideoIptvBrowser> {
        let path = IptvProviderStore::config_path();
        assert!(!path.exists(), "not a scratch home");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, providers_file).unwrap();
        gtk::init().unwrap();
        adw::init().unwrap();
        let app = adw::Application::builder()
            .application_id("br.com.biglinux.IptvBrowserTest")
            .build();
        app.register(gtk::gio::Cancellable::NONE).unwrap();
        let _relm = relm4::RelmApp::<()>::from_app(app);
        VideoIptvBrowser::builder().launch(())
    }

    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn rows_belong_to_the_named_provider() {
        let dir = tempfile::tempdir().unwrap();
        let mut providers = String::new();
        for name in ["one", "two", "gone"] {
            let list = dir.path().join(format!("{name}.m3u"));
            if name != "gone" {
                let text = format!("#EXTM3U\n#EXTINF:-1,{name}\nhttp://tv.test/{name}\n");
                std::fs::write(&list, text).unwrap();
            }
            providers.push_str(&format!(
                "[[providers]]\nname = {name:?}\nsource = {{ type = \"m3u_local\", path = {list:?} }}\n"
            ));
        }
        let panel = browser(&providers).detach();
        let shown = || {
            let model = panel.model();
            model.shown.as_ref().map(|provider| provider.name.clone())
        };
        let answered = || panel.model().answer != NetworkAnswer::Pending;
        wait_until(|| !gtk::glib::MainContext::default().pending());
        std::thread::sleep(std::time::Duration::from_millis(100));
        wait_until(|| true);
        assert_eq!(
            panel.model().load_generation,
            0,
            "a hidden panel loaded a list"
        );

        let window = gtk::Window::builder().child(panel.widget()).build();
        window.present();
        assert!(wait_until(|| shown().as_deref() == Some("one")));

        panel.emit(VideoIptvBrowserInput::ProviderSelected(2));
        assert!(wait_until(|| panel.model().selected == 2 && answered()));
        assert_eq!(shown(), None, "the rows of another provider stayed");

        panel.emit(VideoIptvBrowserInput::ProviderSelected(1));
        assert!(wait_until(|| shown().as_deref() == Some("two")));
        let generation = panel.model().load_generation;
        let store = panel.model().store.clone();
        store.borrow_mut().remove(0);
        panel.emit(VideoIptvBrowserInput::ProviderRemoved(0));
        panel.emit(VideoIptvBrowserInput::ProvidersChanged);
        assert!(wait_until(|| panel.model().selected == 0));
        wait_until(|| true);
        assert_eq!(panel.model().provider_dropdown.selected(), 0);
        assert_eq!(panel.model().load_generation, generation);
        assert_eq!(shown().as_deref(), Some("two"));

        let mut edited = store.borrow().providers[0].clone();
        edited.name = "three".into();
        store.borrow_mut().update(0, edited);
        panel.emit(VideoIptvBrowserInput::ProvidersChanged);
        assert!(wait_until(|| shown().as_deref() == Some("three")));
        window.destroy();
    }

    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn first_provider_replaces_the_empty_page() {
        let panel = browser("").detach();
        let window = gtk::Window::builder().child(panel.widget()).build();
        window.present();
        let (empty, channels) = {
            let model = panel.model();
            (model.empty.clone(), model.channels.clone())
        };
        assert!(empty.is_visible() && !channels.is_visible());

        let store = panel.model().store.clone();
        store.borrow_mut().add(IptvProvider::default());
        panel.emit(VideoIptvBrowserInput::ProvidersChanged);
        assert!(wait_until(|| channels.is_visible() && !empty.is_visible()));

        store.borrow_mut().remove(0);
        panel.emit(VideoIptvBrowserInput::ProvidersChanged);
        assert!(wait_until(|| empty.is_visible() && !channels.is_visible()));
        window.destroy();
    }

    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn damaged_provider_file_is_reported() {
        let panel = browser("[[providers]\nname = ").detach();
        let window = gtk::Window::builder().child(panel.widget()).build();
        window.present();
        let status = panel.model().status.clone();
        assert!(wait_until(
            || status.is_mapped() && !status.label().is_empty()
        ));
        assert!(status.label().contains("iptv-providers.toml"));
        window.destroy();
    }
}
