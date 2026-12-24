//! LRCLIB API client: free, no API key, open-source lyrics database.
//! <https://lrclib.net/docs>

use big_media_engines::url::encode_query_value as encode_url;
use big_os_kit::http_client::http_get_with_retry;
use big_os_kit::text_fold::fold;

/// Synced lyrics preferred, plain lyrics fallback.
fn lyrics_of(entry: &serde_json::Value) -> Option<String> {
    let text = |field: &str| {
        entry
            .get(field)
            .and_then(serde_json::Value::as_str)
            .filter(|text| !text.is_empty())
    };
    text("syncedLyrics")
        .or_else(|| text("plainLyrics"))
        .map(String::from)
}

fn parse_lyrics_json(body: &str) -> Option<String> {
    lyrics_of(&serde_json::from_str(body).ok()?)
}

/// The song whose lyrics are looked up. `seconds` is 0 when unknown.
#[derive(Debug, Clone, Copy)]
pub struct Song<'a> {
    pub artist: &'a str,
    pub title: &'a str,
    pub album: Option<&'a str>,
    pub seconds: f64,
}

/// How far LRCLIB itself lets the lengths of one recording be apart.
const SAME_RECORDING_SECONDS: f64 = 2.0;

impl Song<'_> {
    /// Whether an LRCLIB entry is this recording: another one has other words,
    /// or the same at other times.
    fn is_entry(&self, entry: &serde_json::Value) -> bool {
        let same = |field: &str, wanted: &str| {
            entry
                .get(field)
                .and_then(serde_json::Value::as_str)
                .is_some_and(|found| fold(found.trim()) == fold(wanted.trim()))
        };
        same("artistName", self.artist)
            && same("trackName", self.title)
            && (self.seconds <= 0.0
                || entry
                    .get("duration")
                    .and_then(serde_json::Value::as_f64)
                    .is_some_and(|found| (found - self.seconds).abs() <= SAME_RECORDING_SECONDS))
    }
}

fn request(url: &str) -> Option<String> {
    http_get_with_retry(url, &[("User-Agent", super::USER_AGENT)])
}

/// Blocking; call from a worker thread. Synced LRC preferred, plain fallback.
fn fetch_lyrics(song: &Song<'_>, album: Option<&str>) -> Option<String> {
    let mut url = format!(
        "https://lrclib.net/api/get?artist_name={}&track_name={}",
        encode_url(song.artist),
        encode_url(song.title),
    );
    if let Some(album) = album {
        url.push_str("&album_name=");
        url.push_str(&encode_url(album));
    }
    if song.seconds > 0.0 {
        url.push_str(&format!("&duration={:.0}", song.seconds));
    }
    parse_lyrics_json(&request(&url)?)
}

/// The lyrics of the first search result that is `song` and has any.
fn matching_lyrics(body: &str, song: &Song<'_>) -> Option<String> {
    let results: Vec<serde_json::Value> = serde_json::from_str(body).ok()?;
    results
        .iter()
        .filter(|entry| song.is_entry(entry))
        .find_map(lyrics_of)
}

