//! Cover Art Archive fallback: fetch album art from MusicBrainz + CAA.
//! Free API, no key needed; MusicBrainz allows one request per second.
//! Data is CC0 licensed.

use big_media_engines::url::encode_query_value as url_encode;
use big_os_kit::http_client::{RequestHeaders, http_get_bytes_capped, http_get_with_retry};
use big_os_kit::text_fold::fold;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

const MB_SEARCH: &str = "https://musicbrainz.org/ws/2/release";

fn build_mb_search_url(artist: &str, album: &str) -> String {
    let query = format!(
        "artist:\"{}\" AND release:\"{}\"",
        artist.replace('"', ""),
        album.replace('"', ""),
    );
    format!(
        "{}?query={}&fmt=json&limit=5",
        MB_SEARCH,
        url_encode(&query),
    )
}

/// Whether a release found is `album` by `artist`: the search also answers with
/// tributes and other albums whose names hold the same words.
fn is_release(release: &serde_json::Value, artist: &str, album: &str) -> bool {
    let same = |found: Option<&serde_json::Value>, wanted: &str| {
        found
            .and_then(serde_json::Value::as_str)
            .is_some_and(|found| fold(found.trim()) == fold(wanted.trim()))
    };
    let credits = release
        .get("artist-credit")
        .and_then(serde_json::Value::as_array);
    let credited = |credit: &serde_json::Value| {
        same(credit.get("name"), artist) || same(credit.pointer("/artist/name"), artist)
    };
    same(release.get("title"), album) && credits.is_some_and(|all| all.iter().any(credited))
}

/// The id is spliced into a Cover Art Archive path, so only a UUID passes.
fn extract_release_mbid(body: &str, artist: &str, album: &str) -> Option<String> {
    let json: serde_json::Value = serde_json::from_str(body).ok()?;
    json.get("releases")?
        .as_array()?
        .iter()
        .find(|release| is_release(release, artist, album))?
        .get("id")?
        .as_str()
        .filter(|id| id.len() == 36 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
        .map(String::from)
}

fn build_caa_url(mbid: &str) -> String {
    format!("https://coverartarchive.org/release/{mbid}/front-250")
}

/// One album looked up this session: `(artist, album, art, when)`.
type Lookup = (String, String, Option<Vec<u8>>, Instant);

/// Albums already looked up this session, newest last. Without it every track
/// of an album lacking embedded art would ask MusicBrainz again: two requests
/// and a 1.1 s pause per track change.
static LOOKUPS: Mutex<Vec<Lookup>> = Mutex::new(Vec::new());
const LOOKUPS_KEPT: usize = 64;
/// A miss may be the network, not the archive: ask again after this long.
const MISS_RETRY: Duration = Duration::from_secs(600);

/// Blocking; call from a background thread.
pub fn fetch_cover_art(artist: &str, album: &str) -> Option<Vec<u8>> {
    {
        let lookups = LOOKUPS.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, _, art, when)) = lookups
            .iter()
            .find(|(a, b, _, _)| a == artist && b == album)
            && (art.is_some() || when.elapsed() < MISS_RETRY)
        {
            return art.clone();
        }
    }
    let art = fetch_uncached(artist, album);
    let mut lookups = LOOKUPS.lock().unwrap_or_else(PoisonError::into_inner);
    lookups.retain(|(a, b, _, _)| a != artist || b != album);
    if lookups.len() >= LOOKUPS_KEPT {
        lookups.remove(0);
    }
    lookups.push((
        artist.to_owned(),
        album.to_owned(),
        art.clone(),
        Instant::now(),
    ));
    art
}

fn fetch_uncached(artist: &str, album: &str) -> Option<Vec<u8>> {
    let body = http_get_with_retry(
        &build_mb_search_url(artist, album),
        &[
            ("Accept", "application/json"),
            ("User-Agent", super::USER_AGENT),
        ],
    )?;
    let mbid = extract_release_mbid(&body, artist, album)?;

    // MusicBrainz allows 1 req/sec: pace before the next call.
    std::thread::sleep(Duration::from_millis(1100));

    let caa_url = build_caa_url(&mbid);

    let cover_art_response = http_get_bytes_capped(
        &caa_url,
        &RequestHeaders::default(),
        5 * 1024 * 1024,
        Duration::from_secs(15),
    )
    .ok()?;

    if cover_art_response.status != 200 {
        return None;
    }

    if cover_art_response.bytes.is_empty() {
        None
    } else {
        Some(cover_art_response.bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_url_strips_quotes() {
        let url = build_mb_search_url("The \"Beatles\"", "Let \"It\" Be");
        assert!(!url.contains('"'));
        assert!(url.contains("artist"));
        assert!(url.contains("release"));
    }

    #[test]
    fn search_url_encodes_spaces() {
        let url = build_mb_search_url("Pink Floyd", "Dark Side");
        assert!(url.contains("%20"));
    }

    #[test]
    fn search_url_empty_inputs() {
        let url = build_mb_search_url("", "");
        assert!(url.starts_with(MB_SEARCH));
    }

    fn release(id: &str, title: &str, artist: &str) -> serde_json::Value {
        serde_json::json!({
            "id": id, "title": title,
            "artist-credit": [{ "name": artist, "artist": { "name": artist } }],
        })
    }

    fn found(releases: &[serde_json::Value]) -> Option<String> {
        let body = serde_json::json!({ "releases": releases }).to_string();
        extract_release_mbid(&body, "Legião Urbana", "Dois")
    }

    #[test]
    fn cover_comes_from_this_album_only() {
        let id = "b84ee12a-09ef-421b-82de-0441a926375b";
        let tribute = release("tribute", "Dois", "Vários");
        let other = release("other", "Dois Mundos", "Legião Urbana");
        assert_eq!(found(&[tribute.clone(), other.clone()]), None);
        let right = release(id, "DOIS", "Legiao Urbana");
        assert_eq!(found(&[tribute, other, right]).as_deref(), Some(id));
    }

    #[test]
    fn extract_mbid_rejects_path_text() {
        let hostile = release("../../release/x?y=1", "Dois", "Legião Urbana");
        assert_eq!(found(&[hostile]), None);
    }

    #[test]
    fn answers_without_a_release_give_none() {
        for body in [
            "not json",
            r#"{"other": "data"}"#,
            r#"{"releases":[{"title":"Dois"}]}"#,
        ] {
            assert_eq!(extract_release_mbid(body, "Legião Urbana", "Dois"), None);
        }
        assert_eq!(found(&[]), None);
    }

    #[test]
    fn caa_url_format() {
        let url = build_caa_url("abc-123");
        assert_eq!(url, "https://coverartarchive.org/release/abc-123/front-250");
    }
}
