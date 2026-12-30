//! Folders of files made or fetched again when missing: kept by last use, and
//! cut to a size.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};

/// How far a file's time may lag behind its last use, so that a file read
/// often is not written each time.
const USE_RESOLUTION: Duration = Duration::from_hours(24);

/// Whether `path` is a cached file; one that is counts as used now. The
/// modification time holds the use, as many systems mount without access times.
#[must_use]
pub fn mark_used(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    let now = SystemTime::now();
    let old = metadata.modified().is_ok_and(|used| {
        now.duration_since(used)
            .is_ok_and(|age| age > USE_RESOLUTION)
    });
    if old
        && let Err(error) = std::fs::File::options()
            .append(true)
            .open(path)
            .and_then(|file| file.set_modified(now))
    {
        log::debug!("cached file not marked as used: {error}");
    }
    metadata.is_file()
}

/// Delete the files of `folder` used longest ago until the rest fit
/// `max_bytes`, on the first call of this process for `folder`. Blocking.
pub fn trim_once(folder: &Path, max_bytes: u64) {
    static TRIMMED: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);
    let first = TRIMMED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_default()
        .insert(folder.to_path_buf());
    if first {
        trim(folder, max_bytes);
    }
}

fn trim(folder: &Path, max_bytes: u64) {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                log::warn!("cache not cut to its size: {error}");
            }
            return;
        }
    };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let metadata = entry.metadata().ok().filter(std::fs::Metadata::is_file)?;
            Some((metadata.modified().ok()?, metadata.len(), entry.path()))
        })
        .collect();
    files.sort_unstable_by(|a, b| b.cmp(a));
    let mut kept = 0_u64;
    for (_, size, path) in files {
        kept = kept.saturating_add(size);
        if kept > max_bytes
            && let Err(error) = std::fs::remove_file(&path)
        {
            log::debug!("cached file not removed: {error}");
        }
    }
}

#[cfg(all(test, not(miri)))]
mod tests {
    use super::*;

    #[test]
    fn files_used_longest_ago_go_first() {
        let folder = tempfile::tempdir().unwrap();
        let old = SystemTime::now() - Duration::from_hours(24 * 30);
        for (name, days) in [("a", 0), ("b", 2), ("c", 1)] {
            let path = folder.path().join(name);
            std::fs::write(&path, [0; 10]).unwrap();
            let file = std::fs::File::options().append(true).open(&path).unwrap();
            file.set_modified(old + Duration::from_hours(24 * days))
                .unwrap();
        }
        assert!(mark_used(&folder.path().join("a")));
        assert!(!mark_used(&folder.path().join("missing")));
        trim(folder.path(), 25);
        let left = |name: &str| folder.path().join(name).exists();
        assert!(left("a") && left("b") && !left("c"));
    }
}
