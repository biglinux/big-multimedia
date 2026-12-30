//! What ffprobe said of each file, kept in memory and in `metadata_cache.json`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Condvar, LazyLock, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::media::playlist::VideoMeta;

pub(super) const MAX_PROBES: u32 = 4;
pub(super) const MAX_CACHE_ENTRIES: usize = 2000;
const CACHE_EVICT_COUNT: usize = 500;

pub(super) static ACTIVE_PROBES: AtomicU32 = AtomicU32::new(0);
static PROBE_CONDVAR: LazyLock<(Mutex<()>, Condvar)> =
    LazyLock::new(|| (Mutex::new(()), Condvar::new()));

/// `mtime` invalidates the entry when the file changes on disk. A file ffprobe
/// could not read has an entry without streams, kept in memory only.
#[derive(Clone)]
pub(in crate::media) struct CacheEntry {
    pub(in crate::media) meta: VideoMeta,
    pub(in crate::media) mtime: u64,
    /// `glib::real_time` of the last use; the least recently used are evicted.
    used: i64,
}

/// Waits until fewer than `max` run, and counts one more.
pub(in crate::media) fn acquire_slot(counter: &AtomicU32, max: u32) {
    let (lock, cvar) = &*PROBE_CONDVAR;
    let mut guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
    loop {
        // The lock is what every change to the counter holds.
        if counter.load(Ordering::Acquire) < max {
            counter.fetch_add(1, Ordering::AcqRel);
            return;
        }
        guard = cvar.wait(guard).unwrap_or_else(PoisonError::into_inner);
    }
}

/// Under the lock a waiter checks with, so the wake-up cannot fall between
/// its check and its wait; every waiter wakes, as probes and thumbnails
/// share the condvar and one of the other kind would take the only wake-up.
pub(in crate::media) fn release_slot(counter: &AtomicU32) {
    let (lock, cvar) = &*PROBE_CONDVAR;
    let _guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
    counter.fetch_sub(1, Ordering::Release);
    cvar.notify_all();
}

/// Persisted to disk so metadata survives restarts.
pub(super) fn meta_cache() -> &'static Mutex<HashMap<String, CacheEntry>> {
    static CACHE: OnceLock<Mutex<HashMap<String, CacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(load_meta_cache_from_disk()))
}

/// One file's entry as the cache file stores it; a missing field reads as
/// unknown.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct StoredEntry {
    mtime: u64,
    used: i64,
    duration: Option<f64>,
    resolution: Option<String>,
    codec: Option<String>,
    audio_tracks: u32,
    subtitle_tracks: u32,
}

/// Whether ffprobe read the file: its report then has a stream.
pub(super) fn has_streams(meta: &VideoMeta) -> bool {
    meta.codec.is_some()
        || meta.resolution.is_some()
        || meta.audio_tracks > 0
        || meta.subtitle_tracks > 0
}

/// How long new entries gather before the file is written once for all of them.
const SAVE_DELAY: Duration = Duration::from_secs(2);

/// Whether memory holds an entry or a last use the file does not.
pub(super) static UNSAVED: AtomicBool = AtomicBool::new(false);

/// Saves the cache in the background, once for every entry added until then.
pub(super) fn queue_save() {
    static QUEUED: AtomicBool = AtomicBool::new(false);
    UNSAVED.store(true, Ordering::Release);
    if QUEUED.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("metadata-cache".to_owned())
        .spawn(|| {
            std::thread::sleep(SAVE_DELAY);
            // Before the entries are read, so one added later queues its own save.
            QUEUED.store(false, Ordering::Release);
            save_metadata_cache();
        });
    if let Err(error) = spawned {
        QUEUED.store(false, Ordering::Release);
        log::warn!("metadata cache not saved: {error}");
    }
}

/// Write what the cache file does not have yet. Uses alone wait for this call,
/// made when the player closes, as they are not worth a write each.
pub fn save_metadata_cache() {
    if !UNSAVED.swap(false, Ordering::AcqRel) {
        return;
    }
    let Some(path) = meta_cache_path() else {
        return;
    };
    let json = meta_cache_json(&meta_cache().lock().unwrap_or_else(PoisonError::into_inner));
    let saved = json
        .map_err(std::io::Error::from)
        .and_then(|json| big_os_kit::storage::atomic_write(&path, &json));
    if let Err(error) = saved {
        log::warn!("metadata cache not saved: {error}");
    }
}

