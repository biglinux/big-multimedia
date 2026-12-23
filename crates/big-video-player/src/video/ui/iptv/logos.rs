//! Channel logos (`tvg-logo="..."`): pictures on the provider's servers, kept in
//! `~/.cache/big-video-player/iptv-logos/` under a hash of their address.

use std::fs;
use std::path::PathBuf;

use crate::config;
use big_os_kit::http_client::RequestHeaders;
use big_player_ui::favicon_cache::cached_image;

/// Largest logo fetched.
const MAX_LOGO_BYTES: u64 = 1024 * 1024;

/// Logo cache directory, created on demand. `None` without an XDG cache
/// directory.
#[must_use]
pub(super) fn cache_dir() -> Option<PathBuf> {
    let dir = big_os_kit::settings::cache_home_checked()?
        .join(config::video::CONFIG_DIR)
        .join("iptv-logos");
    let _ = fs::create_dir_all(&dir);
    Some(dir)
}

#[must_use]
fn cache_file_for_url(url: &str) -> Option<PathBuf> {
    Some(cache_file_for_url_in_dir(cache_dir()?, url))
}

fn cache_file_for_url_in_dir(cache_dir: PathBuf, url: &str) -> PathBuf {
    let hash = big_os_kit::stable_hash::hash(&[url.as_bytes()]);
    let ext = extension_from_url(url).unwrap_or("img");
    cache_dir.join(format!("{hash:016x}.{ext}"))
}

/// Pick a known image extension from the URL path, ignoring the query string.
fn extension_from_url(url: &str) -> Option<&'static str> {
    let clean = url.split('?').next().unwrap_or(url);
    let ext = big_media_components::media::files::extension(clean)?;
    match ext.as_str() {
        "png" => Some("png"),
        "jpg" | "jpeg" => Some("jpg"),
        "webp" => Some("webp"),
        "gif" => Some("gif"),
        _ => None,
    }
}

/// The channel logo at `url`, from the cache or fetched. Blocking:
/// `MediaListView` calls it on a worker, for visible rows only.
#[must_use]
pub(super) fn fetch_bytes(url: &str, user_agent: &str, referer: &str) -> Option<Vec<u8>> {
    if url.is_empty() {
        return None;
    }
    let headers = RequestHeaders {
        user_agent,
        referer,
    };
    cached_image(
        url,
        cache_file_for_url(url).as_deref(),
        &headers,
        MAX_LOGO_BYTES,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_detected() {
        assert_eq!(extension_from_url("http://a/b.png"), Some("png"));
        assert_eq!(extension_from_url("http://a/b.jpg?size=64"), Some("jpg"));
        assert_eq!(extension_from_url("http://a/b"), None);
    }

    #[test]
    fn cache_filename_stable() {
        let cache_dir = PathBuf::from("/tmp/big-video-player-test-cache");
        let p1 = cache_file_for_url_in_dir(cache_dir.clone(), "http://example.com/logo.png");
        let p2 = cache_file_for_url_in_dir(cache_dir, "http://example.com/logo.png");
        assert_eq!(p1, p2);
    }

    #[test]
    fn cache_filename_differs_per_url() {
        let cache_dir = PathBuf::from("/tmp/big-video-player-test-cache");
        let p1 = cache_file_for_url_in_dir(cache_dir.clone(), "http://example.com/a.png");
        let p2 = cache_file_for_url_in_dir(cache_dir, "http://example.com/b.png");
        assert_ne!(p1, p2);
    }

    #[test]
    fn fetch_bytes_returns_none_for_empty() {
        assert!(fetch_bytes("", "ua", "ref").is_none());
    }
}
