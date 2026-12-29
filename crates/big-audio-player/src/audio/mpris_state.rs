//! What the desktop's media controls are told about playback.
//!
//! The shell changes the state on the main thread; the D-Bus thread reads only
//! the snapshot published from it.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use big_media_app::mpris::{PlaybackStatus, PlayerState};

pub(crate) struct MprisState {
    pub(crate) snapshot: Arc<Mutex<PlayerState>>,
    pub(crate) status: PlaybackStatus,
    pub(crate) track_id: Option<String>,
    sequence: u64,
    pub(crate) rate: f64,
    pub(crate) seekable: bool,
    /// Current position (seconds).
    pub(crate) position: f64,
    /// Track duration (seconds).
    pub(crate) duration: f64,
    /// Volume percent.
    pub(crate) volume: f64,
    /// `file://` URL of cached art (this player uses local cache URIs).
    pub(crate) art_url: String,
}

impl Default for MprisState {
    fn default() -> Self {
        Self {
            snapshot: Arc::default(),
            status: PlaybackStatus::Stopped,
            track_id: None,
            sequence: 1,
            rate: 1.0,
            seekable: false,
            position: 0.0,
            duration: 0.0,
            volume: 100.0,
            art_url: String::new(),
        }
    }
}

impl MprisState {
    pub(crate) fn selected(&mut self) {
        let id = self.sequence;
        self.sequence += 1;
        self.track_id = Some(format!("/br/com/biglinux/AudioPlayer/Track/{id}"));
    }
    /// Take the position into the snapshot, where the desktop reads it.
    pub(crate) fn move_snapshot(&self) {
        self.snapshot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .position_secs = self.position;
    }
    pub(crate) fn invalidate(&mut self) {
        self.track_id = None;
        self.seekable = false;
    }
}

/// Write the art bytes to the app cache and return their `file://` URL, or
/// `None` without a cache folder of the person's own. Blocks on the disk.
pub(crate) fn save_mpris_art(data: &[u8]) -> Option<String> {
    let cache_dir = big_os_kit::settings::cache_home_checked()?
        .join(big_media_data::config::audio::CONFIG_DIR)
        .join("mpris-art-cache");
    write_cached_art(&cache_dir, data)
}

/// Adds `data` to the art cache at `cache_dir`, first evicting the oldest
/// entries past 32 or 64 MiB. Pictures over 16 MiB are refused.
fn write_cached_art(cache_dir: &std::path::Path, data: &[u8]) -> Option<String> {
    use gtk::gio::prelude::FileExt;
    const LIMIT: usize = 16 * 1024 * 1024;
    if data.is_empty() || data.len() > LIMIT {
        return None;
    }
    std::fs::create_dir_all(cache_dir).ok()?;
    // Cooperative workers/processes share one short nonblocking cache lock.
    // This directory contains cache entries only, never original artwork.
    let _lock =
        big_os_kit::storage::BigStorageFileLock::try_acquire(&cache_dir.join("index")).ok()?;
    let mut entries = Vec::new();
    // Bound the scan, but well above the 32 entries eviction keeps: the lock
    // file and leftovers from interrupted writes also live here, and they must
    // not disable artwork once they pile up. Foreign names are skipped.
    for entry in std::fs::read_dir(cache_dir).ok()?.take(1024) {
        let Ok(entry) = entry else {
            continue;
        };
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with("mpris-art-")
            && big_media_engines::media_files::extension(name).is_some_and(|ext| ext == "jpg")
            && entry.file_type().ok()?.is_file()
        {
            let metadata = entry.metadata().ok()?;
            entries.push((metadata.modified().ok()?, metadata.len(), entry.path()));
        }
    }
    entries.sort_by_key(|entry| entry.0);
    let mut bytes = entries
        .iter()
        .try_fold(0_u64, |sum, entry| sum.checked_add(entry.1))?;
    let mut count = entries.len();
    for (_, size, path) in &entries {
        if count < 32 && bytes.saturating_add(data.len() as u64) <= 64 * 1024 * 1024 {
            break;
        }
        std::fs::remove_file(path).ok()?;
        count -= 1;
        bytes = bytes.saturating_sub(*size);
    }
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nonce = NEXT.fetch_add(1, Ordering::Relaxed);
    let art_path = cache_dir.join(format!(
        "mpris-art-{}-{}-{nonce}.jpg",
        std::process::id(),
        gtk::glib::real_time()
    ));
    // A cache: atomic so a reader never sees half a picture, never synced.
    big_os_kit::storage::atomic_write(&art_path, data).ok()?;
    Some(gtk::gio::File::for_path(&art_path).uri().to_string())
}

#[cfg(test)]
mod identity_tests {
    use super::*;
    #[test]
    fn each_load_gets_own_track_id() {
        let mut state = MprisState::default();
        state.selected();
        let first = state.track_id.clone();
        state.selected();
        assert_ne!(state.track_id, first);
        state.invalidate();
        assert_eq!(state.track_id, None);
    }

    /// The cache keeps the 32 newest pictures, leaves foreign files alone and
    /// refuses empty or oversized pictures.
    #[test]
    fn art_cache_keeps_newest_entries() {
        let dir = tempfile::tempdir().unwrap();
        let path_of = |uri: String| {
            use gtk::gio::prelude::FileExt;
            gtk::gio::File::for_uri(&uri).path().unwrap()
        };
        let foreign = dir.path().join("mpris-art-notes.txt");
        std::fs::write(&foreign, b"keep").unwrap();
        let first = path_of(write_cached_art(dir.path(), b"art").unwrap());
        let mut last = first.clone();
        for _ in 0..32 {
            last = path_of(write_cached_art(dir.path(), b"art").unwrap());
        }
        let pictures = std::fs::read_dir(dir.path())
            .unwrap()
            .filter(|entry| {
                let name = entry.as_ref().unwrap().file_name();
                name.to_string_lossy().starts_with("mpris-art-")
            })
            .count();
        assert_eq!(pictures, 33);
        assert!(!first.exists() && last.exists() && foreign.exists());
        assert!(write_cached_art(dir.path(), b"").is_none());
        assert!(write_cached_art(dir.path(), &vec![0; 16 * 1024 * 1024 + 1]).is_none());
        assert!(write_cached_art(dir.path(), &vec![0; 16 * 1024 * 1024]).is_some());
    }
}
