//! Extended M3U (IPTV) parser.
//!
//! Handles the `#EXTINF:` subset used by IPTV playlists:
//!
//! ```text
//! #EXTINF:-1 tvg-id="..." tvg-name="..." tvg-logo="..." group-title="...",Display Name
//! https://stream.example.com/channel.m3u8
//! ```
//!
//! Tolerates missing attributes, unquoted spaces in names, and blank/comment
//! lines. Attribute parsing is permissive: IPTV playlists in the wild are
//! sloppy and strict parsing loses channels.

use std::path::Path;

use big_media_engines::media_files::{is_media_file, is_playlist_file};

use super::channel::IptvChannel;

/// Most entries kept from one playlist: a 64 MiB list of bare lines would
/// otherwise become tens of millions of entries and several gigabytes.
pub const MAX_PLAYLIST_ENTRIES: usize = 100_000;

/// The entries of one playlist, at most [`MAX_PLAYLIST_ENTRIES`].
#[derive(Debug, PartialEq, Eq)]
pub struct PlaylistEntries<T> {
    pub entries: Vec<T>,
    /// The playlist listed more entries than were kept.
    pub truncated: bool,
    /// Entries left out because the list may not name them, see
    /// [`big_media_engines::url::accepts_list_entry`].
    pub skipped: usize,
}

impl<T> Default for PlaylistEntries<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            truncated: false,
            skipped: 0,
        }
    }
}

/// What the person is told when a list was cut at [`MAX_PLAYLIST_ENTRIES`] or
/// named entries the player does not open.
#[must_use]
pub fn left_out_notice(truncated: bool, skipped: usize) -> Option<String> {
    use big_media_data::i18n::{i18n, ni18n};
    let mut notice = Vec::new();
    if truncated {
        notice.push(
            i18n("Only the first {} entries of the playlist were loaded.")
                .replace("{}", &MAX_PLAYLIST_ENTRIES.to_string()),
        );
    }
    if skipped > 0 {
        notice.push(
            ni18n(
                "{} entry was skipped: its file was not found or its format is not supported.",
                "{} entries were skipped: their files were not found or their formats are not supported.",
                skipped as u64,
            )
            .replace("{}", &skipped.to_string()),
        );
    }
    (!notice.is_empty()).then(|| notice.join(" "))
}

/// The channels of an IPTV list from `origin`, without those whose address the
/// list may not name.
#[must_use]
pub fn parse_channel_list(
    content: &str,
    origin: big_media_engines::url::ListOrigin,
) -> PlaylistEntries<IptvChannel> {
    let mut channels = parse_m3u_content(content);
    let listed = channels.entries.len();
    channels
        .entries
        .retain(|channel| big_media_engines::url::accepts_list_entry(&channel.url, origin));
    channels.skipped = listed - channels.entries.len();
    channels
}

impl<T> PlaylistEntries<T> {
    /// Keeps `entry` while under the cap; false, and marked truncated, once full.
    pub fn push(&mut self, entry: T) -> bool {
        if self.entries.len() == MAX_PLAYLIST_ENTRIES {
            log::warn!("playlist over {MAX_PLAYLIST_ENTRIES} entries truncated");
            self.truncated = true;
            return false;
        }
        self.entries.push(entry);
        true
    }
}

/// Parse an in-memory M3U/M3U8 playlist string into channel entries.
#[must_use]
pub fn parse_m3u_content(content: &str) -> PlaylistEntries<IptvChannel> {
    let mut channels = PlaylistEntries::default();
    let mut pending = IptvChannel::default();
    // A byte-order mark would turn `#EXTM3U` into a channel URL.
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);

    for line in content.lines() {
        let line = line.trim();
        if line.starts_with("#EXTINF:") {
            pending = IptvChannel {
                name: extract_display_name(line),
                group: extract_attr(line, "group-title").unwrap_or_default(),
                logo: extract_attr(line, "tvg-logo").unwrap_or_default(),
                url: String::new(),
            };
        } else if !line.is_empty() && !line.starts_with('#') {
            let mut ch = std::mem::take(&mut pending);
            if ch.name.is_empty() || ch.name.contains("://") {
                ch.name = unnamed_channel(line);
            }
            ch.url = line.to_string();
            if !channels.push(ch) {
                break;
            }
        }
    }

    channels
}

