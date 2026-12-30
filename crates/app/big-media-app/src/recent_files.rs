// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! Recent-file JSONL store shared by desktop apps.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::json;

/// Single entry inside a recent collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentEntry {
    /// File path (UTF-8 with lossy conversion).
    pub path: String,
    /// Last-access time as a Unix timestamp.
    pub timestamp: u64,
}

/// Recent-file histories kept as one JSONL file per kind under `state_dir`.
#[derive(Debug, Clone)]
pub struct RecentStore {
    state_dir: PathBuf,
    max_entries: usize,
}

impl RecentStore {
    /// Store keeping at most `max_entries` (1 to 10 000) entries per kind.
    #[must_use]
    pub fn new(state_dir: impl Into<PathBuf>, max_entries: usize) -> Self {
        Self {
            state_dir: state_dir.into(),
            max_entries: max_entries.clamp(1, 10_000),
        }
    }

    /// History file for `kind`; the empty kind maps to `recent.jsonl`.
    fn path_for_kind(&self, kind: &str) -> PathBuf {
        let filename = if kind.is_empty() {
            "recent.jsonl".to_string()
        } else {
            format!("recent-{kind}.jsonl")
        };
        self.state_dir.join(filename)
    }

    /// The entries of `kind`, newest first; none when its history cannot be
    /// read. Reads the disk: call it on a worker.
    #[must_use]
    pub fn load(&self, kind: &str) -> Vec<RecentEntry> {
        self.try_load(kind).unwrap_or_default()
    }

    /// [`Self::load`], or why the history could not be read.
    fn try_load(&self, kind: &str) -> Result<Vec<RecentEntry>, String> {
        self.parse(&self.read(kind)?)
    }

    /// The history of `kind` as it is on disk, empty without one.
    fn read(&self, kind: &str) -> Result<Vec<u8>, String> {
        self.validate(kind)?;
        big_os_kit::file_io::read_bounded_if_exists(&self.path_for_kind(kind), 1024 * 1024)
            .map(Option::unwrap_or_default)
            .map_err(|_| "Could not read recent history".into())
    }

