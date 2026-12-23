//! Radio favicon cache (memory + disk), explore-results cache, and
//! initials-texture generator for stations without icons.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

#[cfg(test)]
use big_media_components::initials_avatar::{extract_initials, hsl_to_rgb};
use big_media_components::media::images::is_known_image;
use big_media_data::disk_cache;
// Only the radio panel's explore cache needs the radio data types. `media_list`
// (which the video player mounts) uses the texture cache above and nothing else,
// so gating here keeps `big-media-data/radio` out of the video build.
#[cfg(feature = "audio-panels")]
use big_media_data::radio::RadioExploreEntry;
use big_os_kit::http_client::{RequestHeaders, http_get_bytes_capped};
use gtk::gdk;
#[cfg(feature = "audio-panels")]
use log::warn;

const MAX_FAVICON_BYTES: u64 = 256 * 1024;

/// Per-app subdir (under the XDG cache dir) holding the radio favicon and
/// explore caches. Set once by the host app so caches don't collide between
/// apps; defaults to this crate's name when unset.
static CACHE_NAMESPACE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Set the on-disk cache namespace (the per-app cache subdir). Call once at
/// startup, before the radio panel runs. No-op if already set. Keeping this
/// caller-supplied is what keeps the cache generic: any media app provides its
/// own id instead of a hardcoded application name.
pub fn set_cache_namespace(name: impl Into<String>) {
    let _ = CACHE_NAMESPACE.set(name.into());
}

fn cache_namespace() -> &'static str {
    CACHE_NAMESPACE
        .get()
        .map_or(env!("CARGO_PKG_NAME"), String::as_str)
}

/// Bounded favicon-texture cache. `lru::LruCache` has no `Default`, so this
/// newtype provides one (cap 100, evicts the least-recently-used on overflow).
pub struct FaviconLruCache(pub lru::LruCache<String, gdk::Texture>);

impl Default for FaviconLruCache {
    fn default() -> Self {
        Self(lru::LruCache::new(
            std::num::NonZeroUsize::new(100).expect("100 is non-zero"),
        ))
    }
}

/// Returns `None` when the XDG cache dir is unavailable. Refusing to
/// fall back to `/tmp` closes the symlink-attack vector on a world-writable
/// directory.
fn favicon_cache_dir() -> Option<std::path::PathBuf> {
    Some(
        big_os_kit::settings::cache_home_checked()?
            .join(cache_namespace())
            .join("favicons"),
    )
}

fn favicon_cache_key(url: &str) -> String {
    format!("{:016x}", big_os_kit::stable_hash::hash(&[url.as_bytes()]))
}

/// Most bytes of pictures a cache folder keeps from one run to the next.
const MAX_CACHE_BYTES: u64 = 32 * 1024 * 1024;

/// How long an address that gave no picture is left alone: its row may be shown
/// again at every scroll, and a dead server takes the whole timeout.
const RETRY_AFTER: Duration = Duration::from_mins(10);

/// How long an address that could not be reached is left alone: the computer
/// itself may have been offline.
const RETRY_UNREACHED_AFTER: Duration = Duration::from_secs(30);

/// The picture at `url`: from `cache_file`, else fetched with `headers` and kept
/// there. `None` for an answer over `max_bytes` or that is no image, and without
/// asking again for a while. Blocking.
pub fn cached_image(
    url: &str,
    cache_file: Option<&Path>,
    headers: &RequestHeaders<'_>,
    max_bytes: u64,
) -> Option<Vec<u8>> {
    static REFUSED: Mutex<BTreeMap<String, Instant>> = Mutex::new(BTreeMap::new());
    let refused = || REFUSED.lock().unwrap_or_else(PoisonError::into_inner);

    if let Some(path) = cache_file
        && disk_cache::mark_used(path)
        && let Ok(bytes) = std::fs::read(path)
    {
        if is_known_image(&bytes) {
            return Some(bytes);
        }
        if let Err(error) = std::fs::remove_file(path) {
            log::debug!("cached file that is no picture not removed: {error}");
        }
    }
    if refused()
        .get(url)
        .is_some_and(|until| Instant::now() < *until)
    {
        return None;
    }
    let timeout = Duration::from_secs(15);
    let bytes = match http_get_bytes_capped(url, headers, max_bytes, timeout) {
        Ok(response) if response.status == 200 && is_known_image(&response.bytes) => response.bytes,
        // The address stays out of the log: it may carry a login.
        answer => {
            let wait = if answer.is_ok() {
                RETRY_AFTER
            } else {
                RETRY_UNREACHED_AFTER
            };
            log::debug!(
                "picture not fetched: {:?}",
                answer.map(|answer| answer.status)
            );
            refused().insert(url.to_owned(), Instant::now() + wait);
            return None;
        }
    };
    if let Some(path) = cache_file {
        if let Some(folder) = path.parent() {
            disk_cache::trim_once(folder, MAX_CACHE_BYTES);
        }
        if let Err(error) = big_os_kit::storage::atomic_write(path, &bytes) {
            log::debug!("picture not kept: {error}");
        }
    }
    Some(bytes)
}