/// Largest playlist file read from disk. IPTV provider lists run to tens of
/// megabytes; anything bigger is refused instead of loaded into memory.
pub const MAX_PLAYLIST_BYTES: u64 = 64_000_000;

/// Playlist text from its bytes: UTF-8, or else Latin-1, the encoding of
/// older `.m3u` lists, where every byte is a character.
#[must_use]
pub fn decode_playlist(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes)
        .unwrap_or_else(|error| error.into_bytes().into_iter().map(char::from).collect())
}

/// Read a playlist file, refusing files over [`MAX_PLAYLIST_BYTES`] and
/// anything that is not a regular file once links are resolved.
#[must_use]
pub fn read_playlist_text(path: &Path) -> Option<String> {
    match std::fs::canonicalize(path)
        .and_then(|real| big_os_kit::file_io::read_bounded_if_exists(&real, MAX_PLAYLIST_BYTES))
    {
        Ok(bytes) => bytes.map(decode_playlist),
        Err(error) => {
            log::warn!("playlist not read: {error}");
            None
        }
    }
}

/// The quoted value of `attr`, matched by its whole name among the attributes
/// before the display name.
fn extract_attr(line: &str, attr: &str) -> Option<String> {
    let mut quoted = false;
    let mut previous = ' ';
    for (pos, character) in line.char_indices() {
        match character {
            '"' => quoted = !quoted,
            ',' if !quoted => return None,
            _ if !quoted && previous.is_whitespace() => {
                if let Some(rest) = line[pos..]
                    .strip_prefix(attr)
                    .and_then(|rest| rest.strip_prefix("=\""))
                {
                    let end = rest.find('"')?;
                    return Some(rest[..end].to_string());
                }
            }
            _ => {}
        }
        previous = character;
    }
    None
}

/// The name after the first comma outside the quoted attributes: a name may
/// hold commas of its own ("Globo, SP"), and an attribute value too.
pub(crate) fn extract_display_name(line: &str) -> String {
    let mut quoted = false;
    for (pos, character) in line.char_indices() {
        match character {
            '"' => quoted = !quoted,
            ',' if !quoted => return line[pos + 1..].trim().to_string(),
            _ => {}
        }
    }
    if !quoted {
        return String::new();
    }
    // A stray quote hides every comma after it.
    line.rsplit_once("\",")
        .map_or_default(|(_, name)| name.trim().to_string())
}