    fn parse(&self, bytes: &[u8]) -> Result<Vec<RecentEntry>, String> {
        let text = std::str::from_utf8(bytes).map_err(|_| "Recent history is not UTF-8")?;
        let mut entries = Vec::new();
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            entries.push(parse_recent_line(line).ok_or("Invalid recent history")?);
            if entries.len() > 10_000 {
                return Err("Recent history is too large".into());
            }
        }
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.timestamp));
        entries.truncate(self.max_entries);
        Ok(entries)
    }

    fn validate(&self, kind: &str) -> Result<(), String> {
        if !self.state_dir.is_absolute()
            || kind.len() > 64
            || !kind
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err("Invalid recent-history location".into());
        }
        Ok(())
    }

    /// Move `file_path` to the top of the `kind` history, dropping the oldest
    /// entries past the limit. Only existing local files are recorded: streams,
    /// disc URIs and vanished paths do not canonicalize and are skipped. A
    /// damaged history is kept under another name and a new one begins.
    ///
    /// # Errors
    ///
    /// `kind` is not a plain name, the folder cannot be created, the history
    /// is busy or cannot be read, or the save fails.
    pub fn add(&self, file_path: &str, kind: &str, timestamp: u64) -> Result<(), String> {
        self.validate(kind)?;
        let Ok(canonical) = fs::canonicalize(big_media_engines::url::media_path(file_path)) else {
            return Ok(());
        };
        let canonical = big_media_engines::url::path_text(&canonical).into_owned();
        fs::create_dir_all(&self.state_dir).map_err(|_| "Could not create recent directory")?;
        let path = self.path_for_kind(kind);
        let _lock = big_os_kit::storage::BigStorageFileLock::try_acquire(&path)
            .map_err(|_| "Recent history busy")?;
        let mut entries = match self.parse(&self.read(kind)?) {
            Ok(entries) => entries,
            Err(error) => {
                log::warn!("{} is set aside: {error}", path.display());
                big_os_kit::file_io::rename(&path, set_aside(&path))
                    .map_err(|_| "Could not set the damaged recent history aside")?;
                Vec::new()
            }
        };
        entries.retain(|entry| entry.path != canonical);
        entries.insert(
            0,
            RecentEntry {
                path: canonical,
                timestamp,
            },
        );
        entries.truncate(self.max_entries);
        save(&path, &entries)
    }

    /// Take `file_path`, as [`Self::load`] gives it, off the `kind` history.
    ///
    /// # Errors
    ///
    /// `kind` is not a plain name, the history is busy or cannot be read, or
    /// the save fails.
    pub fn remove(&self, file_path: &str, kind: &str) -> Result<(), String> {
        self.validate(kind)?;
        let path = self.path_for_kind(kind);
        let _lock = big_os_kit::storage::BigStorageFileLock::try_acquire(&path)
            .map_err(|_| "Recent history busy")?;
        let mut entries = self.try_load(kind)?;
        entries.retain(|entry| entry.path != file_path);
        save(&path, &entries)
    }

    /// Empty the `kind` history, and delete the damaged one set aside.
    ///
    /// # Errors
    ///
    /// `kind` is not a plain name, the folder cannot be created, the history is
    /// busy, the damaged one cannot be deleted, or the save fails.
    pub fn clear(&self, kind: &str) -> Result<(), String> {
        self.validate(kind)?;
        fs::create_dir_all(&self.state_dir).map_err(|_| "Could not create recent directory")?;
        let path = self.path_for_kind(kind);
        let _lock = big_os_kit::storage::BigStorageFileLock::try_acquire(&path)
            .map_err(|_| "Recent history busy")?;
        match fs::remove_file(set_aside(&path)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err("Could not delete the damaged recent history".into());
            }
            _ => {}
        }
        big_os_kit::storage::atomic_write_private(&path, b"")
            .map_err(|_| "Recent history clear failed".into())
    }
}

/// Where the damaged history at `path` is kept.
fn set_aside(path: &Path) -> PathBuf {
    path.with_extension("invalid.jsonl")
}

fn save(path: &Path, entries: &[RecentEntry]) -> Result<(), String> {
    let content = entries
        .iter()
        .map(|entry| json!({"path": entry.path, "ts": entry.timestamp}).to_string())
        .collect::<Vec<_>>()
        .join("\n");
    if content.len() > 1024 * 1024 {
        return Err("Recent history exceeds limit".into());
    }
    big_os_kit::storage::atomic_write_private(path, content.as_bytes())
        .map_err(|_| "Recent history save failed".into())
}