/// Last-resort fallback (plain text only). Blocking.
fn fetch_lyrics_ovh(artist: &str, title: &str) -> Option<String> {
    let url = format!(
        "https://api.lyrics.ovh/v1/{}/{}",
        encode_url(artist),
        encode_url(title),
    );

    let json: serde_json::Value = serde_json::from_str(&request(&url)?).ok()?;

    json.get("lyrics")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// Cascade: LRCLIB exact (with album) → LRCLIB exact (no album, since album
/// metadata is often wrong) → the LRCLIB search result that is this song →
/// lyrics.ovh. Blocking.
#[must_use]
pub fn fetch_lyrics_with_fallback(song: &Song<'_>) -> Option<String> {
    let search = || {
        let query = encode_url(&format!("{} {}", song.artist, song.title));
        let body = request(&format!("https://lrclib.net/api/search?q={query}"))?;
        matching_lyrics(&body, song)
    };
    song.album
        .and_then(|album| fetch_lyrics(song, Some(album)))
        .or_else(|| fetch_lyrics(song, None))
        .or_else(search)
        .or_else(|| fetch_lyrics_ovh(song.artist, song.title))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_url_ascii_passthrough() {
        assert_eq!(encode_url("hello"), "hello");
        assert_eq!(encode_url("Hello123"), "Hello123");
    }

    #[test]
    fn encode_url_unreserved_chars() {
        assert_eq!(encode_url("a-b_c.d~e"), "a-b_c.d~e");
    }

    #[test]
    fn encode_url_spaces_and_special() {
        assert_eq!(encode_url("hello world"), "hello%20world");
        assert_eq!(encode_url("a&b=c"), "a%26b%3Dc");
    }

    #[test]
    fn encode_url_unicode() {
        let encoded = encode_url("café");
        assert_eq!(encoded, "caf%C3%A9");
    }

    #[test]
    fn encode_url_empty() {
        assert_eq!(encode_url(""), "");
    }

    #[test]
    fn encode_url_quotes() {
        assert_eq!(encode_url("\"quoted\""), "%22quoted%22");
    }

    #[test]
    fn parse_lyrics_prefers_synced() {
        let json = r#"{"syncedLyrics":"[00:01]Hello","plainLyrics":"Hello"}"#;
        assert_eq!(parse_lyrics_json(json), Some("[00:01]Hello".to_string()));
    }

    #[test]
    fn parse_lyrics_falls_back_to_plain() {
        let json = r#"{"syncedLyrics":"","plainLyrics":"Hello world"}"#;
        assert_eq!(parse_lyrics_json(json), Some("Hello world".to_string()));
    }

    #[test]
    fn parse_lyrics_null_synced() {
        let json = r#"{"syncedLyrics":null,"plainLyrics":"Just plain"}"#;
        assert_eq!(parse_lyrics_json(json), Some("Just plain".to_string()));
    }

    #[test]
    fn parse_lyrics_both_empty() {
        let json = r#"{"syncedLyrics":"","plainLyrics":""}"#;
        assert_eq!(parse_lyrics_json(json), None);
    }

    #[test]
    fn parse_lyrics_missing_keys() {
        let json = r#"{"other":"data"}"#;
        assert_eq!(parse_lyrics_json(json), None);
    }

    #[test]
    fn parse_lyrics_invalid_json() {
        assert_eq!(parse_lyrics_json("not json"), None);
    }

    #[test]
    fn search_takes_only_this_recording() {
        let song = Song {
            artist: "Cássia Eller",
            title: "Malandragem",
            album: None,
            seconds: 246.0,
        };
        let entry = |artist: &str, title: &str, seconds: f64, lyrics: &str| {
            serde_json::json!({
                "artistName": artist, "trackName": title, "duration": seconds,
                "syncedLyrics": null, "plainLyrics": lyrics,
            })
        };
        let cover = entry("Outra Banda", "Malandragem", 246.0, "cover");
        let live = entry("Cássia Eller", "Malandragem", 301.0, "live");
        let other = entry("Cássia Eller", "Por Enquanto", 246.0, "other song");
        let silent = entry("Cássia Eller", "Malandragem", 246.0, "");
        let right = entry("CASSIA ELLER", "malandragem ", 247.5, "right");
        let found = |entries: &[&serde_json::Value], song: &Song<'_>| {
            matching_lyrics(&serde_json::to_string(entries).unwrap(), song)
        };
        let wrong = [&cover, &live, &other, &silent];
        assert_eq!(found(&wrong, &song), None);
        let all = [&cover, &live, &other, &silent, &right];
        assert_eq!(found(&all, &song).as_deref(), Some("right"));
        let unknown_length = Song {
            seconds: 0.0,
            ..song
        };
        assert_eq!(found(&wrong, &unknown_length).as_deref(), Some("live"));
        assert_eq!(matching_lyrics("bad", &song), None);
    }
}
