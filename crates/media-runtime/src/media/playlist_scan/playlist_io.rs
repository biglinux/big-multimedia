use std::collections::BTreeMap;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use big_media_components::media::files::extension;
use big_media_data::staging::{CommitOutcome, StagedFile};
use big_media_engines::url::{ListOrigin, accepts_list_entry, is_http_url, is_stream_uri};
use big_os_kit::http_client::{RequestHeaders, http_get_bytes_capped};
use big_os_kit::uri_path::local_path;

use crate::error::Result;
use crate::media::iptv::{MAX_PLAYLIST_ENTRIES, PlaylistEntries, decode_playlist};
use crate::media::playlist::display_name;

/// Largest playlist file read.
const MAX_PLAYLIST_FILE_BYTES: u64 = 16 * 1024 * 1024;
const PLAYLIST_FETCH_TIMEOUT: Duration = Duration::from_secs(30);

/// The entries of the M3U or PLS file at `path` (PLS by its extension), in
/// order, relative ones resolved against its folder. An entry that is not a
/// stream URI or an existing file outside the system directories is left out
/// and counted in [`PlaylistEntries::skipped`]. Blocking.
///
/// # Errors
/// The file is missing, unreadable, larger than 16 MiB or holds a NUL byte;
/// a PLS file has an invalid or repeated `File` index.
pub fn parse_playlist_file(path: &Path) -> io::Result<PlaylistEntries<String>> {
    let bytes = big_os_kit::file_io::read_bounded_if_exists(
        &std::fs::canonicalize(path)?,
        MAX_PLAYLIST_FILE_BYTES,
    )?
    .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "playlist unavailable"))?;
    let base = path.parent().unwrap_or(Path::new("/"));
    accepted_entries(&playlist_text(bytes)?, is_pls(path), |line| {
        let entry = resolve_playlist_entry(base, line);
        accepts_list_entry(&entry, ListOrigin::LocalFile).then_some(entry)
    })
}

/// Whether `address` is an HTTP address of an M3U or PLS list. An `.m3u8` is
/// not: on the web it names the pieces of one HLS stream, which mpv plays.
#[must_use]
pub fn is_playlist_address(address: &str) -> bool {
    is_http_url(address)
        && extension(address_path(address)).is_some_and(|ext| ext == "m3u" || ext == "pls")
}

/// The entries of the list at `address` ([`is_playlist_address`]), in order,
/// relative ones resolved against it. An entry that is not a stream URI is left
/// out and counted in [`PlaylistEntries::skipped`]: a list from the network
/// names no file of this computer. An HLS stream is its own single entry.
/// Blocking.
///
/// # Errors
/// The list cannot be downloaded in 30 seconds, is larger than 16 MiB or
/// holds a NUL byte; a PLS list has an invalid or repeated `File` index.
pub fn fetch_playlist(address: &str) -> io::Result<PlaylistEntries<String>> {
    let answer = http_get_bytes_capped(
        address,
        &RequestHeaders::default(),
        MAX_PLAYLIST_FILE_BYTES,
        PLAYLIST_FETCH_TIMEOUT,
    )
    .map_err(io::Error::other)?;
    if answer.status != 200 {
        return Err(io::Error::other(format!(
            "the server answered {}",
            answer.status
        )));
    }
    network_entries(address, answer.bytes)
}

pub(super) fn network_entries(
    address: &str,
    bytes: Vec<u8>,
) -> io::Result<PlaylistEntries<String>> {
    let content = playlist_text(bytes)?;
    if content.lines().any(|line| line.starts_with("#EXT-X-")) {
        return Ok(PlaylistEntries {
            entries: vec![address.to_owned()],
            ..PlaylistEntries::default()
        });
    }
    accepted_entries(&content, is_pls(address_path(address)), |line| {
        let entry = if is_stream_uri(line) {
            line.to_owned()
        } else {
            glib::Uri::resolve_relative(
                Some(address),
                &line.replace(' ', "%20"),
                glib::UriFlags::PARSE_RELAXED | glib::UriFlags::ENCODED,
            )
            .ok()?
            .into()
        };
        accepts_list_entry(&entry, ListOrigin::Network).then_some(entry)
    })
}

/// `address` without its query and fragment.
fn address_path(address: &str) -> &str {
    address.split(['?', '#']).next().unwrap_or(address)
}

fn is_pls(list: impl AsRef<Path>) -> bool {
    extension(list).is_some_and(|ext| ext == "pls")
}

fn playlist_text(bytes: Vec<u8>) -> io::Result<String> {
    if bytes.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "playlist is not text",
        ));
    }
    Ok(decode_playlist(bytes))
}