/// [`cached_image`] of a station's icon. Many Radio Browser entries have none,
/// or a broken link.
pub fn fetch_favicon_bytes(url: &str) -> Option<Vec<u8>> {
    if !big_media_engines::url::is_http_url(url) {
        return None;
    }
    let cache_file = favicon_cache_dir().map(|folder| folder.join(favicon_cache_key(url)));
    cached_image(
        url,
        cache_file.as_deref(),
        &RequestHeaders::default(),
        MAX_FAVICON_BYTES,
    )
}

#[cfg(feature = "audio-panels")]
fn explore_cache_path() -> Option<std::path::PathBuf> {
    Some(
        big_os_kit::settings::cache_home_checked()?
            .join(cache_namespace())
            .join("radio_explore.json"),
    )
}

/// Persist the popular/explore station list to the XDG cache as JSON.
/// No-ops (with a warning) if no cache dir is available.
#[cfg(feature = "audio-panels")]
pub fn save_explore_cache(results: &[RadioExploreEntry]) {
    let Some(path) = explore_cache_path() else {
        warn!("[radio] explore cache: no XDG cache dir; skipping save");
        return;
    };
    let saved = serde_json::to_vec(results)
        .map_err(std::io::Error::from)
        // atomic_write creates the directory; a torn file would read as empty.
        .and_then(|json| big_os_kit::storage::atomic_write(&path, &json));
    if let Err(error) = saved {
        warn!("[radio] explore cache write fail: {error}");
    }
}

