//! What an open request resolves to: a playlist file read, a single file's
//! folder scanned, streams and IPTV channels with their played URLs.

use std::sync::atomic::AtomicBool;

use crate::media::iptv::keyring::SecretService;
use big_media_engines::url::ListOrigin;
use big_media_runtime::media::playlist::PlaylistItem;
use big_media_runtime::player::mpv_backend::TargetSource;

use crate::i18n::i18n;
use crate::media::iptv::IptvProvider;
use crate::video::ui::iptv::fetch_error_text;
use crate::video::ui::iptv::fetcher::{FetchError, played_channels};

/// What an open request resolved to.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct OpenedList {
    pub entries: Vec<String>,
    pub start: usize,
    /// The folder the sidebar browses, for a single opened file.
    pub folder: Option<String>,
    /// The opened playlist file listed more entries than were kept.
    pub truncated: bool,
    /// Entries of the opened playlist file the player does not open.
    pub skipped: usize,
    pub source: TargetSource,
    /// `(stored, played)` of the IPTV channels among the entries.
    pub channels: Vec<(String, String)>,
    /// The name of the one file asked for, when it is not there.
    pub missing: Option<String>,
    /// Why the IPTV channels among the entries cannot play.
    pub channel_error: Option<FetchError>,
}

impl OpenedList {
    fn from_entries(entries: Vec<String>) -> Self {
        Self {
            entries,
            ..Self::default()
        }
    }

    /// Why none of it plays, `None` when it does.
    pub(super) fn refusal(&self) -> Option<String> {
        if let Some(error) = &self.channel_error {
            return Some(fetch_error_text(error));
        }
        if let Some(name) = &self.missing {
            return Some(
                i18n(
                    "Could not play “{file}”: the file was moved or deleted, or its drive is not connected.",
                )
                .replace("{file}", name),
            );
        }
        self.entries.is_empty().then(|| {
            crate::media::iptv::left_out_notice(self.truncated, self.skipped)
                .unwrap_or_else(|| i18n("Nothing to play was found in what you opened"))
        })
    }
}

/// Resolve an open request off the main thread. Pure + `Send` (captures only
/// `String`s); the blocking folder scan / playlist parse run here. Returns
/// `None` when nothing playable was found.
pub(super) fn resolve_open_files(paths: Vec<String>, sort: &(String, bool)) -> Option<OpenedList> {
    use big_media_runtime::media::playlist;

    if paths.is_empty() {
        return None;
    }
    if paths.len() > 1 {
        return listed_together(paths, sort);
    }

    // Not absolute: an address of a scheme only mpv knows.
    let opened = big_media_engines::url::media_path(&paths[0]);
    if !is_remote_uri(&paths[0]) && opened.is_absolute() && !opened.exists() {
        return Some(OpenedList {
            missing: Some(
                opened
                    .file_name()
                    .map_or_default(|name| name.to_string_lossy().into_owned()),
            ),
            ..OpenedList::default()
        });
    }

    // A playlist file on disk; an HLS stream ends in .m3u8 too, and it is
    // played, not read as a file: every IPTV channel was one.
    if !is_remote_uri(&paths[0]) && playlist::is_playlist_file(&paths[0]) {
        let parsed = playlist::parse_playlist_file(&opened).ok()?;
        if parsed.entries.is_empty() && parsed.skipped == 0 {
            return None;
        }
        return Some(OpenedList {
            truncated: parsed.truncated,
            skipped: parsed.skipped,
            source: TargetSource::List(ListOrigin::LocalFile),
            ..OpenedList::from_entries(addresses(parsed.entries))
        });
    }

    if !is_remote_uri(&paths[0]) {
        if opened.is_dir() {
            return Some(OpenedList {
                folder: Some(big_media_engines::url::path_text(&opened).into_owned()),
                ..OpenedList::from_entries(opened_folder(&opened, sort))
            });
        }
        // Single local file → scan its folder, start at this file, and show that
        // folder as the sidebar's browse context.
        let alone = OpenedList::from_entries(vec![paths[0].clone()]);
        return match opened.parent() {
            Some(parent) => {
                let mut folder = sorted_folder(parent, sort);
                // Songs beside a video are not its next ones, nor the reverse.
                let is_sound = playlist::is_audio_file(&paths[0]);
                folder.retain(|path| playlist::is_audio_file(path) == is_sound);
                // A file the scan does not list (an extension it lacks) plays
                // alone, never the folder's first video in its place.
                match folder.iter().position(|p| p == &paths[0]) {
                    Some(start) => Some(OpenedList {
                        entries: folder,
                        start,
                        folder: Some(big_media_engines::url::path_text(parent).into_owned()),
                        ..OpenedList::default()
                    }),
                    None => Some(alone),
                }
            }
            None => Some(alone),
        };
    }

    // Single remote URI / stream → just that entry.
    Some(OpenedList::from_entries(paths))
}