fn parse_recent_line(line: &str) -> Option<RecentEntry> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    Some(RecentEntry {
        path: value.get("path")?.as_str()?.to_string(),
        timestamp: value.get("ts")?.as_u64()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_state_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("big-media-app-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn add_keeps_unique_files_newest_first() {
        let state_directory = temp_state_dir("recent-add");
        let store = RecentStore::new(&state_directory, 2);
        let a = state_directory.join("a.mkv");
        let b = state_directory.join("b.mkv");
        let c = state_directory.join("c.mkv");
        for file in [&a, &b, &c] {
            fs::write(file, b"").unwrap();
        }
        let name = |p: &PathBuf| p.to_str().unwrap().to_owned();

        store.add(&name(&a), "video", 1).unwrap();
        store.add(&name(&b), "video", 2).unwrap();
        store.add(&name(&a), "video", 3).unwrap();
        store.add("https://example.com/stream", "video", 4).unwrap();
        store
            .add(&name(&state_directory.join("gone.mkv")), "video", 5)
            .unwrap();
        let paths: Vec<_> = store.load("video").into_iter().map(|e| e.path).collect();
        assert_eq!(paths, [name(&a), name(&b)]);

        store.add(&name(&c), "video", 6).unwrap();
        let paths: Vec<_> = store.load("video").into_iter().map(|e| e.path).collect();
        assert_eq!(paths, [name(&c), name(&a)]);
        assert!(store.load("audio").is_empty());

        let _ = fs::remove_dir_all(state_directory);
    }

    #[test]
    fn damaged_history_set_aside() {
        let state_directory = temp_state_dir("recent-damaged");
        let store = RecentStore::new(&state_directory, 5);
        let file = state_directory.join("new.mkv");
        fs::write(&file, b"").unwrap();
        fs::write(store.path_for_kind("video"), "damaged").unwrap();
        store.add(file.to_str().unwrap(), "video", 1).unwrap();
        assert_eq!(store.load("video").len(), 1);
        let aside = state_directory.join("recent-video.invalid.jsonl");
        assert_eq!(fs::read(&aside).unwrap(), b"damaged");
        store.clear("video").unwrap();
        assert!(!aside.exists(), "it names files the person opened");

        let _ = fs::remove_dir_all(state_directory);
    }

    #[test]
    fn removed_file_leaves_others() {
        let state_directory = temp_state_dir("recent-remove");
        let store = RecentStore::new(&state_directory, 5);
        let history = r#"{"path":"/v/gone.mkv","ts":2}
{"path":"/v/kept.mkv","ts":1}"#;
        fs::write(store.path_for_kind("video"), history).unwrap();
        store.remove("/v/gone.mkv", "video").unwrap();
        store.remove("/v/never.mkv", "video").unwrap();
        let kept = store.try_load("video").unwrap();
        assert_eq!(kept.len(), 1);
        assert_eq!(
            (kept[0].path.as_str(), kept[0].timestamp),
            ("/v/kept.mkv", 1)
        );

        let _ = fs::remove_dir_all(state_directory);
    }

    #[test]
    fn history_location_validated() {
        let state_directory = temp_state_dir("recent-location");
        let store = RecentStore::new(&state_directory, 5);
        for kind in ["", "audio-2_b", &"k".repeat(64)] {
            assert!(store.try_load(kind).is_ok(), "{kind:?}");
        }
        for kind in ["../escape", "a/b", "a.b", "a b", &"k".repeat(65)] {
            assert!(store.try_load(kind).is_err(), "{kind:?}");
            assert!(store.clear(kind).is_err(), "{kind:?}");
        }
        assert!(RecentStore::new("relative", 5).try_load("audio").is_err());

        let _ = fs::remove_dir_all(state_directory);
    }

    /// Caps from the store's contract: 1 MiB per file, 10 000 entries.
    #[test]
    fn history_size_caps() {
        let state_directory = temp_state_dir("recent-caps");
        let store = RecentStore::new(&state_directory, 10_000);
        let history = |count: usize| {
            (0..count)
                .map(|i| format!(r#"{{"path":"/media/{i:06}.mkv","ts":{i}}}"#))
                .collect::<Vec<_>>()
                .join("\n")
        };
        fs::write(store.path_for_kind("video"), history(10_000)).unwrap();
        assert_eq!(store.try_load("video").unwrap().len(), 10_000);
        let file = state_directory.join("new.mkv");
        fs::write(&file, b"").unwrap();
        store.add(file.to_str().unwrap(), "video", 10_001).unwrap();

        fs::write(store.path_for_kind("video"), history(10_001)).unwrap();
        assert!(store.try_load("video").is_err());

        let _ = fs::remove_dir_all(state_directory);
    }

    #[test]
    fn clear_missing_recent_file_is_idempotent() {
        let state_directory = temp_state_dir("recent-clear-missing");
        let store = RecentStore::new(&state_directory, 5);

        store.clear("audio").unwrap();

        let _ = fs::remove_dir_all(state_directory);
    }

    #[test]
    fn clear_reports_write_errors() {
        let state_directory = temp_state_dir("recent-clear-error");
        let store = RecentStore::new(&state_directory, 5);
        let recent_file_path = store.path_for_kind("audio");
        fs::create_dir_all(&recent_file_path).unwrap();

        assert!(store.clear("audio").is_err());

        let _ = fs::remove_dir_all(state_directory);
    }
}
