//! Relm4 podcast tab: subscriptions list, RSS search/discovery, add-feed
//! dialog.
//!
//! Rendering: one virtualized [`MediaListView`](crate::media_list) carries both
//! sections (Subscriptions + Search Results) as a single recycling `ListView`,
//! so only the ~visible rows become widgets and only their artwork is fetched
//! (in `bind`, off-thread, cached). Disk reads/writes (subscriptions + the
//! title cache) run off the GTK thread; missing feed titles resolve once in the
//! background and re-render, instead of one fetch per row at build time.
//!
//! Push-model: subscription CRUD, podcast search (network) and feed-title
//! fetches are internal; selecting a feed emits `PodcastPanelOutput::LoadFeed`.

use big_gtk_kit::tooltip;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use relm4::{Component, ComponentParts, ComponentSender};

use crate::media_list::{MediaListView, MediaRow, RowImage};
use crate::search_notice::SearchNotice;
use big_media_components::player_chrome::spawn_blocking_result;
use big_media_data::i18n::i18n;
use big_media_data::library::podcast::{
    FeedError, PodcastSearchResult, Subscriptions, cache_feed_title, fetch_feed, load_feed,
    load_subscriptions, load_title_cache, search_podcasts,
};
use big_media_widgets::layout::name_prompt::{BigNamePromptSpec, prompt_name_with_reply};

/// Artwork pixel size for a podcast row.
const ICON_PX: i32 = 40;
/// Row tag: a subscription (unsubscribe action).
const TAG_SUB: u32 = 1;
/// Row tag: a search result (subscribe action).
const TAG_SEARCH: u32 = 2;

/// Messages accepted by [`PodcastPanel`].
#[derive(Debug)]
pub enum PodcastPanelInput {
    /// (Re)load the subscription list + title cache from disk (off-thread).
    RefreshFeeds,
    /// Disk load finished: subscriptions + cached titles.
    FeedsLoaded {
        /// Subscribed feed URLs, or why they could not be read.
        subscriptions: Result<Subscriptions, String>,
        /// Cached feed-url → title map.
        titles: HashMap<String, String>,
    },
    /// Select a feed: highlight it and ask the shell to load it.
    ActivateFeed(String),
    /// Run a podcast search for `query`.
    Search(String),
    /// A search finished; the answer to one replaced or cleared is dropped.
    SearchFinished {
        /// Generation this answer belongs to.
        generation: u32,
        /// Podcasts found, or `None` when the directory did not answer.
        results: Option<Vec<PodcastSearchResult>>,
    },
    /// Run the last search again after it failed.
    TryAgain,
    /// Hide the search section (query cleared).
    ClearSearch,
    /// Subscribe to a feed (save off-thread + refresh).
    Subscribe {
        /// Feed URL.
        url: String,
        /// The title it carries, when its feed was read already.
        title: Option<String>,
    },
    /// Unsubscribe from a feed URL (save off-thread + refresh).
    Unsubscribe(String),
    /// Subscribe again to a feed at the place it had in the list.
    Resubscribe {
        /// Feed URL.
        url: String,
        /// Its place among the subscriptions.
        position: usize,
    },
    /// Feed-title fetch finished for a subscribed URL.
    FeedTitleResolved {
        /// Feed URL.
        url: String,
        /// Resolved title, or `None` when the feed could not be fetched.
        title: Option<String>,
    },
    /// The feed at `url` loaded for playing, and names itself `title`.
    FeedLoaded {
        /// Feed URL.
        url: String,
        /// The title it carries.
        title: String,
    },
    /// Open the "add RSS feed" dialog.
    AddFeedDialog,
}

/// Intents emitted by the podcast panel.
#[derive(Debug)]
pub enum PodcastPanelOutput {
    /// Load this feed (shell switches to podcast mode and rebuilds the queue).
    LoadFeed(String),
    /// Tell the person about a problem with the subscriptions.
    Notify(String),
    /// A feed left the subscriptions; [`PodcastPanelInput::Resubscribe`] undoes it.
    Unsubscribed {
        /// Feed URL.
        url: String,
        /// The place it had among the subscriptions.
        position: usize,
        /// Its title, or the URL while that is not known.
        title: String,
    },
}

