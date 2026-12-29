//! Tags, cover and lyrics of a sound file, read with ffprobe and FFmpeg.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use big_os_kit::subprocess::BigSubprocessSpec;

use crate::db::models::Track;
use crate::error::{Error, Result};
use crate::media_probe::{input_protocols, probe_json};

/// What tells a changed file from the one the library read, without opening it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    /// Size in bytes; `None` when the file is not there.
    pub size: Option<i64>,
    /// Modification time in seconds since the epoch.
    pub modified_at: Option<i64>,
}

impl FileStamp {
    /// The stamp of the file at `path` now.
    #[must_use]
    pub fn of(path: &Path) -> Self {
        let metadata = fs::metadata(path).ok();
        Self {
            size: metadata.as_ref().map(|metadata| metadata.len() as i64),
            modified_at: metadata
                .and_then(|metadata| metadata.modified().ok())
                .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
                .map(|age| age.as_secs() as i64),
        }
    }
}

/// Probe the file at `path` for its tags and stream details.
///
/// # Errors
///
/// ffprobe cannot read the file or finds no audio in it.
pub fn read_track_metadata(path: &str) -> Result<Track> {
    read_track_metadata_cancellable(path, &AtomicBool::new(false))
}
/// [`read_track_metadata`] that `cancelled` can stop. It blocks: call it from a
/// worker thread.
///
/// # Errors
///
/// The probe is cancelled, ffprobe cannot read the file or finds no audio in it.
pub fn read_track_metadata_cancellable(path: &str, cancelled: &AtomicBool) -> Result<Track> {
    if cancelled.load(Ordering::Acquire) {
        return Err(Error::Cancelled);
    }
    let file_path = big_media_engines::url::media_path(path);
    // Before the probe: a file written meanwhile then differs from its row.
    let stamp = FileStamp::of(&file_path);
    let probe = probe_json(path, cancelled)?;

    let format_str =
        big_media_engines::media_files::extension(&file_path).map(|ext| ext.to_uppercase());

    let audio = first_audio_stream(&probe);
    let duration = probe_number(&probe["format"]["duration"])
        .or_else(|| audio.and_then(|stream| probe_number(&stream["duration"])));
    let bitrate = audio
        .and_then(|stream| probe_i32(&stream["bit_rate"]))
        .or_else(|| probe_i32(&probe["format"]["bit_rate"]));
    let sample_rate = audio.and_then(|stream| probe_i32(&stream["sample_rate"]));
    // ffprobe takes any file named `.flac` for one when nothing in it matches.
    if duration.is_none() && sample_rate.is_none_or(|rate| rate == 0) {
        return Err(Error::invalid_argument(
            "media_file",
            "The file holds no audio",
        ));
    }
    let channels = audio.and_then(|stream| probe_i32(&stream["channels"]));

    let title = tag_value(&probe, &["title"]);
    let artist = tag_value(&probe, &["artist", "album_artist"]);
    let album = tag_value(&probe, &["album"]);
    let album_artist = tag_value(&probe, &["album_artist", "albumartist", "album artist"]);
    let track_number = tag_value(&probe, &["track", "tracknumber"]).and_then(|s| parse_tag_i32(&s));
    let disc_number = tag_value(&probe, &["disc", "discnumber"]).and_then(|s| parse_tag_i32(&s));
    let year = tag_value(&probe, &["date", "year"]).and_then(|s| parse_year(&s));
    let genre = tag_value(&probe, &["genre"]);
    // Embedded art is a video stream; without one, asking ffmpeg for it only
    // costs a second process per file.
    let has_picture_stream = probe["streams"]
        .as_array()
        .is_some_and(|streams| streams.iter().any(|stream| stream["codec_type"] == "video"));
    let art_hash = album_art(path, cancelled, has_picture_stream)
        .map(|data| format!("{:016x}", big_os_kit::stable_hash::hash(&[&data])));

    if cancelled.load(Ordering::Acquire) {
        return Err(Error::Cancelled);
    }
    if [&title, &artist, &album, &album_artist, &genre]
        .iter()
        .any(|v| v.as_ref().is_some_and(|v| v.len() > 4096))
    {
        return Err(Error::invalid_argument(
            "metadata",
            "Media text fields exceed their limit",
        ));
    }
    Ok(Track {
        id: 0,
        file_path: path.to_string(),
        title,
        artist,
        album,
        album_artist,
        track_number,
        disc_number,
        year,
        genre,
        duration_secs: duration.unwrap_or(0.0),
        file_size: stamp.size,
        bitrate,
        sample_rate,
        channels,
        format: format_str,
        art_hash,
        date_added: 0,
        last_played: None,
        play_count: 0,
        rating: 0,
        modified_at: stamp.modified_at,
    })
}

/// Embedded picture first; falls back to sibling Cover/folder/front/album/
/// albumart/thumb × jpg/jpeg/png/webp.
pub fn extract_album_art(path: &str) -> Option<Vec<u8>> {
    album_art(path, &AtomicBool::new(false), true)
}
fn album_art(path: &str, cancelled: &AtomicBool, try_embedded: bool) -> Option<Vec<u8>> {
    if cancelled.load(Ordering::Acquire) {
        return None;
    }
    if try_embedded && let Some(data) = extract_embedded_album_art(path, cancelled) {
        return Some(data);
    }

    let file = big_media_engines::url::media_path(path);
    let dir = file.parent()?;
    const COVER_NAMES: &[&str] = &[
        "cover", "Cover", "folder", "Folder", "front", "Front", "album", "Album", "albumart",
        "AlbumArt", "thumb", "Thumb",
    ];
    const EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp"];
    for name in COVER_NAMES {
        for ext in EXTENSIONS {
            let candidate = dir.join(format!("{name}.{ext}"));
            if cancelled.load(Ordering::Acquire) {
                return None;
            }
            if let Ok(Some(data)) =
                big_os_kit::file_io::read_bounded_if_exists(&candidate, 16 * 1024 * 1024)
                && !data.is_empty()
            {
                return Some(data);
            }
        }
    }
    None
}