/// The entries of `content` that `accepted` resolves, the others counted.
fn accepted_entries(
    content: &str,
    is_pls: bool,
    accepted: impl Fn(&str) -> Option<String>,
) -> io::Result<PlaylistEntries<String>> {
    let (lines, truncated) = if is_pls {
        pls_lines(content)?
    } else {
        m3u_lines(content)
    };
    let mut result = PlaylistEntries {
        truncated,
        ..PlaylistEntries::default()
    };
    for line in lines {
        // Names may start or end with blanks; a sloppy list indents its lines.
        let trimmed = line.trim();
        let mut entry = accepted(line);
        if entry.is_none() && trimmed != line {
            entry = accepted(trimmed);
        }
        match entry {
            Some(entry) => result.entries.push(entry),
            None => result.skipped += 1,
        }
    }
    Ok(result)
}

/// Every non-comment line, at most [`MAX_PLAYLIST_ENTRIES`], and whether more
/// were left.
fn m3u_lines(content: &str) -> (Vec<&str>, bool) {
    let mut lines = content
        .strip_prefix('\u{feff}')
        .unwrap_or(content)
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'));
    let kept: Vec<&str> = lines.by_ref().take(MAX_PLAYLIST_ENTRIES).collect();
    let truncated = lines.next().is_some();
    (kept, truncated)
}

/// The `FileN=` values in index order, the lowest [`MAX_PLAYLIST_ENTRIES`] of
/// them, and whether more were left.
fn pls_lines(content: &str) -> io::Result<(Vec<&str>, bool)> {
    let invalid = |message| io::Error::new(io::ErrorKind::InvalidData, message);
    let mut ordered = BTreeMap::new();
    let mut truncated = false;
    for line in content.lines() {
        let Some((key, value)) = line.trim().split_once('=') else {
            continue;
        };
        let Some(index) = key
            .get(..4)
            .filter(|prefix| prefix.eq_ignore_ascii_case("file"))
            .and_then(|_| key.get(4..))
        else {
            continue;
        };
        let index = index
            .parse::<u32>()
            .ok()
            .filter(|index| *index > 0)
            .ok_or_else(|| invalid("invalid PLS index"))?;
        if ordered.insert(index, value).is_some() {
            return Err(invalid("duplicate PLS index"));
        }
        if ordered.len() > MAX_PLAYLIST_ENTRIES {
            ordered.pop_last();
            truncated = true;
        }
    }
    Ok((ordered.into_values().collect(), truncated))
}

/// `entry` as mpv would open it: a stream URI as it is, a `file://` URI as its
/// path text, an absolute path or one joined to `base` spelled as the library
/// spells it.
fn resolve_playlist_entry(base: &Path, entry: &str) -> String {
    if is_stream_uri(entry) {
        return entry.to_owned();
    }
    let path = local_path(entry).unwrap_or_else(|| base.join(entry));
    big_media_engines::url::path_text(&without_dots(&path)).into_owned()
}

/// `path` without `.` and `..`, or as it is when a linked folder makes `..`
/// lead somewhere else than the text says.
fn without_dots(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    let mut steps_back = false;
    for component in path.components() {
        if component == Component::ParentDir {
            steps_back = true;
            plain.pop();
        } else {
            plain.push(component);
        }
    }
    let file = |path: &Path| {
        let metadata = std::fs::metadata(path).ok()?;
        Some((metadata.dev(), metadata.ino()))
    };
    if steps_back && file(&plain) != file(path) {
        return path.to_owned();
    }
    plain
}

/// Extensions of the files [`write_m3u`] writes, offered by export pickers.
pub const M3U_EXTENSIONS: &[&str] = &["m3u8", "m3u"];

/// Worker-only export. Never overwrite an existing user document and never
/// report success from an ignored filesystem error. Embedded newlines in paths
/// cannot be represented faithfully in M3U and are rejected.
///
/// # Errors
///
/// `items` holds too many entries or a line break, the list exceeds 16 MiB,
/// or the file cannot be written or published.
pub fn write_m3u(path: &Path, items: &[String]) -> Result<()> {
    const MAX_BYTES: usize = 16 * 1024 * 1024;
    if items.len() > MAX_PLAYLIST_ENTRIES {
        return Err(crate::Error::internal("Too many playlist entries"));
    }
    let mut content = String::from("#EXTM3U\n");
    for item in items {
        if item.bytes().any(|b| matches!(b, 0 | b'\r' | b'\n')) {
            return Err(crate::Error::internal(
                "A playlist path contains a line break",
            ));
        }
        let name = display_name(item).replace(['\r', '\n'], " ");
        if content.len() + item.len() + name.len() + 16 > MAX_BYTES {
            return Err(crate::Error::internal("Playlist export exceeds its limit"));
        }
        content.push_str(&format!("#EXTINF:0,{name}\n{item}\n"));
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let stage = StagedFile::new(path)?;
    std::fs::write(stage.path(), content)?;
    // The list is there and whole; only its survival of a power cut is unknown.
    if let CommitOutcome::PublishedNotSynced(error) = stage.publish(path)? {
        log::warn!("exported playlist not synced: {error}");
    }
    Ok(())
}

#[must_use]
pub fn is_playlist_file(path: &str) -> bool {
    big_media_components::media::files::is_playlist_file(path)
}