/// Relm4 podcast tab component.
pub struct PodcastPanel {
    list: MediaListView,
    scroll: gtk::ScrolledWindow,
    search_spinner: adw::Spinner,
    status: adw::StatusPage,
    notice: SearchNotice,
    /// `None` until the first read finishes; edits are refused until it succeeds.
    subscriptions: Option<Result<Subscriptions, String>>,
    titles: HashMap<String, String>,
    search_results: Vec<PodcastSearchResult>,
    /// Text of the last search.
    query: String,
    search_gen: u32,
    /// Subscribed URLs, shared into the row-suffix builder so the search
    /// "subscribe" button reflects the current set at bind time.
    subscribed: Rc<RefCell<HashSet<String>>>,
    pending_title_fetches: HashSet<String>,
    failed_title_fetches: HashSet<String>,
    active_feed: String,
}

impl Component for PodcastPanel {
    type Init = ();
    type Input = PodcastPanelInput;
    type Output = PodcastPanelOutput;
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
        let search_entry = gtk::SearchEntry::builder()
            .hexpand(true)
            .placeholder_text(i18n("Search podcasts…"))
            .build();
        search_entry.update_property(&[gtk::accessible::Property::Label(&i18n("Search podcasts"))]);
        let s = sender.clone();
        search_entry.connect_search_changed(move |entry| {
            if entry.text().trim().is_empty() {
                let _ = s.input_sender().send(PodcastPanelInput::ClearSearch);
            }
        });
        let s = sender.clone();
        search_entry.connect_activate(move |entry| {
            let query = entry.text().trim().to_string();
            if query.is_empty() {
                let _ = s.input_sender().send(PodcastPanelInput::ClearSearch);
            } else {
                let _ = s.input_sender().send(PodcastPanelInput::Search(query));
            }
        });

        let add_button =
            tooltip::icon_button("list-add-symbolic", &i18n("Add RSS Feed"), &["flat"]);
        let s = sender.clone();
        add_button.connect_clicked(move |_| {
            let _ = s.input_sender().send(PodcastPanelInput::AddFeedDialog);
        });

        let toolbar = gtk::Box::builder()
            .css_classes(["panel-toolbar"])
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .margin_start(8)
            .margin_end(8)
            .margin_top(4)
            .margin_bottom(4)
            .build();
        toolbar.append(&search_entry);
        toolbar.append(&add_button);
        root.append(&toolbar);

        let search_spinner = adw::Spinner::builder()
            .visible(false)
            .margin_top(24)
            .margin_bottom(24)
            .width_request(32)
            .height_request(32)
            .halign(gtk::Align::Center)
            .build();
        root.append(&search_spinner);

        let s = sender.input_sender().clone();
        let notice = SearchNotice::new(move || {
            let _ = s.send(PodcastPanelInput::TryAgain);
        });
        root.append(&notice.root);

        let status = adw::StatusPage::builder()
            .icon_name("microphone-sensitivity-high-symbolic")
            .title(i18n("No Podcasts"))
            .description(i18n("Search for podcasts or add an RSS feed"))
            .vexpand(true)
            .build();
        status.add_css_class("compact");
        root.append(&status);