/// External `.lrc` sidecar wins over embedded lyrics when both exist.
pub fn extract_lyrics(path: &str) -> Option<String> {
    let lrc_path = big_media_engines::url::media_path(path)
        .with_extension(big_media_engines::media_files::LYRICS_EXTENSION);
    if let Ok(Some(bytes)) = big_os_kit::file_io::read_bounded_if_exists(&lrc_path, 1024 * 1024)
        && let Ok(content) = String::from_utf8(bytes)
        && !content.trim().is_empty()
    {
        return Some(content);
    }

    let probe = probe_json(path, &AtomicBool::new(false)).ok()?;
    tag_value(
        &probe,
        &["unsyncedlyrics", "unsynclyrics", "lyrics", "syncedlyrics"],
    )
    .filter(|s| !s.is_empty())
}

fn first_audio_stream(root: &serde_json::Value) -> Option<&serde_json::Value> {
    root["streams"].as_array()?.iter().find(|stream| {
        stream["codec_type"]
            .as_str()
            .is_some_and(|kind| kind == "audio")
    })
}

fn probe_number(value: &serde_json::Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        .filter(|number| number.is_finite() && *number >= 0.0)
}

fn probe_i32(value: &serde_json::Value) -> Option<i32> {
    value
        .as_i64()
        .and_then(|n| i32::try_from(n).ok())
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
}

pub(super) fn tag_value(root: &serde_json::Value, keys: &[&str]) -> Option<String> {
    tags_value(&root["format"]["tags"], keys).or_else(|| {
        root["streams"]
            .as_array()?
            .iter()
            // A picture stream's title is the picture's description.
            .filter(|stream| stream["codec_type"] == "audio")
            .find_map(|stream| tags_value(&stream["tags"], keys))
    })
}

fn tags_value(tags: &serde_json::Value, keys: &[&str]) -> Option<String> {
    let tag_fields = tags.as_object()?;
    for wanted in keys {
        for (key, value) in tag_fields {
            if key.eq_ignore_ascii_case(wanted)
                && let Some(text) = value.as_str()
                && !text.is_empty()
            {
                return Some(text.to_string());
            }
        }
    }
    None
}

pub(super) fn parse_tag_i32(value: &str) -> Option<i32> {
    value.split('/').next().map(str::trim)?.parse::<i32>().ok()
}

fn parse_year(value: &str) -> Option<i32> {
    value.get(0..4).unwrap_or(value).parse::<i32>().ok()
}

fn embedded_art_spec(path: &str) -> BigSubprocessSpec {
    BigSubprocessSpec::builder()
        .program("ffmpeg")
        .args(["-nostdin", "-hide_banner", "-loglevel", "error"])
        .args(input_protocols(path))
        .arg("-i")
        .arg(big_media_engines::url::media_path(path).as_os_str())
        .args([
            "-map",
            "0:v:0",
            "-frames:v",
            "1",
            "-f",
            "image2pipe",
            "pipe:1",
        ])
        .timeout(Duration::from_secs(30))
        .build()
}

fn extract_embedded_album_art(path: &str, cancelled: &AtomicBool) -> Option<Vec<u8>> {
    let output = embedded_art_spec(path).run_cancellable(cancelled).ok()?;
    if output.status.success() && !output.stdout.is_empty() {
        Some(output.stdout)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn local_inputs_open_only_files() {
        let input = "/music/concat:a|b.flac";
        let argv = embedded_art_spec(input).try_resolved().unwrap().argv;
        let input_at = argv.iter().position(|arg| arg == input).unwrap();
        assert_eq!(
            argv[input_at - 3..input_at],
            ["-protocol_whitelist", "file,pipe", "-i"],
            "{argv:?}"
        );
    }

    /// Guards: regression: a text file entered the library as a song of no
    /// length.
    #[test]
    #[cfg_attr(miri, ignore)]
    fn text_named_as_song_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let notes = dir.path().join("notes.flac");
        fs::write(&notes, "not audio\n".repeat(30)).unwrap();
        assert!(read_track_metadata(notes.to_str().unwrap()).is_err());
    }

    #[test]
    fn picture_title_is_ignored() {
        let probe = serde_json::json!({
            "format": {"tags": {"artist": "Ana"}},
            "streams": [
                {"codec_type": "video", "tags": {"title": "Album cover"}},
                {"codec_type": "audio", "tags": {"ALBUM": "Mar"}},
            ],
        });
        assert_eq!(tag_value(&probe, &["title"]), None);
        assert_eq!(tag_value(&probe, &["album"]).as_deref(), Some("Mar"));
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn fifo_sidecar_never_blocks() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("song.lrc");
        assert!(
            Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        let song = dir.path().join("song.mp3");
        assert!(extract_lyrics(song.to_str().unwrap()).is_none());
    }
}
