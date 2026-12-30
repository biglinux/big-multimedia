//! Lists the videos and songs of a folder, with or without those under it.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::ops::ControlFlow;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use big_media_components::playlist_order::natural_path_cmp;
use big_media_engines::url::media_path;

use super::super::playlist::{SCAN_LIMIT, ScanResult};
use super::is_media_file;

/// Folders of programs' files, never of media, that can hold many thousands.
const SKIP_DIRS: &[&str] = &["node_modules", "__pycache__"];

/// Deepest folder below the scanned one that is read.
const MAX_DEPTH: u32 = 20;

fn is_hidden(name: &OsStr) -> bool {
    name.as_bytes().starts_with(b".")
}

/// The media files directly in `folder`, without the hidden ones.
pub fn scan_folder_flat(folder: &Path) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(folder) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !is_hidden(&entry.file_name()) && path.is_file() {
                let path_str = big_media_engines::url::path_text(&path).into_owned();
                if is_media_file(&path_str) {
                    files.push(path_str);
                }
            }
        }
    }
    files.sort_by(|a, b| natural_path_cmp(a, b));
    files
}

/// Skips hidden entries (leading `.`). A link to a folder is a folder here,
/// as the file listing follows links to files.
pub fn list_subfolders(folder: &Path) -> Vec<String> {
    let mut dirs = Vec::new();
    if let Ok(entries) = std::fs::read_dir(folder) {
        for entry in entries.flatten() {
            if !is_hidden(&entry.file_name()) && entry.path().is_dir() {
                dirs.push(big_media_engines::url::path_text(&entry.path()).into_owned());
            }
        }
    }
    dirs.sort_by(|a, b| natural_path_cmp(a, b));
    dirs
}

/// The media files in `folder` and the folders below it, links followed and
/// hidden entries left out. All are found and sorted before the list is cut at
/// [`SCAN_LIMIT`].
pub fn scan_folder_recursive(folder: &Path) -> ScanResult {
    let mut files = Vec::new();
    let _ = each_file(folder, &mut |path| {
        let text = big_media_engines::url::path_text(&path);
        if is_media_file(&text) {
            files.push(text.into_owned());
        }
        ControlFlow::Continue(())
    });
    files.sort_by(|a, b| natural_path_cmp(a, b));
    let total_found = files.len();
    files.truncate(SCAN_LIMIT);
    ScanResult {
        truncated: total_found > files.len(),
        files,
        total_found,
    }
}

/// Files that were handed over, those in folders too.
#[derive(Debug, Default)]
pub struct Gathered {
    pub paths: Vec<PathBuf>,
    /// Folders without a file that is wanted.
    pub empty: Vec<PathBuf>,
    /// A folder has more files than [`SCAN_LIMIT`].
    pub is_cut: bool,
}

/// What `paths` hold: files, and folders with those in and under them that
/// `is_wanted` says yes to.
pub fn gather(paths: Vec<PathBuf>, is_wanted: impl Fn(&str) -> bool) -> Gathered {
    let mut gathered = Gathered::default();
    for path in paths {
        if !path.is_dir() {
            gathered.paths.push(path);
            continue;
        }
        let scanned = scan_folder_recursive(&path);
        gathered.is_cut |= scanned.truncated;
        let before = gathered.paths.len();
        let wanted = scanned.files.iter().filter(|file| is_wanted(file));
        (gathered.paths).extend(wanted.map(|file| media_path(file).into_owned()));
        if gathered.paths.len() == before {
            gathered.empty.push(path);
        }
    }
    gathered
}

/// Hand `found` each file in `folder` and the folders below it, links followed
/// and hidden entries left out, until it breaks.
pub fn each_file(
    folder: &Path,
    found: &mut dyn FnMut(PathBuf) -> ControlFlow<()>,
) -> ControlFlow<()> {
    walk_dir(folder, found, &mut HashSet::new(), 0)
}

/// `visited` holds the `(device, inode)` of each folder read, against links
/// that loop.
fn walk_dir(
    dir: &Path,
    found: &mut dyn FnMut(PathBuf) -> ControlFlow<()>,
    visited: &mut HashSet<(u64, u64)>,
    depth: u32,
) -> ControlFlow<()> {
    let metadata = match std::fs::metadata(dir) {
        Ok(metadata) => metadata,
        Err(error) => {
            log::warn!("folder left out of the list: {error}");
            return ControlFlow::Continue(());
        }
    };
    if !visited.insert((metadata.dev(), metadata.ino())) {
        return ControlFlow::Continue(());
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            log::warn!("folder left out of the list: {error}");
            return ControlFlow::Continue(());
        }
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if is_hidden(&name) {
            continue;
        }
        let path = entry.path();
        // Only a link needs a look at what it leads to.
        let (is_dir, is_file) = match entry.file_type() {
            Ok(kind) if !kind.is_symlink() => (kind.is_dir(), kind.is_file()),
            _ => (path.is_dir(), path.is_file()),
        };
        if is_dir {
            if depth < MAX_DEPTH && !SKIP_DIRS.iter().any(|skipped| name == *skipped) {
                walk_dir(&path, found, visited, depth + 1)?;
            }
        } else if is_file {
            found(path)?;
        }
    }
    ControlFlow::Continue(())
}