/// The videos and songs right inside `folder`, as the sidebar sorts them.
fn sorted_folder(folder: &std::path::Path, (key, descending): &(String, bool)) -> Vec<String> {
    use big_media_runtime::media::playlist;

    let mut files = playlist::scan_folder_flat(folder);
    playlist::sort_paths(&mut files, key, *descending);
    files
}

/// What an opened `folder` plays: its videos and songs, else the folder itself
/// when it holds others, which mpv reads as a disc or walks.
fn opened_folder(folder: &std::path::Path, sort: &(String, bool)) -> Vec<String> {
    let mut files = sorted_folder(folder, sort);
    if files.is_empty() && has_visible_folder(folder) {
        files.push(big_media_engines::url::path_text(folder).into_owned());
    }
    files
}

fn has_visible_folder(folder: &std::path::Path) -> bool {
    std::fs::read_dir(folder).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            !entry.file_name().as_encoded_bytes().starts_with(b".") && entry.path().is_dir()
        })
    })
}

fn addresses(items: Vec<PlaylistItem>) -> Vec<String> {
    items.into_iter().map(|item| item.address).collect()
}

/// Several files, folders and addresses opened at once, in the order given,
/// each playlist file and folder among them read in its place.
fn listed_together(paths: Vec<String>, sort: &(String, bool)) -> Option<OpenedList> {
    use big_media_runtime::media::playlist;

    let mut list = OpenedList::default();
    for path in paths {
        if is_remote_uri(&path) || playlist::is_media_file(&path) {
            list.entries.push(path);
        } else if playlist::is_playlist_file(&path) {
            match playlist::parse_playlist_file(&big_media_engines::url::media_path(&path)) {
                Ok(parsed) => {
                    list.entries.extend(addresses(parsed.entries));
                    list.truncated |= parsed.truncated;
                    list.skipped += parsed.skipped;
                    list.source = TargetSource::List(ListOrigin::LocalFile);
                }
                Err(error) => log::warn!(
                    "could not read the playlist {}: {error}",
                    crate::video::redaction::redact_path(&path)
                ),
            }
        } else {
            let folder = big_media_engines::url::media_path(&path);
            if folder.is_dir() {
                list.entries.extend(opened_folder(&folder, sort));
            }
        }
    }
    (!list.entries.is_empty() || list.skipped > 0).then_some(list)
}

/// `list` with the played URLs of the IPTV channels it names by their stored
/// URL. Blocking, reads the keyring.
pub(super) fn with_played_channels(mut list: OpenedList, providers: &[IptvProvider]) -> OpenedList {
    let cancelled = AtomicBool::new(false);
    let vault = SecretService {
        cancelled: &cancelled,
    };
    match played_channels(&list.entries, providers, &vault) {
        Ok(channels) => list.channels = channels,
        Err(error) => list.channel_error = Some(error),
    }
    list
}

/// Streams and discs: what mpv opens by URL, never a path on disk. Schemes
/// are case-insensitive; IPTV lists use the UDP, RTP, SRT and MMS ones too.
pub(crate) fn is_remote_uri(s: &str) -> bool {
    let s = s.trim();
    big_media_engines::url::is_stream_uri(s)
        || s.split_once("://").is_some_and(|(scheme, _)| {
            scheme.eq_ignore_ascii_case("dvd") || scheme.eq_ignore_ascii_case("bd")
        })
}