        let subscribed: Rc<RefCell<HashSet<String>>> = Rc::new(RefCell::new(HashSet::new()));
        let list = MediaListView::new(
            {
                let sender = sender.clone();
                move |row| {
                    let _ = sender
                        .input_sender()
                        .send(PodcastPanelInput::ActivateFeed(row.id.clone()));
                }
            },
            row_suffix_builder(&sender, &subscribed),
        );
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&list.widget)
            .visible(false)
            .build();
        root.append(&scroll);

        let _ = sender.input_sender().send(PodcastPanelInput::RefreshFeeds);

        ComponentParts {
            model: Self {
                list,
                scroll,
                search_spinner,
                status,
                notice,
                subscriptions: None,
                titles: HashMap::new(),
                search_results: Vec::new(),
                query: String::new(),
                search_gen: 0,
                subscribed,
                pending_title_fetches: HashSet::new(),
                failed_title_fetches: HashSet::new(),
                active_feed: String::new(),
            },
            widgets: (),
        }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, root: &Self::Root) {
        match message {
            PodcastPanelInput::RefreshFeeds => {
                // Disk read off the GTK thread.
                let s = sender.clone();
                glib::spawn_future_local(async move {
                    let (subscriptions, titles) =
                        match gio::spawn_blocking(|| (load_subscriptions(), load_title_cache()))
                            .await
                        {
                            Ok((subscriptions, titles)) => {
                                (subscriptions.map_err(|error| error.to_string()), titles)
                            }
                            Err(_) => (
                                Err("subscription reader stopped".to_owned()),
                                HashMap::new(),
                            ),
                        };
                    let _ = s.input_sender().send(PodcastPanelInput::FeedsLoaded {
                        subscriptions,
                        titles,
                    });
                });
            }
            PodcastPanelInput::FeedsLoaded {
                subscriptions,
                titles,
            } => {
                if let Err(error) = &subscriptions {
                    log::warn!("Podcast subscriptions could not be read: {error}");
                    self.status
                        .set_title(&i18n("Podcast Subscriptions Unavailable"));
                    self.status.set_description(Some(&unreadable_notice(error)));
                    let _ = sender.output(PodcastPanelOutput::Notify(unreadable_notice(error)));
                }
                self.subscriptions = Some(subscriptions);
                self.titles = titles;
                let subs = subscribed_urls(self.subscriptions.as_ref());
                self.pending_title_fetches.retain(|url| subs.contains(url));
                self.failed_title_fetches.retain(|url| subs.contains(url));
                self.sync_subscribed();
                self.rebuild_list();
                self.resolve_missing_titles(&sender);
            }
            PodcastPanelInput::ActivateFeed(url) => {
                self.active_feed.clone_from(&url);
                self.list.set_now_playing(&self.active_feed);
                let _ = sender.output(PodcastPanelOutput::LoadFeed(url));
            }
            PodcastPanelInput::Search(query) => self.start_search(query, &sender),
            PodcastPanelInput::TryAgain => self.start_search(self.query.clone(), &sender),
            PodcastPanelInput::SearchFinished {
                generation,
                results,
            } => {
                if generation != self.search_gen {
                    return;
                }
                self.search_spinner.set_visible(false);
                match &results {
                    Some(found) if !found.is_empty() => {}
                    Some(_) => self.notice.show_empty(
                        &i18n("No Podcasts Found"),
                        &i18n("No podcast matches “{}”. Check the spelling or try another name.")
                            .replace("{}", &self.query),
                    ),
                    None => self.notice.show_failed(
                        &i18n("Could Not Search Podcasts"),
                        &i18n(
                            "The podcast directory did not answer. Check your connection, then try again.",
                        ),
                    ),
                }
                self.search_results = results.unwrap_or_default();
                self.rebuild_list();
            }
            PodcastPanelInput::ClearSearch => {
                self.search_gen = self.search_gen.wrapping_add(1);
                self.search_spinner.set_visible(false);
                self.notice.hide();
                self.search_results.clear();
                self.rebuild_list();
            }
            PodcastPanelInput::Subscribe { url, title } => {
                let Some(subscriptions) = self.editable_subscriptions(&sender) else {
                    return;
                };
                if subscriptions.urls.contains(&url) {
                    let _ = sender.output(PodcastPanelOutput::Notify(i18n("Already subscribed")));
                    return;
                }
                let position = subscriptions.urls.len();
                if let Some(title) = title {
                    self.titles.insert(url.clone(), title);
                }
                self.insert_subscription(url, position, &sender);
            }
            PodcastPanelInput::Resubscribe { url, position } => {
                self.insert_subscription(url, position, &sender);
            }
            PodcastPanelInput::Unsubscribe(url) => {
                let Some(subscriptions) = self.editable_subscriptions(&sender) else {
                    return;
                };
                let Some(position) = subscriptions.urls.iter().position(|u| u == &url) else {
                    return;
                };
                subscriptions.urls.remove(position);
                persist_subscriptions(subscriptions, &sender);
                let title = self.titles.get(&url).unwrap_or(&url).clone();
                let _ = sender.output(PodcastPanelOutput::Unsubscribed {
                    url: url.clone(),
                    position,
                    title,
                });
                self.pending_title_fetches.remove(&url);
                self.failed_title_fetches.remove(&url);
                self.sync_subscribed();
                self.rebuild_list();
            }
            PodcastPanelInput::FeedTitleResolved { url, title } => {
                self.pending_title_fetches.remove(&url);
                if !is_subscribed_url(self.subs(), &url) {
                    self.rebuild_list();
                    return;
                }
                if let Some(title) = title {
                    self.failed_title_fetches.remove(&url);
                    self.titles.insert(url, title);
                } else {
                    self.failed_title_fetches.insert(url);
                }
                self.rebuild_list();
            }
            PodcastPanelInput::FeedLoaded { url, title } => {
                if self.failed_title_fetches.remove(&url) {
                    self.titles.insert(url.clone(), title.clone());
                    self.rebuild_list();
                    gio::spawn_blocking(move || cache_feed_title(&url, &title));
                }
            }
            PodcastPanelInput::AddFeedDialog => present_add_feed_dialog(root, &sender),
        }
    }
}

