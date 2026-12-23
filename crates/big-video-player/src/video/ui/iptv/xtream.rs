//! Minimal Xtream Codes API client.
//!
//! Xtream Codes is a de-facto commercial IPTV panel format used by most paid
//! providers. Its `player_api.php` answers in JSON: first the account (whether
//! the user name and password are right, whether the plan is active, which
//! stream formats it serves), then the live categories and channels. Only
//! live TV is read; VOD and series are a later-phase enhancement.
//!
//! The panel's `get.php` export would return everything as one M3U, but on a
//! paid plan that list carries every film and series too, tens of megabytes
//! that a player of live channels does not need. It stays the fallback for
//! panels without the JSON API.
//!
//! The channels are turned into M3U text, so the cache and the parser are the
//! same as for an M3U provider. Its stream URLs carry [`CREDENTIALS`] in place
//! of the account's user name and password, which [`stream_url`] puts back
//! when a channel plays. Engine-free helper; blocking, so call it from a
//! worker thread.

use std::fmt;

use big_media_engines::url::encode_query_value as urlencode;
use big_os_kit::http_client::RequestHeaders;
use big_os_kit::uri_path::percent_decoded;
use serde::Deserialize;
use serde::de::{
    DeserializeOwned, DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor,
};
use serde_json::Value;

use super::fetcher::{FetchError, fetch_text};
use crate::media::iptv::{MAX_PLAYLIST_BYTES, MAX_PLAYLIST_ENTRIES, parse_m3u_content};

/// Largest account answer parsed into a JSON tree; a real one is a few
/// kilobytes.
const MAX_ACCOUNT_BYTES: usize = 1024 * 1024;

/// Longest name or category written into a line-up. A category name is repeated
/// for each of its channels.
const MAX_FIELD_BYTES: usize = 512;

/// Longest logo address written into a line-up; a cut one would not load.
const MAX_ICON_BYTES: usize = 4096;

/// Longest stream id written into a line-up, past any 64-bit number.
const MAX_STREAM_ID_BYTES: usize = 20;

/// The path segment standing for `user/password` in a stored stream URL.
/// Braces are not valid in a URL path, so no panel URL holds it.
const CREDENTIALS: &str = "/{credentials}/";

/// `url` from a stored line-up with the account's credentials put back.
#[must_use]
pub(super) fn stream_url(url: &str, username: &str, password: &str) -> String {
    url.replace(
        CREDENTIALS,
        &format!("/{}/{}/", urlencode(username), urlencode(password)),
    )
}

/// Whether `url` is a stored stream URL waiting for an account's credentials.
#[must_use]
pub(super) fn names_credentials(url: &str) -> bool {
    url.contains(CREDENTIALS)
}

/// `text` percent-decoded, or as written when an escape is malformed.
fn decoded(text: &str) -> Vec<u8> {
    percent_decoded(text).unwrap_or_else(|| text.as_bytes().to_vec())
}

/// Whether `text` carries `password` as written or in any percent-encoding of
/// its characters; a space may also be a `+`, as in a query.
#[must_use]
pub(super) fn shows_password(text: &str, password: &str) -> bool {
    if password.is_empty() {
        return false;
    }
    let holds = |bytes: &[u8]| {
        bytes
            .windows(password.len())
            .any(|window| window == password.as_bytes())
    };
    // Piece by piece, so one malformed escape does not hide the others.
    text.contains(password)
        || text
            .split(['/', '?', '&', '=', '"'])
            .filter(|piece| piece.contains(['%', '+']))
            .any(|piece| holds(&decoded(piece)) || holds(&decoded(&piece.replace('+', " "))))
}

/// Shortest password looked for inside longer text. A shorter one, such as
/// `12`, is found in the numbers of most addresses.
const MIN_DISTINCT_PASSWORD_BYTES: usize = 6;

