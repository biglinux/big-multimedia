//! The IPTV channels in their groups, on the shared [`MediaListView`]: a list
//! may hold tens of thousands of them, each with a logo on a server, so only
//! the rows in view have widgets and fetch their logos.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use big_gtk_kit::tooltip;
use big_media_components::text::search_text;
use big_player_ui::media_list::{ImageFetcher, MediaListView, MediaRow, RowImage};
use relm4::ComponentSender;

use crate::i18n::{i18n, ni18n};
use crate::media::iptv::IptvChannel;
use crate::video::ui::iptv::favorites::IptvFavorites;
use crate::video::ui::iptv::logos;
use crate::video::ui::iptv::{VideoIptvBrowser, VideoIptvBrowserInput};

/// Logo pixel size in the channel list.
const LOGO_PX: i32 = 40;

/// Row tag: a channel in its own group.
const TAG_CHANNEL: u32 = 0;
/// Row tag: a channel in the favorites, listed in its own group too.
const TAG_FAVORITE: u32 = 1;

/// The channel list and what it needs to list the rows of another search or
/// provider.
pub struct ChannelListView {
    /// Root `ListView`, the browser component's `ScrolledWindow` child. It has
    /// to be the direct child: a box around it puts a viewport between, and
    /// the list then draws only its first rows however far it scrolls.
    pub root: gtk::Widget,
    /// Save state of the favorites, shown above the list, outside its scroll,
    /// while there are channels to star.
    pub status: gtk::Widget,
    view: MediaListView,
    all_channels: RefCell<Vec<IptvChannel>>,
    favorites: Rc<RefCell<IptvFavorites>>,
    /// False while the rows come from a list whose channel URLs carry its
    /// credentials: a favorite would write them to a plain file.
    starrable: Rc<Cell<bool>>,
    fetch_logo: RefCell<ImageFetcher>,
    last_query: RefCell<String>,
}

impl ChannelListView {
    #[must_use]
    pub fn new(sender: ComponentSender<VideoIptvBrowser>) -> Self {
        let favorites = Rc::new(RefCell::new(IptvFavorites::load()));
        let starrable = Rc::new(Cell::new(true));

        let on_activate = {
            let sender = sender.clone();
            move |row: &MediaRow| {
                let _ = sender
                    .input_sender()
                    .send(VideoIptvBrowserInput::PlayChannel {
                        url: row.id.clone(),
                        title: row.title.clone(),
                    });
            }
        };

        // Per-row suffix: the favorite-toggle star (rebuilt on each visible bind).
        let build_suffix = {
            let favorites = favorites.clone();
            let starrable = starrable.clone();
            move |row: &MediaRow| -> Vec<gtk::Widget> {
                if row.header.is_some() || row.id.is_empty() {
                    return Vec::new();
                }
                let url = row.id.clone();
                let is_favorite = favorites.borrow().contains(&url);
                let favorite_button = tooltip::icon_toggle_button(
                    star_icon(is_favorite),
                    &i18n("Toggle favorite"),
                    is_favorite,
                    &["flat", "circular"],
                );
                favorite_button.set_valign(gtk::Align::Center);
                // A star saved by an older build can still be taken off.
                let secret = !starrable.get() || big_media_engines::url::redact_url(&url) != url;
                if secret && !is_favorite {
                    favorite_button.set_sensitive(false);
                    favorite_button.set_tooltip_text(Some(&i18n(
                        "This channel's address holds the provider's password, so it cannot be a favorite.",
                    )));
                }
                let favorites = favorites.clone();
                let sender = sender.clone();
                favorite_button.connect_toggled(move |button| {
                    let now_starred = favorites.borrow_mut().toggle(&url);
                    button.set_icon_name(star_icon(now_starred));
                    let _ = sender
                        .input_sender()
                        .send(VideoIptvBrowserInput::FavoriteToggled);
                });
                vec![favorite_button.upcast()]
            }
        };

        let view = MediaListView::new(on_activate, build_suffix);
        let status_store = favorites.clone();
        let retry_store = favorites.clone();
        let status = crate::settings::saving::document_status(
            move || status_store.borrow().save_status(),
            move || retry_store.borrow().retry_save(),
        );
        status.set_visible(false);
        Self {
            root: view.widget.clone(),
            status: status.upcast(),
            view,
            all_channels: RefCell::default(),
            favorites,
            starrable,
            fetch_logo: RefCell::new(logo_fetcher("", "")),
            last_query: RefCell::default(),
        }
    }