impl PodcastPanel {
    fn subs(&self) -> &[String] {
        subscribed_urls(self.subscriptions.as_ref())
    }

    /// The loaded list, or `None` after telling the person why it cannot change.
    fn editable_subscriptions(
        &mut self,
        sender: &ComponentSender<Self>,
    ) -> Option<&mut Subscriptions> {
        let notice = match &mut self.subscriptions {
            Some(Ok(subscriptions)) => return Some(subscriptions),
            Some(Err(error)) => unreadable_notice(error),
            None => i18n("Podcast subscriptions are still loading"),
        };
        let _ = sender.output(PodcastPanelOutput::Notify(notice));
        None
    }

    /// Subscribe to a feed not in the list yet, at `position` or the end.
    fn insert_subscription(
        &mut self,
        url: String,
        position: usize,
        sender: &ComponentSender<Self>,
    ) {
        let Some(subscriptions) = self.editable_subscriptions(sender) else {
            return;
        };
        if subscriptions.urls.contains(&url) {
            return;
        }
        let position = position.min(subscriptions.urls.len());
        subscriptions.urls.insert(position, url.clone());
        persist_subscriptions(subscriptions, sender);
        self.failed_title_fetches.remove(&url);
        self.sync_subscribed();
        self.rebuild_list();
        self.resolve_missing_titles(sender);
    }

    fn sync_subscribed(&self) {
        let mut set = self.subscribed.borrow_mut();
        set.clear();
        set.extend(self.subs().iter().cloned());
    }

    /// Start an async podcast search, toggling the spinner.
    fn start_search(&mut self, query: String, sender: &ComponentSender<Self>) {
        self.status.set_visible(false);
        self.notice.hide();
        self.search_spinner.set_visible(true);
        self.query.clone_from(&query);
        self.search_gen = self.search_gen.wrapping_add(1);
        let generation = self.search_gen;

        let s = sender.clone();
        glib::spawn_future_local(async move {
            let results = gio::spawn_blocking(move || search_podcasts(&query))
                .await
                .unwrap_or(None);
            let _ = s.input_sender().send(PodcastPanelInput::SearchFinished {
                generation,
                results,
            });
        });
    }

    /// Build the combined section list (Subscriptions + Search Results) and swap
    /// it into the view; toggle the empty status page.
    fn rebuild_list(&self) {
        let mut rows: Vec<MediaRow> = Vec::new();

        if !self.subs().is_empty() {
            rows.push(MediaRow::header(i18n("Subscriptions")));
            for url in self.subs() {
                let title = self.titles.get(url).cloned();
                let has_title = title.is_some();
                rows.push(MediaRow {
                    id: url.clone(),
                    title: title.clone().unwrap_or_else(|| url.clone()),
                    subtitle: subscription_title_subtitle(
                        has_title,
                        self.failed_title_fetches.contains(url),
                    ),
                    image: RowImage::Initials {
                        text: title.unwrap_or_else(|| url.clone()),
                        size: ICON_PX,
                    },
                    header: None,
                    favicon: String::new(),
                    group: String::new(),
                    tag: TAG_SUB,
                });
            }
        }

        if !self.search_results.is_empty() {
            rows.push(MediaRow::header(i18n("Search Results")));
            for result in &self.search_results {
                rows.push(search_row(result));
            }
        }

        let has_content = !rows.is_empty();
        self.list.set_items(rows);
        self.list.set_now_playing(&self.active_feed);
        self.scroll.set_visible(has_content);
        self.status.set_visible(
            !has_content && !self.search_spinner.get_visible() && !self.notice.root.get_visible(),
        );
    }