/// Whether `address` carries the account's password: in its query, or outside
/// it where nothing but the login is written so. A short password counts only
/// as a whole query value or beside the user name.
fn shows_login(address: &str, username: &str, password: &str) -> bool {
    if password.is_empty() {
        return false;
    }
    let query = address.split_once('?').map_or("", |(_, query)| query);
    let is_value = query.split(['&', '#', ';']).any(|part| {
        let value = part.split_once('=').map_or(part, |(_, value)| value);
        spells(value, password) || spells(&value.replace('+', " "), password)
    });
    let distinct = password.len() >= MIN_DISTINCT_PASSWORD_BYTES;
    let is_value = is_value
        || [query.to_owned(), query.replace('+', " ")]
            .iter()
            .any(|query| {
                names_value(query.as_bytes(), password) || names_value(&decoded(query), password)
            });
    if is_value || (distinct && shows_password(query, password)) {
        return true;
    }
    let basic = gtk::glib::base64_encode(format!("{username}:{password}").as_bytes());
    let basic = basic.trim_end_matches('=').as_bytes();
    // Piece by piece, so one malformed escape does not hide the others.
    let plain: Vec<u8> = address
        .split_inclusive(['/', '?', '&', '=', ':', '@'])
        .flat_map(decoded)
        .collect();
    [address.as_bytes(), &plain].iter().any(|text| {
        text.windows(basic.len()).any(|window| window == basic)
            || if distinct {
                stands_alone(text, password.as_bytes())
            } else {
                stand_together(text, username.as_bytes(), password.as_bytes())
            }
    })
}

/// Whether `text` holds `username` and then `password`, with nothing but
/// punctuation or spaces between and no letter or digit against either end.
fn stand_together(text: &[u8], username: &[u8], password: &[u8]) -> bool {
    let is_word = |byte: Option<&u8>| byte.is_some_and(u8::is_ascii_alphanumeric);
    let follows = |rest: &[u8]| {
        // The password may itself start with punctuation.
        (1..rest.len())
            .take_while(|&gap| !is_word(rest.get(gap - 1)))
            .any(|gap| {
                let after = rest[gap..].strip_prefix(password);
                after.is_some_and(|after| !is_word(after.first()))
            })
    };
    !username.is_empty()
        && text
            .windows(username.len())
            .enumerate()
            .any(|(at, window)| {
                window == username
                    && !is_word(at.checked_sub(1).and_then(|before| text.get(before)))
                    && follows(&text[at + username.len()..])
            })
}

/// Whether `query` gives `value` to a parameter, in quotes or not, whatever
/// separates it from what comes next.
fn names_value(query: &[u8], value: &str) -> bool {
    ["=", "=\"", "='"].iter().any(|before| {
        let given = [before.as_bytes(), value.as_bytes()].concat();
        query.windows(given.len()).enumerate().any(|(at, window)| {
            window == given
                && query
                    .get(at + given.len())
                    .is_none_or(|next| b"&#;|,?/ \"'".contains(next))
        })
    })
}

/// Whether `text` holds `part` with no letter or digit against either end, so
/// the password `123456` is not found in the stream number `1234567`.
fn stands_alone(text: &[u8], part: &[u8]) -> bool {
    text.windows(part.len()).enumerate().any(|(at, window)| {
        window == part
            && !at
                .checked_sub(1)
                .is_some_and(|before| text[before].is_ascii_alphanumeric())
            && !text
                .get(at + part.len())
                .is_some_and(u8::is_ascii_alphanumeric)
    })
}

/// Whether `piece` is `text`, as written or in any percent-encoding.
fn spells(piece: &str, text: &str) -> bool {
    piece == text || (piece.contains('%') && decoded(piece) == text.as_bytes())
}

/// `line` with each pair of path segments that spells the account, as written
/// or in any percent-encoding, replaced by [`CREDENTIALS`].
fn with_credentials_marked(line: &str, username: &str, password: &str) -> String {
    if username.is_empty() || password.is_empty() {
        return line.to_owned();
    }
    // A user name or password with a raw slash spans several segments.
    let line = line.replace(&format!("/{username}/{password}/"), CREDENTIALS);
    let segments: Vec<&str> = line.split('/').collect();
    let mut marked = String::with_capacity(line.len());
    let mut index = 0;
    while index < segments.len() {
        if index > 0 {
            marked.push('/');
        }
        // A slash follows the pair, so it is never the last segment.
        if index > 0
            && index + 2 < segments.len()
            && spells(segments[index], username)
            && spells(segments[index + 1], password)
        {
            marked.push_str(CREDENTIALS.trim_matches('/'));
            index += 2;
        } else {
            marked.push_str(segments[index]);
            index += 1;
        }
    }
    marked
}

