//! Fuzz target bodies, one per parser of outside bytes; each `fuzz_targets/`
//! adapter calls one of them.

use big_media_runtime::media::iptv::{
    MAX_PLAYLIST_ENTRIES, decode_playlist, parse_channel_list, parse_m3u_content,
};
use big_media_engines::url::{
    ListOrigin, accepts_list_entry, filename_from_url_path, is_http_url, redact_url,
};

/// Every episode a feed keeps has an address a network list may name.
pub fn podcast_feed(data: &[u8]) {
    let Ok(xml) = std::str::from_utf8(data) else {
        return;
    };
    if let Some(feed) = big_media_data::library::podcast::parse_feed(xml) {
        for episode in &feed.episodes {
            assert!(
                accepts_list_entry(&episode.audio_url, ListOrigin::Network),
                "kept episode address {:?}",
                episode.audio_url
            );
        }
    }
}

/// Kept stations have a name and an HTTP stream; favicons are HTTP or empty;
/// the spam filter only removes.
pub fn radio_stations(data: &[u8]) {
    let Ok(body) = std::str::from_utf8(data) else {
        return;
    };
    let all = big_media_engines::radio_browser::parse_stations_json(body);
    for (name, url, _, _, favicon) in &all {
        assert!(!name.is_empty(), "station without a name");
        assert!(is_http_url(url), "station stream {url:?}");
        assert!(
            favicon.is_empty() || is_http_url(favicon),
            "favicon {favicon:?}"
        );
    }
    let filtered = big_media_engines::radio_browser::parse_stations_json_filtered(body);
    assert!(
        filtered.iter().all(|station| all.contains(station)),
        "filter added a station"
    );
}

/// An IPTV list stays under the entry cap, and the channel list keeps only
/// addresses a network list may name, counting the rest.
pub fn iptv_playlist(data: &[u8]) {
    let text = decode_playlist(data.to_vec());
    let parsed = parse_m3u_content(&text);
    assert!(
        parsed.entries.len() <= MAX_PLAYLIST_ENTRIES,
        "entry cap exceeded"
    );
    let channels = parse_channel_list(&text, ListOrigin::Network);
    assert_eq!(
        channels.entries.len() + channels.skipped,
        parsed.entries.len()
    );
    for channel in &channels.entries {
        assert!(
            accepts_list_entry(&channel.url, ListOrigin::Network),
            "kept {:?}",
            channel.url
        );
    }
}

/// A playlist file (PLS when the first byte is odd, else M3U) never panics the
/// reader and stays under the entry cap.
pub fn playlist_file(data: &[u8]) {
    let Some((&kind, content)) = data.split_first() else {
        return;
    };
    let extension = if kind % 2 == 1 { "pls" } else { "m3u" };
    let path = std::env::temp_dir().join(format!(
        "big-multimedia-fuzz-{}.{extension}",
        std::process::id()
    ));
    std::fs::write(&path, content).expect("write the playlist file");
    if let Ok(playlist) = big_media_runtime::media::playlist_scan::parse_playlist_file(&path) {
        assert!(
            playlist.entries.len() <= MAX_PLAYLIST_ENTRIES,
            "entry cap exceeded"
        );
    }
    std::fs::remove_file(&path).expect("remove the playlist file");
}

/// URL helpers keep their documented shapes on any string.
pub fn url_parsing(data: &[u8]) {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if let Some(path) = big_os_kit::uri_path::local_path(text) {
        assert!(path.is_absolute(), "file URI path {path:?}");
    }
    let name = filename_from_url_path(text, "fallback.bin");
    assert!(
        !name.is_empty() && !name.contains('/') && name.len() <= 200,
        "file name {name:?}"
    );
    let redacted = redact_url(text);
    if text.contains('#') {
        assert!(redacted.ends_with("#***"), "fragment kept in {redacted:?}");
    }
}

/// A container duration (MP4 when the first byte is odd, else Matroska) is
/// either unknown or a finite positive number of seconds.
pub fn container_duration(data: &[u8]) {
    let Some((&kind, bytes)) = data.split_first() else {
        return;
    };
    if let Some(seconds) = big_media_runtime::media::fuzz_read_duration(bytes, kind % 2 == 1) {
        assert!(seconds.is_finite() && seconds > 0.0, "duration {seconds}");
    }
}

/// Ordered chapters are found whatever the edition holds before them, and
/// any other start of a Matroska file gets an answer.
pub fn ordered_chapters(data: &[u8]) {
    let orders = big_media_runtime::media::fuzz_may_order_chapters;
    orders(data);
    let ordered_flag = [0x45, 0xDD, 0x81, 1];
    let size = u32::try_from(data.len() + ordered_flag.len()).expect("an input of libFuzzer");
    let film = [
        &[0x1A, 0x45, 0xDF, 0xA3, 0x80][..],
        &[0x18, 0x53, 0x80, 0x67, 0xFF],
        &[0x10, 0x43, 0xA7, 0x70],
        &(0x1000_0000 | size).to_be_bytes(),
        data,
        &ordered_flag,
    ];
    assert!(orders(&film.concat()), "ordered chapters missed");
}