    /// Resolve titles for subscriptions missing from the cache, off-thread and
    /// ONCE (not one fetch per row at build): each fetch caches its title and
    /// re-renders. Bounded by the number of uncached subs (the user's own list).
    fn resolve_missing_titles(&mut self, sender: &ComponentSender<Self>) {
        let missing = title_fetch_candidates(
            self.subs(),
            &self.titles,
            &self.pending_title_fetches,
            &self.failed_title_fetches,
        );
        for url in missing {
            self.pending_title_fetches.insert(url.clone());
            let s = sender.clone();
            glib::spawn_future_local(async move {
                let request_url = url.clone();
                let title = gio::spawn_blocking(move || {
                    let feed = fetch_feed(&request_url)?;
                    cache_feed_title(&request_url, &feed.title);
                    Some(feed.title)
                })
                .await
                .ok()
                .flatten();
                let _ = s
                    .input_sender()
                    .send(PodcastPanelInput::FeedTitleResolved { url, title });
            });
        }
    }
}

/// Admit a save of the edited list; saves run one at a time and the latest wins.
fn persist_subscriptions(subscriptions: &Subscriptions, sender: &ComponentSender<PodcastPanel>) {
    if let Err(error) = subscriptions.save() {
        log::warn!("Podcast subscriptions not saved: {error}");
        let _ = sender.output(PodcastPanelOutput::Notify(i18n(
            "Podcast subscriptions could not be saved",
        )));
    }
}

fn subscribed_urls(subscriptions: Option<&Result<Subscriptions, String>>) -> &[String] {
    match subscriptions {
        Some(Ok(subscriptions)) => &subscriptions.urls,
        Some(Err(_)) | None => &[],
    }
}

fn unreadable_notice(error: &str) -> String {
    i18n("Podcast subscriptions could not be read, so changes are not saved: {}")
        .replace("{}", error)
}

fn subscription_title_subtitle(has_title: bool, has_failed_title_fetch: bool) -> Option<String> {
    if has_title {
        return None;
    }
    Some(if has_failed_title_fetch {
        i18n("Title unavailable")
    } else {
        i18n("Loading…")
    })
}

fn title_fetch_candidates(
    subs: &[String],
    titles: &HashMap<String, String>,
    pending_title_fetches: &HashSet<String>,
    failed_title_fetches: &HashSet<String>,
) -> Vec<String> {
    subs.iter()
        .filter(|url| !titles.contains_key(*url))
        .filter(|url| !pending_title_fetches.contains(*url))
        .filter(|url| !failed_title_fetches.contains(*url))
        .cloned()
        .collect()
}

fn is_subscribed_url(subs: &[String], url: &str) -> bool {
    subs.iter().any(|sub| sub == url)
}

/// Build a search-result [`MediaRow`] (artwork loads visible-only in `bind`).
fn search_row(result: &PodcastSearchResult) -> MediaRow {
    let image = if result.artwork_url.is_empty() {
        RowImage::Initials {
            text: result.title.clone(),
            size: ICON_PX,
        }
    } else {
        RowImage::Remote {
            url: result.artwork_url.clone(),
            initials: result.title.clone(),
            size: ICON_PX,
            fetch: std::sync::Arc::new(|url: &str| {
                use big_os_kit::http_client::{RequestHeaders, http_get_bytes_capped};
                let timeout = std::time::Duration::from_secs(15);
                let response =
                    http_get_bytes_capped(url, &RequestHeaders::default(), 1024 * 1024, timeout);
                response.ok().filter(|r| r.status == 200).map(|r| r.bytes)
            }),
        }
    };
    MediaRow {
        id: result.feed_url.clone(),
        title: result.title.clone(),
        subtitle: Some(search_result_subtitle(result)),
        image,
        header: None,
        favicon: String::new(),
        group: String::new(),
        tag: TAG_SEARCH,
    }
}