/// Empty the names and icon addresses that carry the account's credentials.
fn drop_shown_logins(
    categories: &mut [Category],
    streams: &mut [LiveStream],
    username: &str,
    password: &str,
) {
    let names = categories
        .iter_mut()
        .map(|category| &mut category.category_name);
    let of_streams = streams
        .iter_mut()
        .flat_map(|stream| [&mut stream.name, &mut stream.stream_icon]);
    for text in names.chain(of_streams) {
        if shows_login(text, username, password) {
            text.clear();
        }
    }
}

/// A panel's list without its account's credentials.
pub(super) struct LineUp {
    pub m3u: String,
    /// `(as the panel wrote it, as stored)` for each stream URL changed.
    pub marked: Vec<(String, String)>,
    /// The panel lists more channels than `m3u` holds.
    pub cut_short: bool,
    /// Channels not in `m3u`, as their address shows the password elsewhere.
    pub left_out: usize,
}

/// The channels of `m3u` written again with the account's `/user/password/`
/// path segments replaced by [`CREDENTIALS`]. Only what the parser reads of a
/// list is written, so a login in any other line or attribute goes with it. A
/// channel whose address shows the login elsewhere cannot be rebuilt that way,
/// and is left out.
fn without_credentials(m3u: &str, username: &str, password: &str) -> LineUp {
    let channels = parse_m3u_content(m3u);
    let mut line_up = LineUp {
        m3u: String::from("#EXTM3U\n"),
        marked: Vec::new(),
        cut_short: channels.truncated,
        left_out: 0,
    };
    let clean = |text: String| {
        if shows_login(&text, username, password) {
            String::new()
        } else {
            text
        }
    };
    for channel in channels.entries {
        let url = with_credentials_marked(&channel.url, username, password);
        if shows_login(&url, username, password) {
            line_up.left_out += 1;
            continue;
        }
        let logo = clean(with_credentials_marked(&channel.logo, username, password));
        line_up.m3u.push_str(&format!(
            "#EXTINF:-1 tvg-logo=\"{logo}\" group-title=\"{}\",{}\n{url}\n",
            clean(channel.group),
            clean(channel.name),
        ));
        if url != channel.url {
            line_up.marked.push((channel.url, url));
        }
    }
    line_up
}

/// The live line-up of a Xtream account as M3U text, without its credentials.
pub(super) fn fetch_xtream_m3u(
    server: &str,
    username: &str,
    password: &str,
    headers: &RequestHeaders<'_>,
) -> Result<LineUp, FetchError> {
    let base = server.trim_end_matches('/');
    let api = player_api_url(base, username, password);
    let account = match fetch_text(&api, headers) {
        Ok(text) if text.len() <= MAX_ACCOUNT_BYTES => serde_json::from_str::<Value>(&text).ok(),
        Ok(_) | Err(FetchError::Status(404)) => None,
        Err(error) => return Err(error),
    };
    // No JSON API here: the panel's M3U export.
    let Some(account) = account else {
        let m3u = fetch_text(&get_php_url(base, username, password), headers)?;
        return Ok(without_credentials(&m3u, username, password));
    };
    let extension = check_account(&account)?;
    let categories = fetch_text(&format!("{api}&action=get_live_categories"), headers)?;
    let streams = fetch_text(&format!("{api}&action=get_live_streams"), headers)?;
    let mut categories = first_entries(&categories, |_: &Category| true)?;
    let mut streams = live_streams(&streams)?;
    drop_shown_logins(&mut categories, &mut streams, username, password);
    let (m3u, cut_short) = live_m3u(base, extension, &categories, &streams, MAX_PLAYLIST_BYTES);
    if m3u.lines().count() <= 1 {
        return Err(FetchError::Empty);
    }
    Ok(LineUp {
        m3u,
        marked: Vec::new(),
        cut_short,
        left_out: 0,
    })
}

#[derive(Deserialize)]
struct Category {
    #[serde(default, deserialize_with = "panel_text")]
    category_id: String,
    #[serde(default, deserialize_with = "panel_text")]
    category_name: String,
}

#[derive(Deserialize)]
struct LiveStream {
    #[serde(default, deserialize_with = "panel_text")]
    name: String,
    #[serde(default, deserialize_with = "panel_text")]
    stream_id: String,
    #[serde(default, deserialize_with = "panel_text")]
    stream_icon: String,
    #[serde(default, deserialize_with = "panel_text")]
    category_id: String,
}