    /// Whether the next channel set may be starred; takes effect with
    /// [`Self::set_channels`].
    pub fn set_starrable(&self, starrable: bool) {
        self.starrable.set(starrable);
    }

    /// Set the per-provider HTTP headers used for logo fetches.
    pub fn set_headers(&self, user_agent: &str, referer: &str) {
        self.fetch_logo.replace(logo_fetcher(user_agent, referer));
    }

    /// Replace the channel set, still filtered by the search the person typed:
    /// the entry keeps its text across a reload.
    pub fn set_channels(&self, channels: Vec<IptvChannel>) {
        self.status.set_visible(!channels.is_empty());
        self.all_channels.replace(channels);
        self.resplice();
    }

    /// Move stars saved under the first URL of each pair to the second; the
    /// rows show them from the next [`Self::set_channels`].
    pub fn rename_favorites(&self, renames: Vec<(String, String)>) {
        self.favorites.borrow_mut().rename(renames);
    }

    /// List the channels whose name or group matches `query`, from the first.
    pub fn apply_filter(&self, query: &str) {
        self.last_query.replace(query.to_string());
        self.resplice();
        self.view.scroll_to_top();
    }

    /// List again the channels that match the last search, each group and the
    /// favorites under a header.
    pub fn resplice(&self) {
        let wanted = search_text(self.last_query.borrow().trim());
        let channels = self.all_channels.borrow();
        // Nothing was listed, so nothing was searched: the status says why.
        if channels.is_empty() {
            self.view.set_items(Vec::new());
            return;
        }
        let filtered: Vec<&IptvChannel> = channels
            .iter()
            .filter(|c| {
                wanted.is_empty()
                    || search_text(&c.name).contains(&wanted)
                    || search_text(&c.group).contains(&wanted)
            })
            .collect();

        if filtered.is_empty() {
            self.view
                .set_items(vec![MediaRow::header(i18n("No Channels"))]);
            return;
        }

        let fetch_logo = self.fetch_logo.borrow();
        let mut rows = Vec::new();
        let sections = channel_sections(&filtered, &self.favorites.borrow());
        for (group_name, list, tag) in sections {
            let subtitle = ni18n("{} channel", "{} channels", list.len() as u64)
                .replace("{}", &list.len().to_string());
            rows.push(MediaRow::header(format!("{group_name}  ·  {subtitle}")));
            for ch in list {
                rows.push(channel_row(ch, tag, &fetch_logo));
            }
        }
        self.view.set_items(rows);
    }
}

/// Fetches the logos of a provider that wants these HTTP headers.
fn logo_fetcher(user_agent: &str, referer: &str) -> ImageFetcher {
    let (user_agent, referer) = (user_agent.to_owned(), referer.to_owned());
    Arc::new(move |url: &str| logos::fetch_bytes(url, &user_agent, &referer))
}

/// One channel row, whose id is the channel's URL.
fn channel_row(channel: &IptvChannel, tag: u32, fetch_logo: &ImageFetcher) -> MediaRow {
    let image = if channel.logo.is_empty() {
        RowImage::Icon {
            name: "video-x-generic-symbolic".to_owned(),
            size: LOGO_PX,
        }
    } else {
        RowImage::Remote {
            url: channel.logo.clone(),
            initials: channel.name.clone(),
            size: LOGO_PX,
            fetch: Arc::clone(fetch_logo),
        }
    };
    MediaRow {
        id: channel.url.clone(),
        title: channel.name.clone(),
        subtitle: (!channel.group.is_empty()).then(|| channel.group.clone()),
        image,
        header: None,
        favicon: String::new(),
        group: channel.group.clone(),
        tag,
    }
}