/// The per-row action-button factory: subscriptions get unsubscribe, search
/// results get subscribe (reflecting the current subscribed set).
fn row_suffix_builder(
    sender: &ComponentSender<PodcastPanel>,
    subscribed: &Rc<RefCell<HashSet<String>>>,
) -> impl Fn(&MediaRow) -> Vec<gtk::Widget> + 'static {
    let sender = sender.clone();
    let subscribed = subscribed.clone();
    move |row| match row.tag {
        TAG_SUB => {
            let remove = tooltip::icon_button(
                "user-trash-symbolic",
                &i18n("Unsubscribe"),
                &["flat", "error"],
            );
            remove.set_valign(gtk::Align::Center);
            remove.update_property(&[gtk::accessible::Property::Label(&i18n(
                "Unsubscribe from podcast",
            ))]);
            let s = sender.clone();
            let url = row.id.clone();
            remove.connect_clicked(move |_| {
                let _ = s
                    .input_sender()
                    .send(PodcastPanelInput::Unsubscribe(url.clone()));
            });
            vec![remove.upcast()]
        }
        TAG_SEARCH => {
            let already = subscribed.borrow().contains(&row.id);
            let icon = if already {
                "object-select-symbolic"
            } else {
                "list-add-symbolic"
            };
            let sub = tooltip::icon_button(icon, &i18n("Subscribe"), &["flat"]);
            sub.set_valign(gtk::Align::Center);
            sub.set_sensitive(!already);
            sub.update_property(&[gtk::accessible::Property::Label(&i18n(
                "Subscribe to podcast",
            ))]);
            if !already {
                let s = sender.clone();
                let feed_url = row.id.clone();
                sub.connect_clicked(move |button| {
                    let _ = s.input_sender().send(PodcastPanelInput::Subscribe {
                        url: feed_url.clone(),
                        title: None,
                    });
                    button.set_sensitive(false);
                    button.set_icon_name("object-select-symbolic");
                });
            }
            vec![sub.upcast()]
        }
        _ => Vec::new(),
    }
}

/// Format the "author · genre · N episodes" subtitle for a search result.
fn search_result_subtitle(result: &PodcastSearchResult) -> String {
    let episodes = i18n("episodes");
    if !result.author.is_empty() && !result.genre.is_empty() {
        format!(
            "{} · {} · {} {episodes}",
            result.author, result.genre, result.episode_count
        )
    } else if !result.author.is_empty() {
        format!("{} · {} {episodes}", result.author, result.episode_count)
    } else {
        format!("{} {episodes}", result.episode_count)
    }
}

/// Present the "add RSS feed" dialog parented to the panel's toplevel window.
/// It subscribes only to an address that answers with a feed.
fn present_add_feed_dialog(root: &gtk::Box, sender: &ComponentSender<PodcastPanel>) {
    let Some(window) = root.root().and_downcast::<gtk::Window>() else {
        return;
    };

    let spec = BigNamePromptSpec {
        title: i18n("Add RSS Feed"),
        description: Some(i18n("Paste the podcast RSS feed URL below.")),
        entry_title: i18n("RSS feed URL"),
        prefill: String::new(),
        accept_label: i18n("Subscribe"),
        content_width: 440,
        content_height: 260,
    };
    let s = sender.clone();
    prompt_name_with_reply(
        Some(window.upcast_ref()),
        &spec,
        -1,
        accepted_podcast_feed_url,
        move |url, reply| {
            let s = s.clone();
            let request_url = url.clone();
            spawn_blocking_result(
                move || {
                    let feed = load_feed(&request_url)?;
                    cache_feed_title(&request_url, &feed.title);
                    Ok(feed.title)
                },
                move |title| match title {
                    Ok(title) if reply.is_awaited() => {
                        reply.close();
                        let _ = s.input_sender().send(PodcastPanelInput::Subscribe {
                            url,
                            title: Some(title),
                        });
                    }
                    Ok(_) => {}
                    Err(error) => reply.refuse(&refused_feed_text(error)),
                },
            );
        },
    );
}

/// Why an address was not subscribed to, short enough for the entry's title.
fn refused_feed_text(error: FeedError) -> String {
    match error {
        FeedError::Unreachable => i18n("This address did not answer"),
        FeedError::TooLarge => i18n("The podcast at this address is too large"),
        FeedError::Unreadable => i18n("There is no podcast at this address"),
    }
}