/// The streams of a `get_live_streams` answer whose id is a number, the only
/// form a panel's stream URL takes.
fn live_streams(json: &str) -> Result<Vec<LiveStream>, FetchError> {
    first_entries(json, |stream: &LiveStream| {
        (1..=MAX_STREAM_ID_BYTES).contains(&stream.stream_id.len())
            && stream.stream_id.bytes().all(|b| b.is_ascii_digit())
    })
}

/// The elements of a JSON array that pass `keep`, up to one past
/// [`MAX_PLAYLIST_ENTRIES`] so the M3U parser reports the list as truncated.
/// Later elements are skipped without being built.
fn first_entries<T: DeserializeOwned>(
    json: &str,
    keep: fn(&T) -> bool,
) -> Result<Vec<T>, FetchError> {
    let mut deserializer = serde_json::Deserializer::from_str(json);
    let entries = FirstEntries { keep }
        .deserialize(&mut deserializer)
        .and_then(|entries| deserializer.end().map(|()| entries))
        .map_err(|_| FetchError::Empty)?;
    Ok(entries)
}

struct FirstEntries<T> {
    keep: fn(&T) -> bool,
}

impl<'de, T: DeserializeOwned> DeserializeSeed<'de> for FirstEntries<T> {
    type Value = Vec<T>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Vec<T>, D::Error> {
        deserializer.deserialize_any(self)
    }
}

/// A panel with nothing to list may answer an object or `null`.
impl<'de, T: DeserializeOwned> Visitor<'de> for FirstEntries<T> {
    type Value = Vec<T>;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("an array")
    }

    fn visit_unit<E>(self) -> Result<Vec<T>, E> {
        Ok(Vec::new())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Vec<T>, A::Error> {
        while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(Vec::new())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
        let mut entries = Vec::new();
        while entries.len() <= MAX_PLAYLIST_ENTRIES {
            // Read whole, so a record of another shape is skipped alone.
            let Some(value) = seq.next_element::<serde_json::Value>()? else {
                return Ok(entries);
            };
            if let Ok(entry) = T::deserialize(value)
                && (self.keep)(&entry)
            {
                entries.push(entry);
            }
        }
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(entries)
    }
}

/// A field the panel may send as a string or a number; anything else reads as
/// empty.
fn panel_text<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    deserializer.deserialize_any(TextVisitor)
}

struct TextVisitor;

impl<'de> Visitor<'de> for TextVisitor {
    type Value = String;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("a string or a number")
    }

    fn visit_str<E>(self, value: &str) -> Result<String, E> {
        Ok(value.to_owned())
    }

    fn visit_i64<E>(self, value: i64) -> Result<String, E> {
        Ok(value.to_string())
    }

    fn visit_u64<E>(self, value: u64) -> Result<String, E> {
        Ok(value.to_string())
    }

    fn visit_f64<E>(self, value: f64) -> Result<String, E> {
        Ok(value.to_string())
    }

    fn visit_bool<E>(self, _: bool) -> Result<String, E> {
        Ok(String::new())
    }

    fn visit_unit<E>(self) -> Result<String, E> {
        Ok(String::new())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<String, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(String::new())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<String, A::Error> {
        while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(String::new())
    }
}

/// `player_api.php` for the account (URL-encoding the credentials).
#[must_use]
fn player_api_url(base: &str, username: &str, password: &str) -> String {
    format!(
        "{base}/player_api.php?username={}&password={}",
        urlencode(username),
        urlencode(password)
    )
}

/// The panel's whole-account M3U export.
#[must_use]
pub(super) fn get_php_url(base: &str, username: &str, password: &str) -> String {
    let base = base.trim_end_matches('/');
    format!(
        "{base}/get.php?username={}&password={}&type=m3u_plus&output=m3u8",
        urlencode(username),
        urlencode(password)
    )
}

/// Whether the account may watch, and the stream format to ask for: HLS when
/// the plan serves it, MPEG-TS otherwise.
fn check_account(account: &Value) -> Result<&'static str, FetchError> {
    let user = &account["user_info"];
    // Panels send numbers and strings alike.
    let auth = match &user["auth"] {
        Value::Number(number) => number.as_i64() == Some(1),
        Value::String(text) => text == "1",
        Value::Bool(flag) => *flag,
        _ => false,
    };
    if !auth {
        return Err(FetchError::LoginRejected);
    }
    let status = user["status"].as_str().unwrap_or("Active");
    if !status.eq_ignore_ascii_case("active") {
        return Err(FetchError::AccountInactive(status.to_string()));
    }
    let serves_hls = user["allowed_output_formats"]
        .as_array()
        .is_some_and(|formats| formats.iter().any(|format| format == "m3u8"));
    Ok(if serves_hls { "m3u8" } else { "ts" })
}