/// Load the cached popular/explore station list, or an empty vec when the
/// cache is missing or unreadable.
#[cfg(feature = "audio-panels")]
pub fn load_explore_cache() -> Vec<RadioExploreEntry> {
    let Some(path) = explore_cache_path() else {
        return Vec::new();
    };
    let Ok(explore_cache_json) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    serde_json::from_str(&explore_cache_json).unwrap_or_else(|error| {
        warn!("[radio] explore cache JSON parse fail: {error}");
        Vec::new()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initials_two_words() {
        assert_eq!(extract_initials("Big Radio"), "BR");
    }

    #[test]
    fn initials_single_word() {
        assert_eq!(extract_initials("Jazz"), "J");
    }

    #[test]
    fn initials_empty_name() {
        assert_eq!(extract_initials(""), "R");
    }

    #[test]
    fn initials_three_words_takes_first_two() {
        assert_eq!(extract_initials("Classic Rock FM"), "CR");
    }

    #[test]
    fn hsl_red() {
        let (r, g, b) = hsl_to_rgb(0.0, 1.0, 0.5);
        assert!((r - 1.0).abs() < 0.01);
        assert!(g.abs() < 0.01);
        assert!(b.abs() < 0.01);
    }

    #[test]
    fn hsl_grey() {
        let (r, g, b) = hsl_to_rgb(0.0, 0.0, 0.5);
        assert!((r - 0.5).abs() < 0.01);
        assert!((g - 0.5).abs() < 0.01);
        assert!((b - 0.5).abs() < 0.01);
    }

    #[test]
    fn cache_key_is_hex() {
        let key = favicon_cache_key("https://example.com/icon.png");
        assert_eq!(key.len(), 16);
        assert!(key.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn cache_key_deterministic() {
        let k1 = favicon_cache_key("https://radio.example.com");
        let k2 = favicon_cache_key("https://radio.example.com");
        assert_eq!(k1, k2);
    }

    #[test]
    fn cache_key_different_urls_differ() {
        let k1 = favicon_cache_key("https://a.example.com");
        let k2 = favicon_cache_key("https://b.example.com");
        assert_ne!(k1, k2);
    }

    /// The file as every version wrote it: an array of five texts a station.
    #[cfg(feature = "audio-panels")]
    const EXPLORE_CACHE_JSON: &str = concat!(
        r#"[["Station A","https://a.com","US","pop,rock","https://favicon.a.com/icon.png"],"#,
        r#"["Station B","https://b.com","BR","jazz",""]]"#,
    );

    #[cfg(feature = "audio-panels")]
    #[test]
    fn explore_cache_keeps_its_format() {
        let entries: Vec<RadioExploreEntry> = vec![
            (
                "Station A".into(),
                "https://a.com".into(),
                "US".into(),
                "pop,rock".into(),
                "https://favicon.a.com/icon.png".into(),
            ),
            (
                "Station B".into(),
                "https://b.com".into(),
                "BR".into(),
                "jazz".into(),
                String::new(),
            ),
        ];

        assert_eq!(serde_json::to_string(&entries).unwrap(), EXPLORE_CACHE_JSON);
        let restored: Vec<RadioExploreEntry> = serde_json::from_str(EXPLORE_CACHE_JSON).unwrap();
        assert_eq!(restored, entries);
    }

    /// Serves an error page with status 200 to one request; a second one would
    /// find nobody listening and prove nothing, so the server counts them.
    #[test]
    fn page_in_place_of_picture_is_not_kept() {
        use std::io::{Read as _, Write as _};
        let folder = tempfile::tempdir().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/logo.png", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0; 2048]).unwrap();
            let page = "<html>gone</html>";
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
                page.len()
            )
            .unwrap();
            drop(stream);
            listener.set_nonblocking(true).unwrap();
            listener
        });
        let file = folder.path().join("logo.png");
        let fetch = || cached_image(&url, Some(&file), &RequestHeaders::default(), 1024);
        assert!(fetch().is_none());
        let listener = server.join().unwrap();
        assert!(!file.exists());
        assert!(fetch().is_none());
        assert!(listener.accept().is_err(), "asked again");

        std::fs::write(&file, b"\x89PNG\r\n\x1a\n").unwrap();
        assert!(fetch().is_some());
    }

    #[test]
    fn fetch_favicon_rejects_null_url() {
        assert!(fetch_favicon_bytes("null").is_none());
    }

    #[test]
    fn fetch_favicon_rejects_empty_url() {
        assert!(fetch_favicon_bytes("").is_none());
    }

    #[test]
    fn fetch_favicon_rejects_non_http() {
        assert!(fetch_favicon_bytes("ftp://example.com/icon.png").is_none());
        assert!(fetch_favicon_bytes("data:image/png;base64,abc").is_none());
    }

    #[test]
    fn initials_unicode_chars() {
        assert_eq!(extract_initials("Rádio Brasil"), "RB");
    }

    #[test]
    fn initials_numbers_prefix() {
        assert_eq!(extract_initials("101.5 FM"), "1F");
    }

    #[test]
    fn initials_whitespace_only() {
        assert_eq!(extract_initials("   "), " ");
    }

    #[test]
    fn initials_very_long_name() {
        assert_eq!(extract_initials("A Very Long Station Name Indeed"), "AV");
    }

    #[test]
    fn hsl_blue() {
        let (r, g, b) = hsl_to_rgb(240.0, 1.0, 0.5);
        assert!(r.abs() < 0.01);
        assert!(g.abs() < 0.01);
        assert!((b - 1.0).abs() < 0.01);
    }

    #[test]
    fn hsl_green() {
        let (r, g, b) = hsl_to_rgb(120.0, 1.0, 0.5);
        assert!(r.abs() < 0.01);
        assert!((g - 1.0).abs() < 0.01);
        assert!(b.abs() < 0.01);
    }

    #[test]
    fn hsl_black() {
        let (r, g, b) = hsl_to_rgb(0.0, 0.0, 0.0);
        assert!(r.abs() < 0.01);
        assert!(g.abs() < 0.01);
        assert!(b.abs() < 0.01);
    }

    #[test]
    fn hsl_white() {
        let (r, g, b) = hsl_to_rgb(0.0, 0.0, 1.0);
        assert!((r - 1.0).abs() < 0.01);
        assert!((g - 1.0).abs() < 0.01);
        assert!((b - 1.0).abs() < 0.01);
    }

    #[test]
    fn cache_key_url_with_query_params() {
        let k1 = favicon_cache_key("https://example.com/icon.png?v=1");
        let k2 = favicon_cache_key("https://example.com/icon.png?v=2");
        assert_ne!(k1, k2);
        assert_eq!(k1.len(), 16);
    }
}
