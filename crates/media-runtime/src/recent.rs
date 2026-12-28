//! App-local recent-file store configuration.

use big_media_app::recent_files::RecentEntry;
pub use big_media_app::recent_files::display_name;

const MAX_ENTRIES: usize = 50;

/// `None` without a state directory: no recent files are kept.
fn store() -> Option<big_media_app::recent_files::RecentStore> {
    let dir = big_os_kit::settings::state_home_checked()?.join(crate::config::runtime::CONFIG_DIR);
    Some(big_media_app::recent_files::RecentStore::new(
        dir,
        MAX_ENTRIES,
    ))
}

/// `kind`: `"audio"` or `"video"`.
pub fn load_recent_for(kind: &str) -> Vec<RecentEntry> {
    store().map_or_else(Vec::new, |store| store.load(kind))
}

/// Forget every recent file of `kind`; without a state directory none was kept.
///
/// # Errors
///
/// The history is busy or cannot be written.
pub fn clear_recent_for(kind: &str) -> Result<(), String> {
    store().map_or(Ok(()), |store| store.clear(kind))
}

/// Take `path` off the recent files of `kind`.
///
/// # Errors
///
/// The history is busy or cannot be written.
pub fn remove_recent_for(kind: &str, path: &str) -> Result<(), String> {
    store().map_or(Ok(()), |store| store.remove(path, kind))
}

/// Record `path` as just opened, on a worker thread (file lock + atomic write).
pub fn add_recent_async(kind: &'static str, path: String) {
    let Some(store) = store() else {
        return;
    };
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    crate::settings::saving::acknowledged_task(
        false,
        move || {
            store
                .add(&path, kind, timestamp)
                .map_err(std::io::Error::other)
        },
        |result| {
            if let Err(err) = result {
                log::warn!("recent: could not record opened file: {err}");
            }
        },
    );
}