/// `text` on one M3U line: a line break would start an entry of its own.
fn one_line(text: &str) -> String {
    text.replace(['\n', '\r'], " ")
}

/// The start of `text`, at most [`MAX_FIELD_BYTES`] of it.
fn capped(text: &str) -> &str {
    &text[..text.floor_char_boundary(MAX_FIELD_BYTES)]
}

/// An M3U attribute value: a double quote would end it early.
fn attribute(text: &str) -> String {
    one_line(&text.replace('"', "'"))
}

/// The live streams as M3U, grouped by their category names, and whether some
/// were left out to keep the text within `max_bytes`.
fn live_m3u(
    base: &str,
    extension: &str,
    categories: &[Category],
    streams: &[LiveStream],
    max_bytes: u64,
) -> (String, bool) {
    let names: std::collections::HashMap<&str, String> = categories
        .iter()
        .map(|category| {
            (
                category.category_id.as_str(),
                attribute(capped(&category.category_name)),
            )
        })
        .collect();
    let base = one_line(base);
    let mut m3u = String::from("#EXTM3U\n");
    for stream in streams {
        let group = names
            .get(stream.category_id.as_str())
            .map_or("", String::as_str);
        let icon = if stream.stream_icon.len() > MAX_ICON_BYTES {
            String::new()
        } else {
            attribute(&stream.stream_icon)
        };
        let entry = format!(
            "#EXTINF:-1 tvg-logo=\"{}\" group-title=\"{}\",{}\n{base}/live{CREDENTIALS}{}.{extension}\n",
            icon,
            group,
            one_line(capped(&stream.name)),
            stream.stream_id,
        );
        if (m3u.len() + entry.len()) as u64 > max_bytes {
            return (m3u, true);
        }
        m3u.push_str(&entry);
    }
    (m3u, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn get_php_url_trims_and_encodes() {
        let url = get_php_url("http://srv.example/", "u@x", "p&w");
        assert_eq!(
            url,
            "http://srv.example/get.php?username=u%40x&password=p%26w&type=m3u_plus&output=m3u8"
        );
    }

    #[test]
    fn player_api_url_encodes_credentials() {
        assert_eq!(
            player_api_url("https://host.tld", "u@x", "p&w"),
            "https://host.tld/player_api.php?username=u%40x&password=p%26w"
        );
    }

    #[test]
    fn account_check_reads_the_panels_answer() {
        let active = json!({"user_info": {"auth": 1, "status": "Active",
            "allowed_output_formats": ["m3u8", "ts"]}});
        assert_eq!(check_account(&active), Ok("m3u8"));
        let ts_only = json!({"user_info": {"auth": "1", "status": "Active",
            "allowed_output_formats": ["ts"]}});
        assert_eq!(check_account(&ts_only), Ok("ts"));
        let wrong = json!({"user_info": {"auth": 0}});
        assert_eq!(check_account(&wrong), Err(FetchError::LoginRejected));
        let expired = json!({"user_info": {"auth": 1, "status": "Expired"}});
        assert_eq!(
            check_account(&expired),
            Err(FetchError::AccountInactive("Expired".into()))
        );
    }

    #[test]
    fn live_streams_become_grouped_channels() {
        let categories = r#"[
            {"category_id": "1", "category_name": "News"},
            {"category_id": 2, "category_name": "Sports \"HD\""}
        ]"#;
        let streams = r#"[
            {"name": "Globo, SP", "stream_id": 101, "stream_icon": "http://logo/1.png",
             "category_id": "1", "tv_archive": [1, {"a": 2}]},
            {"name": "ESPN", "stream_id": "202", "stream_icon": null, "category_id": 2},
            {"name": "No id"}
        ]"#;
        let categories = first_entries(categories, |_: &Category| true).unwrap();
        let streams = live_streams(streams).unwrap();
        let (m3u, _) = live_m3u(
            "http://srv",
            "m3u8",
            &categories,
            &streams,
            MAX_PLAYLIST_BYTES,
        );
        let channels = parse_m3u_content(&m3u).entries;
        assert_eq!(channels.len(), 2);
        assert_eq!(channels[0].name, "Globo, SP");
        assert_eq!(channels[0].group, "News");
        assert_eq!(channels[0].logo, "http://logo/1.png");
        assert_eq!(channels[1].group, "Sports 'HD'");
        let urls: Vec<String> = channels
            .iter()
            .map(|channel| stream_url(&channel.url, "u@x", "p"))
            .collect();
        assert_eq!(
            urls,
            [
                "http://srv/live/u%40x/p/101.m3u8",
                "http://srv/live/u%40x/p/202.m3u8"
            ]
        );
    }

    #[test]
    fn long_panel_text_stays_bounded() {
        let categories = [Category {
            category_id: "1".into(),
            category_name: "\u{e9}".repeat(100_000),
        }];
        let streams: Vec<LiveStream> = (0..50)
            .map(|id| LiveStream {
                name: "n".repeat(100_000),
                stream_id: id.to_string(),
                stream_icon: "i".repeat(100_000),
                category_id: "1".into(),
            })
            .collect();
        let (whole, cut_short) = live_m3u(
            "http://srv",
            "ts",
            &categories,
            &streams,
            MAX_PLAYLIST_BYTES,
        );
        assert!(!cut_short);
        assert!(whole.len() < 50 * 2048, "{} bytes", whole.len());
        assert_eq!(parse_m3u_content(&whole).entries.len(), 50);

        let (part, cut_short) = live_m3u("http://srv", "ts", &categories, &streams, 10_000);
        assert!(cut_short);
        assert!(part.len() <= 10_000);
        assert!(!parse_m3u_content(&part).entries.is_empty());
    }

    #[test]
    fn invalid_records_skip_alone() {
        let streams = live_streams(r#"[null, 5, "x", {"name": "News", "stream_id": 7}]"#).unwrap();
        assert_eq!(streams.len(), 1);
        assert!(live_streams("[{").is_err());
    }

    #[test]
    fn stored_line_ups_hold_no_credentials() {
        let streams = live_streams(r#"[{"name": "One", "stream_id": 1}]"#).unwrap();
        let (json_api, _) = live_m3u("http://srv", "ts", &[], &streams, MAX_PLAYLIST_BYTES);
        let export = without_credentials(
            "#EXTM3U\n#EXTINF:-1,One\nhttp://srv/joe/s3cr%3Ft/1\n#EXTINF:-1,Two\nhttp://srv/live/joe/s3cr?t/2.ts\n#EXTINF:-1,Three\nhttp://srv/live.php?username=joe&password=s3cr%3Ft&stream=3\n#EXTINF:-1 tvg-logo=\"http://srv/l.png?k=s3cr%3ft\",Four\nhttp://srv/4.ts\n",
            "joe",
            "s3cr?t",
        )
        .m3u;
        for m3u in [&json_api, &export] {
            assert!(!m3u.contains("joe") && !m3u.contains("s3cr"), "{m3u}");
        }
        let played: Vec<String> = parse_m3u_content(&export)
            .entries
            .iter()
            .map(|channel| stream_url(&channel.url, "joe", "s3cr?t"))
            .collect();
        assert_eq!(
            played,
            [
                "http://srv/joe/s3cr%3Ft/1",
                "http://srv/live/joe/s3cr%3Ft/2.ts",
                "http://srv/4.ts"
            ]
        );
    }

    #[test]
    fn short_passwords_hide_no_other_channel() {
        let export = "#EXTINF:-1,Later\nhttp://srv/live/j/12/4.ts?t=120\n#EXTINF:-1,Named\nhttp://srv/x?p=12\n";
        let line_up = without_credentials(export, "j", "12");
        assert_eq!(
            line_up.m3u,
            "#EXTM3U\n#EXTINF:-1 tvg-logo=\"\" group-title=\"\",Later\nhttp://srv/live/{credentials}/4.ts?t=120\n"
        );
        assert_eq!(line_up.left_out, 1);
        let lone = without_credentials("http://srv/s/s3cr%3Ft/5.ts\n", "joe", "s3cr?t");
        assert_eq!((lone.m3u.as_str(), lone.left_out), ("#EXTM3U\n", 1));
    }

    #[test]
    fn login_outside_the_usual_places_is_not_stored() {
        let stored = |list: &str, user: &str, password: &str| {
            let line_up = without_credentials(list, user, password);
            (line_up.m3u, line_up.left_out)
        };
        for url in [
            "http://ana:secret99@srv/live/1.ts",
            "http://srv/live/ana/secret99.m3u8",
            "http://srv/play/ana:secret99/1.ts",
            "http://srv/play/ana-secret99.ts",
            "http://srv/1.ts|Authorization=Basic YW5hOnNlY3JldDk5",
        ] {
            assert_eq!(
                stored(url, "ana", "secret99"),
                ("#EXTM3U\n".to_owned(), 1),
                "{url}"
            );
        }
        for url in [
            "http://j:12@srv/x.ts",
            "http://srv/live/j/12",
            "http://srv/live/j/12.ts",
            "http://srv/play/j-12.ts",
            "http://srv/j_12/1.ts",
            "http://srv/x?p=12#a",
            "http://srv/x?t=j:12",
            "http://srv/x?p=12|User-Agent=x",
            "http://srv/x?u=j,p=12",
            "http://srv/x?p=12/",
            "http://srv/x?a=1?p=12",
            "http://srv/x?p=%2212%22",
        ] {
            assert_eq!(stored(url, "j", "12"), ("#EXTM3U\n".to_owned(), 1), "{url}");
        }
        let (named, _) = stored("#EXTINF:-1,User: j | 12\nhttp://srv/1.ts\n", "j", "12");
        assert!(named.contains("\",\nhttp://srv/1.ts"), "{named}");
        // Passwords that start with punctuation themselves.
        assert!(shows_login("http://srv/j//12/1.png", "j", "/12"));
        assert_eq!(stored("http://srv/j::12", "j", ":12").1, 1);
        // A common word as a password is found alone, not in other words.
        let list = "#EXTINF:-1 group-title=\"motorsports\",sportstv\nhttp://srv/1.ts\n";
        let (words, _) = stored(list, "ana", "sports");
        assert!(words.contains("\"motorsports\",sportstv"), "{words}");
        assert_eq!(stored("http://srv/x?p=a+b", "j", "a b").1, 1);
        assert_eq!(stored("http://srv/x?p=a=b", "j", "a=b").1, 1);
        assert_eq!(stored("http://srv/x?p=p&q", "j", "p&q").1, 1);
        // Numbers that only hold the password are other channels.
        let (other, left_out) = stored("http://srv/1234567.ts\n", "ana", "123456");
        assert!(other.ends_with("\nhttp://srv/1234567.ts\n"), "{other}");
        assert_eq!(left_out, 0);

        let (list, left_out) = stored(
            "#EXTM3U url-tvg=srv/xmltv.php?username=ana&password=secret99\n\
             #EXTVLCOPT:http-password=secret99\n\
             #EXTINF:-1,User ana secret99\nhttp://srv/2.ts\n\
             #EXTINF:-1 tvg-logo=\"http://ana:secret99@srv/1.png\" group-title=\"News\",One\n\
             http://srv/1.ts\n",
            "ana",
            "secret99",
        );
        assert_eq!(
            (list.as_str(), left_out),
            (
                "#EXTM3U\n#EXTINF:-1 tvg-logo=\"\" group-title=\"\",\nhttp://srv/2.ts\n\
                 #EXTINF:-1 tvg-logo=\"\" group-title=\"News\",One\nhttp://srv/1.ts\n",
                0
            )
        );
    }

    #[test]
    fn a_login_named_twice_is_put_back_twice() {
        let url = "http://srv/ana/pw/live/ana/pw/7.ts";
        let export = format!("#EXTINF:-1,Seven\n{url}\n");
        let line_up = without_credentials(&export, "ana", "pw");
        let stored = &line_up.marked[0].1;
        assert_eq!(stored, "http://srv/{credentials}/live/{credentials}/7.ts");
        assert_eq!(stream_url(stored, "ana", "pw"), url);
    }

    /// Each spelling names the account by RFC 3986 percent-decoding.
    #[test]
    fn every_spelling_of_the_login_is_marked() {
        for login in ["ana/p@ss%20w!", "%61na/p%40ss%20w%21", "ana/p@ss w!"] {
            let url = format!("http://srv/live/{login}/7.ts");
            let line_up = without_credentials(
                &format!(
                    "#EXTINF:-1 tvg-logo=\"http://srv/{login}/l.png\",Seven\n{url}\n#EXTINF:-1,Eight\nhttp://srv/x?p=p%40ss+w!\n"
                ),
                "ana",
                "p@ss w!",
            );
            let stored = "http://srv/live/{credentials}/7.ts";
            assert_eq!(
                line_up.m3u,
                format!(
                    "#EXTM3U\n#EXTINF:-1 tvg-logo=\"http://srv/{{credentials}}/l.png\" group-title=\"\",Seven\n{stored}\n"
                )
            );
            assert_eq!(line_up.marked, [(url.clone(), stored.to_owned())]);
            assert!(shows_password(&url, "p@ss w!"), "{url}");
        }
        assert!(!shows_password("http://srv/live/7.ts", "p@ss w!"));
    }

    #[test]
    fn panel_text_with_the_login_is_dropped() {
        let categories = r#"[{"category_id": 1, "category_name": "ana s3cret"},
            {"category_id": 2, "category_name": "News"}]"#;
        let mut categories = first_entries(categories, |_: &Category| true).unwrap();
        let mut streams = live_streams(
            r#"[{"stream_id": 1, "stream_icon": "http://srv/ana/s3cr%65t/1.png",
                 "name": "User ana Pass s3cret"},
                {"stream_id": 2, "stream_icon": "http://srv/l.png?t=s3cret"},
                {"stream_id": 3, "stream_icon": "http://srv/ana/3.png", "name": "Secrets"}]"#,
        )
        .unwrap();
        drop_shown_logins(&mut categories, &mut streams, "ana", "s3cret");
        let groups = [&categories[0], &categories[1]].map(|c| c.category_name.as_str());
        assert_eq!(groups, ["", "News"]);
        let names: Vec<&str> = streams.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["", "", "Secrets"]);
        let icons: Vec<&str> = streams.iter().map(|s| s.stream_icon.as_str()).collect();
        assert_eq!(icons, ["", "", "http://srv/ana/3.png"]);
    }

    #[test]
    fn hostile_panel_fields_stay_on_their_lines() {
        let streams = r#"[
            {"name": "Bad id", "stream_id": "7\nav://lavfi:sine"},
            {"name": "Path id", "stream_id": "../7"},
            {"name": "Float id", "stream_id": 7.5},
            {"name": "N\r\nav://lavfi:sine", "stream_id": 8, "stream_icon": "a\nb",
             "category_id": "1"}
        ]"#;
        let categories = r#"[{"category_id": "1", "category_name": "G\nfdclose://0"}]"#;
        let categories = first_entries(categories, |_: &Category| true).unwrap();
        let streams = live_streams(streams).unwrap();
        let (m3u, _) = live_m3u(
            "http://srv\n/x",
            "ts",
            &categories,
            &streams,
            MAX_PLAYLIST_BYTES,
        );
        assert_eq!(m3u.lines().count(), 3, "{m3u}");
        let channels = parse_m3u_content(&m3u).entries;
        assert_eq!(channels.len(), 1, "{m3u}");
        assert_eq!(channels[0].url, "http://srv /x/live/{credentials}/8.ts");
    }

    #[test]
    fn streams_past_the_cap_are_skipped() {
        let mut streams = String::from(r#"[{"name": "No id"}"#);
        for id in 0..100_005 {
            streams.push_str(&format!(r#",{{"stream_id": {id}}}"#));
        }
        streams.push(']');
        let streams = live_streams(&streams).unwrap();
        assert_eq!(streams.len(), 100_001);
        assert_eq!(streams[0].stream_id, "0");

        let (m3u, _) = live_m3u("http://srv", "ts", &[], &streams, MAX_PLAYLIST_BYTES);
        let channels = parse_m3u_content(&m3u);
        assert_eq!(
            (channels.entries.len(), channels.truncated),
            (100_000, true)
        );
    }

    #[test]
    fn empty_answers_list_nothing() {
        for answer in ["[]", "{}", "null"] {
            assert!(live_streams(answer).unwrap().is_empty(), "{answer}");
        }
        assert_eq!(live_streams("[").err(), Some(FetchError::Empty));
    }
}