/// The sections of the list, each a title, its channels and their row tag: the
/// favorites first when there are any, then every group.
fn channel_sections<'a>(
    filtered: &[&'a IptvChannel],
    favorites: &IptvFavorites,
) -> Vec<(String, Vec<&'a IptvChannel>, u32)> {
    let starred = filtered.iter().copied();
    let starred: Vec<_> = starred.filter(|ch| favorites.contains(&ch.url)).collect();
    let favorites = (!starred.is_empty()).then(|| (i18n("Favorites"), starred, TAG_FAVORITE));
    let groups = group_channels(filtered).into_iter();
    favorites
        .into_iter()
        .chain(groups.map(|(name, list)| (name, list, TAG_CHANNEL)))
        .collect()
}

/// Group filtered channels by `group-title`, preserving first-seen order;
/// empty groups fold into a single translated "Ungrouped" bucket.
fn group_channels<'a>(filtered: &[&'a IptvChannel]) -> Vec<(String, Vec<&'a IptvChannel>)> {
    let ungrouped = i18n("Ungrouped");
    let mut grouped: Vec<(String, Vec<&IptvChannel>)> = Vec::new();
    let mut positions: HashMap<&str, usize> = HashMap::new();
    for ch in filtered {
        let name = if ch.group.is_empty() {
            ungrouped.as_str()
        } else {
            ch.group.as_str()
        };
        let position = *positions.entry(name).or_insert_with(|| {
            grouped.push((name.to_owned(), Vec::new()));
            grouped.len() - 1
        });
        grouped[position].1.push(ch);
    }
    grouped
}

fn star_icon(is_favorite: bool) -> &'static str {
    if is_favorite {
        "starred-symbolic"
    } else {
        "non-starred-symbolic"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favorites_come_first_and_stay_in_their_group() {
        let channel = |name: &str, group: &str| IptvChannel {
            name: name.to_owned(),
            url: format!("http://tv/{name}"),
            group: group.to_owned(),
            ..IptvChannel::default()
        };
        let channels = [
            channel("one", "News"),
            channel("two", "Sport"),
            channel("three", "News"),
        ];
        let listed: Vec<&IptvChannel> = channels.iter().collect();
        let shown = |favorites: &IptvFavorites| -> Vec<Vec<String>> {
            channel_sections(&listed, favorites)
                .into_iter()
                .map(|(_, list, _)| list.iter().map(|ch| ch.name.clone()).collect())
                .collect()
        };
        let mut favorites = IptvFavorites::default();
        assert_eq!(shown(&favorites), [vec!["one", "three"], vec!["two"]]);
        favorites.toggle_in_memory("http://tv/two");
        favorites.toggle_in_memory("http://tv/elsewhere");
        assert_eq!(
            shown(&favorites),
            [vec!["two"], vec!["one", "three"], vec!["two"]]
        );
    }
    #[test]
    fn groups_keep_first_seen_order() {
        let ungrouped = i18n("Ungrouped");
        let channels = ["Sport", "", "News", "Sport", &ungrouped].map(|group| IptvChannel {
            group: group.to_owned(),
            ..IptvChannel::default()
        });
        let listed: Vec<&IptvChannel> = channels.iter().collect();
        let groups: Vec<(String, usize)> = group_channels(&listed)
            .into_iter()
            .map(|(name, list)| (name, list.len()))
            .collect();
        assert_eq!(
            groups,
            [("Sport".into(), 2), (ungrouped, 2), ("News".into(), 1)]
        );
    }
}