pub(super) fn meta_cache_json(cache: &HashMap<String, CacheEntry>) -> serde_json::Result<Vec<u8>> {
    let stored: HashMap<&str, StoredEntry> = cache
        .iter()
        .filter(|(_, entry)| has_streams(&entry.meta))
        .map(|(file_path, entry)| {
            let stored = StoredEntry {
                mtime: entry.mtime,
                used: entry.used,
                duration: entry.meta.duration_secs,
                resolution: entry.meta.resolution.clone(),
                codec: entry.meta.codec.clone(),
                audio_tracks: entry.meta.audio_tracks,
                subtitle_tracks: entry.meta.subtitle_tracks,
            };
            (file_path.as_str(), stored)
        })
        .collect();
    serde_json::to_vec(&stored)
}

/// What is known of `path` while its file is unchanged, a failed probe included.
pub(super) fn cached(
    cache: &mut HashMap<String, CacheEntry>,
    path: &str,
    mtime: u64,
) -> Option<VideoMeta> {
    let entry = cache.get_mut(path).filter(|entry| entry.mtime == mtime)?;
    entry.used = glib::real_time();
    Some(entry.meta.clone())
}

pub(super) fn remember(
    cache: &mut HashMap<String, CacheEntry>,
    path: &str,
    mtime: u64,
    meta: VideoMeta,
) {
    if cache.len() >= MAX_CACHE_ENTRIES {
        evict_least_used(cache, CACHE_EVICT_COUNT);
    }
    cache.insert(
        path.to_string(),
        CacheEntry {
            meta,
            mtime,
            used: glib::real_time(),
        },
    );
}

/// Evicts the `count` least recently used entries.
fn evict_least_used(cache: &mut HashMap<String, CacheEntry>, count: usize) {
    if cache.len() <= count {
        cache.clear();
        return;
    }

    // O(n) partition instead of O(n log n) full sort.
    let mut entries: Vec<(String, i64)> = cache.iter().map(|(k, v)| (k.clone(), v.used)).collect();
    entries.select_nth_unstable_by_key(count, |&(_, used)| used);
    for (key, _) in entries.into_iter().take(count) {
        cache.remove(&key);
    }
}

/// `None` without a private cache directory: the cache then lives in memory only.
fn meta_cache_path() -> Option<PathBuf> {
    Some(
        big_os_kit::settings::cache_home_checked()?
            .join(big_media_data::config::video::CONFIG_DIR)
            .join("metadata_cache.json"),
    )
}

/// Far above what `MAX_CACHE_ENTRIES` entries take.
const MAX_CACHE_FILE_BYTES: u64 = 16 * 1024 * 1024;

fn load_meta_cache_from_disk() -> HashMap<String, CacheEntry> {
    let Some(bytes) = meta_cache_path()
        .and_then(|path| {
            big_os_kit::file_io::read_bounded_if_exists(&path, MAX_CACHE_FILE_BYTES).ok()
        })
        .flatten()
    else {
        return HashMap::new();
    };
    parse_meta_cache(&bytes)
}

pub(super) fn parse_meta_cache(bytes: &[u8]) -> HashMap<String, CacheEntry> {
    let Ok(root) = serde_json::from_slice::<HashMap<String, serde_json::Value>>(bytes) else {
        return HashMap::new();
    };

    // An entry that does not read is dropped alone; the rest stay cached.
    let mut map = HashMap::with_capacity(root.len());
    for (file_path, value) in root {
        let Ok(stored) = serde_json::from_value::<StoredEntry>(value) else {
            continue;
        };
        let entry = CacheEntry {
            meta: VideoMeta {
                duration_secs: stored.duration,
                resolution: stored.resolution,
                codec: stored.codec,
                audio_tracks: stored.audio_tracks,
                subtitle_tracks: stored.subtitle_tracks,
            },
            mtime: stored.mtime,
            used: stored.used,
        };
        // Older versions also stored the files ffprobe failed on.
        if has_streams(&entry.meta) {
            map.insert(file_path, entry);
        }
    }
    map
}
