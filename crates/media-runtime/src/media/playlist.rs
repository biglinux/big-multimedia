//! Public facade for playlist scanning, parsing, and metadata. The heavy
//! lifting lives in `fuzzy_search`, `metadata_cache`, and `playlist_scan`.

pub use super::fuzzy_search::fuzzy_match;
pub use super::metadata_cache::{
    meta_summary, probe_metadata, probe_metadata_cached, resolution_label, save_metadata_cache,
};
pub use super::playlist_scan::{
    Gathered, IptvChannel, PlaylistItem, breadcrumb_segments, fetch_playlist, folder_display_name,
    gather, is_audio_file, is_media_file, is_playlist_address, is_playlist_file, is_video_file,
    list_subfolders, parse_playlist_file, restore_from_trash, scan_folder_flat,
    scan_folder_recursive, sort_paths, take_away, trash_file, write_m3u,
};
pub use big_media_components::media::files::{AUDIO_EXTENSIONS, VIDEO_EXTENSIONS};

#[derive(Default)]
pub struct ScanResult {
    pub files: Vec<String>,
    pub truncated: bool,
    pub total_found: usize,
}

pub const SCAN_LIMIT: usize = 5000;

#[derive(Clone, Debug, PartialEq)]
pub enum EntryKind {
    ParentFolder,
    Folder,
    Video,
}

#[derive(Clone, Debug)]
pub struct PlaylistEntry {
    pub path: String,
    pub kind: EntryKind,
    pub index: usize,
    pub display_name: String,
}

impl PlaylistEntry {
    /// The video at `path`, listed at `index`.
    #[must_use]
    pub fn video(index: usize, path: &str) -> Self {
        Self {
            path: path.to_owned(),
            kind: EntryKind::Video,
            index,
            display_name: display_name(path),
        }
    }
}

#[derive(Clone, Default)]
pub struct VideoMeta {
    pub resolution: Option<String>,
    pub codec: Option<String>,
    pub duration_secs: Option<f64>,
    pub audio_tracks: u32,
    pub subtitle_tracks: u32,
}

/// Filename without its directory and extension.
#[must_use]
pub fn display_name(path: &str) -> String {
    big_media_app::files::file_stem_display_name(path)
}