/// What a channel without a name is called: the file its address names, or else
/// the server. Any other part of the address may be the account's login, and the
/// name reaches the window title and other programs.
fn unnamed_channel(url: &str) -> String {
    let Some((_, address)) = url.split_once("://") else {
        return url.to_string();
    };
    let ends = ['?', '#', '|', ';'];
    let (before, after) = address
        .find(ends)
        .map_or((address, ""), |at| address.split_at(at));
    // A login may hold those characters too: the server follows the last `@`.
    let address = match after.rsplit_once('@') {
        Some((_, rest)) if !before.contains('/') => rest.split(ends).next().unwrap_or_default(),
        _ => before.rsplit_once('@').map_or(before, |(_, rest)| rest),
    };
    let (server, path) = address.split_once('/').unwrap_or((address, ""));
    let folders: Vec<&str> = path.split('/').collect();
    match folders[..] {
        // A panel's address that ends at the login.
        ["live", _, file] if !is_media_file(file) && !is_playlist_file(file) => server,
        [.., file] if file.contains('.') => file,
        _ => server,
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    proptest::proptest! {
        // Playlists come from disk and the network: any text parses without
        // panicking, into at most one entry per line.
        #[test]
        fn parse_never_panics(text in "\\PC{0,4096}") {
            proptest::prop_assert!(parse_m3u_content(&text).entries.len() <= text.lines().count());
        }

        // Oracle: the playlist rendered from the channels in the documented
        // `#EXTINF` shape lists them back, with a `tvg-id` the model drops. An
        // address as a name is not kept: `unnamed_channels_hide_the_login`.
        #[test]
        fn rendered_channels_parse_back(
            channels in proptest::collection::vec(
                (
                    "[^\"\\r\\n]{0,20}",
                    "[^\"\\r\\n]{0,20}",
                    "[^\"\\r\\n]{0,20}",
                    "[^\\s](?:[^\\r\\n]{0,20}[^\\s])?",
                    "https?://[a-z]{1,10}/[A-Za-z0-9/._~,-]{0,20}",
                ),
                0..20,
            )
        ) {
            let mut playlist = String::from("#EXTM3U\n");
            let mut expected = Vec::new();
            for (id, group, logo, name, url) in channels {
                proptest::prop_assume!(!name.contains("://"));
                playlist.push_str(&format!(
                    "#EXTINF:-1 tvg-id=\"{id}\" tvg-logo=\"{logo}\" group-title=\"{group}\",{name}\n{url}\n"
                ));
                expected.push(IptvChannel { name, url, group, logo });
            }
            let parsed = parse_m3u_content(&playlist);
            proptest::prop_assert_eq!(parsed.entries, expected);
            proptest::prop_assert!(!parsed.truncated);
        }
    }

    #[test]
    fn stray_quote_keeps_the_name_and_hides_the_login() {
        let list = "#EXTINF:-1 tvg-name=\"TV 24\"\" group-title=\"News\",Canal 24\nhttp://srv/live/ana/pw/24.ts\n\
                    http://ana:pw@srv/live/ana/pw/25.ts?token=pw\nhttp://ana:pw@srv\n/films/a.mkv\n";
        let names: Vec<String> = parse_m3u_content(list)
            .entries
            .into_iter()
            .map(|channel| channel.name)
            .collect();
        assert_eq!(names, ["Canal 24", "25.ts", "srv", "/films/a.mkv"]);
    }

    #[test]
    fn unnamed_channels_hide_the_login() {
        for (list, name) in [
            ("http://srv/live/ana/pw/", "srv"),
            ("http://srv/live/ana/pw", "srv"),
            (
                "http://srv/live/ana/pw/24.ts|User-Agent=x&Referer=http://h/ana/pw",
                "24.ts",
            ),
            ("http://ana:p/w@srv", "srv"),
            ("http://ana:p;w@srv/1.ts", "1.ts"),
            ("http://ana:p#w@srv/1.ts", "1.ts"),
            ("http://srv/live/ana/p.w", "srv"),
            ("http://srv/live/sports/ch1.m3u8", "ch1.m3u8"),
            ("http://srv/live.php;user=ana;pw=x", "live.php"),
            (
                "#EXTINF:-1,http://ana:pw@srv/7.ts\nhttp://ana:pw@srv/7.ts",
                "7.ts",
            ),
            (
                "#EXTINF:-1 group-title=\"News, Sports\"\nhttp://srv/7.ts",
                "7.ts",
            ),
            (
                "#EXTINF:-1 tvg-logo=\"http://srv/l?u=ana,pw=x\"\nhttp://srv/7.ts",
                "7.ts",
            ),
            (
                "#EXTINF:-1 tvg-name=\"G\"\" group-title=\"TV\",Globo, SP\nhttp://srv/7.ts",
                "Globo, SP",
            ),
        ] {
            assert_eq!(parse_m3u_content(list).entries[0].name, name, "{list}");
        }
    }

    #[test]
    fn channel_lists_name_only_streams() {
        use big_media_engines::url::ListOrigin;
        let dir = tempfile::tempdir().unwrap();
        let recording = dir.path().join("recording.ts");
        std::fs::write(&recording, b"").unwrap();
        let list = format!(
            "#EXTM3U\n#EXTINF:-1,Graph\nav://lavfi:sine,ametadata=mode=print:file={}\n\
             #EXTINF:-1,Descriptor\nfdclose://0\n#EXTINF:-1,Local\n{}\n\
             #EXTINF:-1,System\n/etc/hostname\n#EXTINF:-1,Multicast\nUDP://@239.0.0.1:1234\n",
            dir.path().join("written").display(),
            recording.display()
        );
        for (origin, names, skipped) in [
            (ListOrigin::Network, vec!["Multicast"], 4),
            (ListOrigin::LocalFile, vec!["Local", "Multicast"], 3),
        ] {
            let channels = parse_channel_list(&list, origin);
            let kept: Vec<&str> = channels.entries.iter().map(|c| c.name.as_str()).collect();
            assert_eq!((kept, channels.skipped), (names, skipped), "{origin:?}");
        }
    }

    #[test]
    fn names_keep_their_commas() {
        let input = "#EXTINF:-1 group-title=\"News, Brazil\",Globo, SP\nhttp://a/1\n";
        let channels = parse_m3u_content(input).entries;
        assert_eq!(channels[0].name, "Globo, SP");
        assert_eq!(channels[0].group, "News, Brazil");
    }

    #[test]
    fn byte_order_mark_is_skipped() {
        let input = "\u{feff}#EXTM3U\n#EXTINF:-1,One\nhttp://a/1\n";
        let channels = parse_m3u_content(input).entries;
        assert_eq!(channels.len(), 1);
        assert_eq!(channels[0].name, "One");
    }

    #[test]
    fn latin1_file_still_lists_its_channels() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("list.m3u");
        std::fs::write(&path, b"#EXTINF:-1,Canal Not\xedcias\nhttp://a/1\n").unwrap();
        let channels = parse_m3u_content(&read_playlist_text(&path).unwrap()).entries;
        assert_eq!(channels.len(), 1);
        assert_eq!(channels[0].name, "Canal Notícias");
        assert_eq!(channels[0].url, "http://a/1");
    }

    #[test]
    fn playlist_reader_refuses_pipes_and_oversize() {
        let dir = tempfile::tempdir().unwrap();
        let list = dir.path().join("list.m3u");
        std::fs::write(&list, "#EXTINF:-1,One\nhttp://a/1\n").unwrap();
        let link = dir.path().join("link.m3u");
        std::os::unix::fs::symlink(&list, &link).unwrap();
        assert!(read_playlist_text(&link).is_some_and(|text| text.contains("One")));

        let oversize = dir.path().join("big.m3u");
        std::fs::File::create(&oversize)
            .unwrap()
            .set_len(MAX_PLAYLIST_BYTES + 1)
            .unwrap();
        assert_eq!(read_playlist_text(&oversize), None);

        let pipe = dir.path().join("pipe.m3u");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&pipe)
                .status()
                .unwrap()
                .success()
        );
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || done.send(read_playlist_text(&pipe)).unwrap());
        // A plain open waits for a writer that never comes.
        let read = finished.recv_timeout(std::time::Duration::from_secs(5));
        assert_eq!(read, Ok(None));
    }

    #[test]
    fn parses_basic_channels() {
        let input = "\
#EXTM3U
#EXTINF:-1,Channel One
http://stream1.example.com/live
#EXTINF:-1,Channel Two
http://stream2.example.com/live
";
        let channels = parse_m3u_content(input).entries;
        assert_eq!(channels.len(), 2);
        assert_eq!(channels[0].name, "Channel One");
        assert_eq!(channels[0].url, "http://stream1.example.com/live");
        assert_eq!(channels[1].name, "Channel Two");
    }

    #[test]
    fn captures_group_title() {
        let input = "\
#EXTINF:-1 group-title=\"Sports\",ESPN
http://espn.example.com
#EXTINF:-1 group-title=\"News\",CNN
http://cnn.example.com
";
        let channels = parse_m3u_content(input).entries;
        assert_eq!(channels[0].group, "Sports");
        assert_eq!(channels[1].group, "News");
    }

    #[test]
    fn captures_tvg_logo_and_group() {
        let input = "#EXTINF:-1 tvg-id=\"espn.us\" tvg-logo=\"http://logo.png\" group-title=\"HD\",ESPN\n\
             http://espn.example.com\n";
        let channels = parse_m3u_content(input).entries;
        assert_eq!(channels[0].logo, "http://logo.png");
        assert_eq!(channels[0].group, "HD");
    }

    #[test]
    fn empty_input_yields_empty() {
        assert_eq!(parse_m3u_content("").entries, Vec::<IptvChannel>::new());
    }

    #[test]
    fn header_only_yields_empty() {
        assert_eq!(
            parse_m3u_content("#EXTM3U\n").entries,
            Vec::<IptvChannel>::new()
        );
    }

    #[test]
    fn url_without_extinf_is_named_by_its_server() {
        let input = "http://stream.example.com/live\n";
        let channels = parse_m3u_content(input).entries;
        assert_eq!(channels.len(), 1);
        assert_eq!(channels[0].name, "stream.example.com");
    }

    #[test]
    fn skips_comments_and_blanks() {
        let input = "\
#EXTM3U

# a comment
#EXTINF:-1,Only
http://only.example.com

";
        let channels = parse_m3u_content(input).entries;
        assert_eq!(channels.len(), 1);
        assert_eq!(channels[0].name, "Only");
    }

    #[test]
    fn group_resets_between_entries() {
        let input = "\
#EXTINF:-1 group-title=\"Sports\",ESPN
http://espn.example.com
#EXTINF:-1,NoGroup
http://nogroup.example.com
";
        let channels = parse_m3u_content(input).entries;
        assert_eq!(channels[0].group, "Sports");
        assert_eq!(channels[1].group, "");
    }

    #[test]
    fn trims_whitespace_around_name_and_url() {
        let input = "  #EXTINF:-1,  Trimmed  \n  http://example.com  \n";
        let channels = parse_m3u_content(input).entries;
        assert_eq!(channels.len(), 1);
        assert_eq!(channels[0].name, "Trimmed");
        assert_eq!(channels[0].url, "http://example.com");
    }

    #[test]
    fn display_name_skips_commas_inside_attributes() {
        let input = "#EXTINF:-1 tvg-id=\"x,y\",Real Name\nhttp://u.example.com\n";
        let channels = parse_m3u_content(input).entries;
        assert_eq!(channels[0].name, "Real Name");
    }

    #[test]
    fn extract_attr_finds_quoted_value() {
        let line = r#"#EXTINF:-1 tvg-id="" group-title="Sports",ESPN"#;
        assert_eq!(extract_attr(line, "group-title"), Some("Sports".into()));
    }

    #[test]
    fn extract_attr_returns_none_when_missing() {
        let line = "#EXTINF:-1,Channel Name";
        assert_eq!(extract_attr(line, "group-title"), None);
    }

    #[test]
    fn extract_attr_returns_empty_for_empty_value() {
        let line = r#"#EXTINF:-1 group-title="",Test"#;
        assert_eq!(extract_attr(line, "group-title"), Some(String::new()));
    }

    #[test]
    fn extract_attr_allows_spaces_in_value() {
        let line = r#"#EXTINF:-1 group-title="News & Sports",CNN"#;
        assert_eq!(
            extract_attr(line, "group-title"),
            Some("News & Sports".into())
        );
    }

    #[test]
    fn extract_attr_matches_whole_names() {
        for (line, expected) in [
            (r#"#EXTINF:-1 x-tvg-logo="a" tvg-logo="b",N"#, Some("b")),
            (r#"#EXTINF:-1 x-tvg-logo="a",N"#, None),
            (
                r#"#EXTINF:-1 tvg-name="tvg-logo=" tvg-logo="b",N"#,
                Some("b"),
            ),
            (r#"#EXTINF:-1 tvg-name=" tvg-logo=",N"#, None),
            (r#"#EXTINF:-1,Name tvg-logo="c""#, None),
        ] {
            assert_eq!(
                extract_attr(line, "tvg-logo").as_deref(),
                expected,
                "{line}"
            );
        }
    }

    #[test]
    fn entries_past_the_cap_are_dropped() {
        let at_cap = "http://a/\n".repeat(100_000);
        let parsed = parse_m3u_content(&at_cap);
        assert_eq!((parsed.entries.len(), parsed.truncated), (100_000, false));
        let parsed = parse_m3u_content(&format!("{at_cap}http://b/\n"));
        assert_eq!((parsed.entries.len(), parsed.truncated), (100_000, true));
        assert_eq!(parsed.entries.last().unwrap().url, "http://a/");
    }
}