fn accepted_podcast_feed_url(url: &str) -> Option<String> {
    let url = url.trim();
    big_media_engines::url::is_http_url(url).then(|| url.to_owned())
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use super::{
        accepted_podcast_feed_url, is_subscribed_url, subscription_title_subtitle,
        title_fetch_candidates,
    };

    #[test]
    fn feed_url_trims_valid_input() {
        assert_eq!(
            accepted_podcast_feed_url("  https://example.test/feed.xml  "),
            Some("https://example.test/feed.xml".into())
        );
        assert_eq!(
            accepted_podcast_feed_url("http://example.test/feed.xml"),
            Some("http://example.test/feed.xml".into())
        );
    }

    #[test]
    fn feed_url_rejects_non_http() {
        assert_eq!(accepted_podcast_feed_url(""), None);
        assert_eq!(accepted_podcast_feed_url("file:///tmp/feed.xml"), None);
        assert_eq!(accepted_podcast_feed_url("feed://example.test/rss"), None);
        assert_eq!(accepted_podcast_feed_url("https://   "), None);
    }

    #[test]
    fn title_fetch_skips_known_urls() {
        let subs = vec![
            "https://example.test/resolved.xml".into(),
            "https://example.test/pending.xml".into(),
            "https://example.test/failed.xml".into(),
            "https://example.test/new.xml".into(),
        ];
        let titles = HashMap::from([(
            "https://example.test/resolved.xml".into(),
            "Resolved".into(),
        )]);
        let pending = HashSet::from(["https://example.test/pending.xml".into()]);
        let failed = HashSet::from(["https://example.test/failed.xml".into()]);

        assert_eq!(
            title_fetch_candidates(&subs, &titles, &pending, &failed),
            vec!["https://example.test/new.xml".to_string()]
        );
    }

    #[test]
    fn failed_fetch_stops_title_loading() {
        assert_eq!(subscription_title_subtitle(true, false), None);
        assert_eq!(
            subscription_title_subtitle(false, false),
            Some("Loading…".into())
        );
        assert_eq!(
            subscription_title_subtitle(false, true),
            Some("Title unavailable".into())
        );
    }

    #[test]
    fn late_fetch_after_unsubscribe_ignored() {
        let subs = vec!["https://example.test/active.xml".into()];

        assert!(is_subscribed_url(&subs, "https://example.test/active.xml"));
        assert!(!is_subscribed_url(
            &subs,
            "https://example.test/removed.xml"
        ));
    }

    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn podcast_search_says_why_it_lists_nothing() {
        use super::{PodcastPanel, PodcastPanelInput};
        use adw::prelude::*;
        use relm4::{Component, ComponentController};

        gtk::init().unwrap();
        adw::init().unwrap();
        let app = adw::Application::builder()
            .application_id("br.com.biglinux.PodcastSearchTest")
            .build();
        app.register(gtk::gio::Cancellable::NONE).unwrap();
        let _relm = relm4::RelmApp::<()>::from_app(app);
        let panel = PodcastPanel::builder().launch(()).detach();
        let context = gtk::glib::MainContext::default();
        let settle = || {
            while context.pending() {
                context.iteration(false);
            }
        };
        let shown = || {
            let model = panel.model();
            (model.notice.root.get_visible(), model.status.get_visible())
        };
        for results in [Some(Vec::new()), None] {
            panel.emit(PodcastPanelInput::Search("zzz".into()));
            settle();
            assert_eq!(shown(), (false, false), "while it searches");
            let generation = panel.model().search_gen;
            let answer = PodcastPanelInput::SearchFinished {
                generation,
                results,
            };
            panel.emit(answer);
            settle();
            assert_eq!(shown(), (true, false));
        }
        panel.emit(PodcastPanelInput::Search("zzz".into()));
        settle();
        let generation = panel.model().search_gen;
        panel.emit(PodcastPanelInput::ClearSearch);
        panel.emit(PodcastPanelInput::SearchFinished {
            generation,
            results: None,
        });
        settle();
        assert_eq!(shown(), (false, true), "a late answer to a cleared search");
    }
}
