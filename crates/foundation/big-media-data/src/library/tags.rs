//! The tags a person edits in a song's file: read as the file holds them, and
//! rewritten in a staged copy that replaces the file only once it was read
//! back with every other tag in place.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Seek};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use big_os_kit::subprocess::{BigSubprocessOutputMode, BigSubprocessSpec};
use lofty::config::WriteOptions;
use lofty::file::{AudioFile, FileType, TaggedFile, TaggedFileExt};
use lofty::probe::Probe;
use lofty::tag::{ItemKey, ItemValue, Tag, TagItem, TagType};

use super::metadata::{parse_tag_i32, tag_value};
use crate::error::{Error, Result};
use crate::media_probe::{LOCAL_INPUT_PROTOCOLS, probe_json};

/// Stream copy of a large file on slow storage; still bounded.
const REWRITE_TIMEOUT: Duration = Duration::from_secs(600);

/// A tag the editor shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagField {
    /// Song title.
    Title,
    /// Song artist.
    Artist,
    /// Album title.
    Album,
    /// Album artist.
    AlbumArtist,
    /// Genre.
    Genre,
    /// Release date: a year, or a year with its month and day.
    Date,
    /// Track number, alone or as `3/12`.
    Track,
    /// Disc number, alone or as `1/2`.
    Disc,
    /// Comment.
    Comment,
}

/// The fields a person changed, each with its new text; an empty one clears
/// the tag. A field left out keeps what the file holds.
pub type TagEdits = [(TagField, String)];

impl TagField {
    /// Every field, in the order the editor shows them.
    pub const ALL: [Self; 9] = [
        Self::Title,
        Self::Artist,
        Self::Album,
        Self::AlbumArtist,
        Self::Genre,
        Self::Date,
        Self::Track,
        Self::Disc,
        Self::Comment,
    ];

    /// The names ffprobe gives the field; ffmpeg writes the first.
    fn probe_keys(self) -> &'static [&'static str] {
        match self {
            Self::Title => &["title"],
            Self::Artist => &["artist"],
            Self::Album => &["album"],
            Self::AlbumArtist => &["album_artist", "albumartist"],
            Self::Genre => &["genre"],
            Self::Date => &["date", "year"],
            Self::Track => &["track", "tracknumber"],
            Self::Disc => &["disc", "discnumber"],
            Self::Comment => &["comment"],
        }
    }

    /// Other names a file may hold a part or a copy of the field under: a total
    /// apart from its number, the artist in an AIFF text chunk.
    fn companion_keys(self) -> &'static [&'static str] {
        match self {
            Self::Artist => &["author"],
            Self::Track => &["tracktotal", "totaltracks", "ifrm"],
            Self::Disc => &["disctotal", "totaldiscs"],
            _ => &[],
        }
    }

    fn item_key(self) -> ItemKey {
        match self {
            Self::Title => ItemKey::TrackTitle,
            Self::Artist => ItemKey::TrackArtist,
            Self::Album => ItemKey::AlbumTitle,
            Self::AlbumArtist => ItemKey::AlbumArtist,
            Self::Genre => ItemKey::Genre,
            Self::Date => ItemKey::RecordingDate,
            Self::Track => ItemKey::TrackNumber,
            Self::Disc => ItemKey::DiscNumber,
            Self::Comment => ItemKey::Comment,
        }
    }

    /// Whether `text` can be written in this field; empty text clears it.
    #[must_use]
    pub fn accepts(self, text: &str) -> bool {
        let number = |text: &str| {
            text.bytes().all(|byte| byte.is_ascii_digit()) && text.parse::<u16>().is_ok()
        };
        match self {
            _ if text.is_empty() => true,
            Self::Track | Self::Disc => match text.split_once('/') {
                Some((of, total)) => number(of) && number(total),
                None => number(text),
            },
            Self::Date => {
                let mut parts = text.split('-');
                parts
                    .next()
                    .is_some_and(|year| year.len() == 4 && number(year))
                    && parts.clone().count() <= 2
                    && parts.all(|part| part.len() == 2 && number(part))
            }
            _ => true,
        }
    }
}

/// The text of every field of [`TagField::ALL`] in the file at `path`, in that
/// order; empty where the file has no such tag. Blocking.
///
/// # Errors
///
/// ffprobe cannot read the file.
pub fn read_tags(path: &str) -> Result<[String; 9]> {
    let probe = probe_json(path, &AtomicBool::new(false))?;
    Ok(TagField::ALL.map(|field| tag_value(&probe, field.probe_keys()).unwrap_or_default()))
}

/// Write `edits` into the file at `path`, a link's target included. Blocking.
///
/// # Errors
///
/// The file cannot be read, copied, edited or replaced, or the edited copy
/// lacks a tag the file has or an edit asked for. The file is then unchanged.
pub fn write_tags(path: &str, edits: &TagEdits) -> Result<()> {
    let named = big_media_engines::url::media_path(path);
    let source = &fs::canonicalize(&named)?;
    let parent = source.parent().unwrap_or_else(|| Path::new("/"));
    let extension = big_media_engines::media_files::extension(&named).unwrap_or_default();
    // This exclusively created file stays ours until the rename, so nothing
    // can be planted at its name meanwhile.
    crate::staging::remove_stale_staging(parent);
    let staged = tempfile::Builder::new()
        .prefix(&crate::staging::staging_prefix())
        .suffix(&format!(".{extension}"))
        .tempfile_in(parent)
        .map_err(|e| Error::internal(format!("cannot create tag temp file: {e}")))?;

    let before = probe_file(source)?;
    if !edit_copy(source, staged.path(), &extension, edits)? {
        remux(source, staged.path(), &extension, edits)?;
        check_duration(&before, &probe_file(staged.path())?)?;
    }
    check_tags(&before, &probe_file(staged.path())?, edits)?;

    if let Ok(meta) = fs::metadata(source) {
        let _ = staged.as_file().set_permissions(meta.permissions());
    }
    // The rewrite replaces the user's only copy of the file: its data must be
    // on disk before the rename can expose it.
    staged.as_file().sync_all()?;
    staged
        .persist(source)
        .map_err(|e| Error::internal(format!("failed to promote rewritten tags: {}", e.error)))?;
    if let Err(error) = crate::staging::sync_parent(source) {
        log::warn!("tag rewrite renamed but not synced: {error}");
    }
    Ok(())
}

fn probe_file(path: &Path) -> Result<serde_json::Value> {
    let path = big_media_engines::url::path_text(path);
    probe_json(&path, &AtomicBool::new(false))
}

/// Copy `source` over `staged` and edit the tags there. `false` when its
/// content is not of the kind `extension` names: judged by its bytes alone, a
/// container lofty does not know can pass for another.
fn edit_copy(source: &Path, staged: &Path, extension: &str, edits: &TagEdits) -> Result<bool> {
    let mut original = File::open(source)?;
    let id3v23 = is_id3v23(&mut original)?;
    let content = Probe::new(BufReader::new(&original))
        .guess_file_type()?
        .file_type();
    let Some(kind) = content.filter(|kind| names_kind(extension, *kind)) else {
        return Ok(false);
    };
    original.rewind()?;
    io::copy(&mut original, &mut File::create(staged)?)?;

    let mut song = Probe::with_file_type(BufReader::new(File::open(staged)?), kind)
        .read()
        .map_err(edit_failed)?;
    apply_edits(&mut song, edits);
    let mut options = WriteOptions::default();
    options.use_id3v23(id3v23);
    song.save_to_path(staged, options).map_err(edit_failed)?;
    Ok(true)
}

fn edit_failed(error: impl std::fmt::Display) -> Error {
    Error::internal(format!("tag edit failed: {error}"))
}

fn names_kind(extension: &str, kind: FileType) -> bool {
    let extensions: &[&str] = match kind {
        FileType::Mpeg => &["mp3", "mpga"],
        FileType::Flac => &["flac"],
        FileType::Vorbis | FileType::Opus => &["ogg", "oga", "opus"],
        FileType::Mp4 => &["m4a", "m4b", "f4a", "f4b"],
        FileType::Aac => &["aac", "adts"],
        FileType::Wav => &["wav"],
        FileType::Aiff => &["aiff", "aif", "aifc", "aiffc"],
        _ => &[],
    };
    extensions.contains(&extension)
}

/// Players that read ID3v2.3 alone still read a song that came with it.
fn is_id3v23(file: &mut File) -> io::Result<bool> {
    let mut start = [0; 4];
    let read = file.read(&mut start)?;
    file.rewind()?;
    Ok(start[..read] == *b"ID3\x03")
}

fn apply_edits(song: &mut TaggedFile, edits: &TagEdits) {
    // Older kinds such as ID3v1 hold neither every field nor long text.
    let main = song.primary_tag_type();
    if song.primary_tag().is_none() {
        let mut tag = song.first_tag().cloned().unwrap_or(Tag::new(main));
        tag.re_map(main);
        song.insert_tag(tag);
    }
    let kinds: Vec<TagType> = song.tags().iter().map(Tag::tag_type).collect();
    for kind in kinds {
        if let Some(tag) = song.tag_mut(kind) {
            for (field, text) in edits {
                set_field(tag, *field, text);
            }
        }
    }
}

fn set_field(tag: &mut Tag, field: TagField, text: &str) {
    match field {
        TagField::Track => set_number(tag, field, ItemKey::TrackTotal, text),
        TagField::Disc => set_number(tag, field, ItemKey::DiscTotal, text),
        TagField::Comment => {
            // A described comment is another program's own data.
            tag.retain(|item| item.key() != ItemKey::Comment || !item.description().is_empty());
            if tag.tag_type() == TagType::VorbisComments {
                // The name ffmpeg gives a comment there.
                tag.remove_key(ItemKey::Description);
            }
            push_text(tag, field.item_key(), text);
        }
        _ => {
            if field == TagField::Date {
                tag.remove_key(ItemKey::Year);
            }
            tag.remove_key(field.item_key());
            push_text(tag, field.item_key(), text);
        }
    }
}

/// A total stays when `text` names none, unless the number itself goes.
fn set_number(tag: &mut Tag, field: TagField, total_key: ItemKey, text: &str) {
    let (number, total) = match text.split_once('/') {
        Some((number, total)) => (number, Some(total)),
        None => (text, None),
    };
    tag.remove_key(field.item_key());
    push_text(tag, field.item_key(), number);
    if total.is_some() || text.is_empty() {
        tag.remove_key(total_key);
        push_text(tag, total_key, total.unwrap_or_default());
    }
}

fn push_text(tag: &mut Tag, key: ItemKey, text: &str) {
    if !text.is_empty() {
        // A kind with no place for the field is caught when the copy is read back.
        let _placed = tag.push(TagItem::new(key, ItemValue::Text(text.to_owned())));
    }
}

/// Write the tags with ffmpeg, for the containers lofty does not know.
fn remux(source: &Path, staged: &Path, extension: &str, edits: &TagEdits) -> Result<()> {
    let output = remux_spec(source, staged, extension, edits)
        .run()
        .map_err(|e| Error::internal(format!("ffmpeg tag rewrite failed: {e}")))?;
    if output.status.success() {
        return Ok(());
    }
    Err(Error::internal(format!(
        "ffmpeg tag rewrite failed: {}",
        output.stderr_lossy()
    )))
}

fn remux_spec(
    source: &Path,
    staged: &Path,
    extension: &str,
    edits: &TagEdits,
) -> BigSubprocessSpec {
    // Ogg keeps the tags on the stream, where they win over the container's.
    let target = if matches!(extension, "ogg" | "oga" | "spx") {
        "-metadata:s:a"
    } else {
        "-metadata"
    };
    let metadata = edits.iter().flat_map(|(field, text)| {
        [
            target.to_owned(),
            format!("{}={text}", field.probe_keys()[0]),
        ]
    });
    BigSubprocessSpec::builder()
        .program("ffmpeg")
        // Without -xerror a read error ends the copy early with a success status.
        .args(["-hide_banner", "-loglevel", "error", "-xerror", "-y"])
        .args(LOCAL_INPUT_PROTOCOLS)
        .arg("-i")
        .arg(source)
        .args(["-map", "0", "-map", "-0:d", "-c", "copy"])
        .args(["-map_metadata", "0"])
        .args(metadata)
        .arg(staged)
        .stdout(BigSubprocessOutputMode::Null)
        .timeout(REWRITE_TIMEOUT)
        .build()
}

fn check_duration(before: &serde_json::Value, after: &serde_json::Value) -> Result<()> {
    let seconds = |probe: &serde_json::Value| {
        probe["format"]["duration"]
            .as_str()
            .and_then(|text| text.parse::<f64>().ok())
    };
    match (seconds(before), seconds(after)) {
        (Some(before), after) if after.is_none_or(|after| (before - after).abs() > 1.0) => {
            Err(Error::internal("the rewritten song has another length"))
        }
        _ => Ok(()),
    }
}

/// Refuse a copy that lost a picture or a tag, or that lacks an edit.
fn check_tags(
    before: &serde_json::Value,
    after: &serde_json::Value,
    edits: &TagEdits,
) -> Result<()> {
    let edited: Vec<&str> = edits
        .iter()
        .flat_map(|(field, _)| field.probe_keys().iter().chain(field.companion_keys()))
        .copied()
        .collect();
    let kept = tag_names(after);
    if let Some(lost) = tag_names(before)
        .iter()
        .find(|name| !kept.contains(*name) && !edited.contains(&name.as_str()))
    {
        return Err(Error::internal(format!("the tag {lost} would be lost")));
    }
    let pictures = |probe: &serde_json::Value| {
        probe["streams"].as_array().map_or(0, |streams| {
            streams
                .iter()
                .filter(|s| s["codec_type"] == "video")
                .count()
        })
    };
    if pictures(after) != pictures(before) {
        return Err(Error::internal("the song's picture would be lost"));
    }
    for (field, text) in edits {
        let written = tag_value(after, field.probe_keys()).unwrap_or_default();
        let holds = match field {
            TagField::Track | TagField::Disc => parse_tag_i32(&written) == parse_tag_i32(text),
            _ => written == *text,
        };
        if !holds {
            return Err(Error::internal(format!("the file cannot hold {field:?}")));
        }
    }
    Ok(())
}

/// The names of the tags a person or a program gave the song, without those a
/// container writes about itself.
fn tag_names(probe: &serde_json::Value) -> BTreeSet<String> {
    const CONTAINER: [&str; 9] = [
        "encoder",
        "major_brand",
        "minor_version",
        "compatible_brands",
        "handler_name",
        "vendor_id",
        "creation_time",
        "duration",
        "language",
    ];
    let streams = probe["streams"].as_array().into_iter().flatten();
    streams
        .filter(|stream| stream["codec_type"] == "audio")
        .chain([&probe["format"]])
        .filter_map(|part| part["tags"].as_object())
        .flat_map(serde_json::Map::keys)
        .map(|name| name.to_lowercase())
        .filter(|name| !CONTAINER.contains(&name.as_str()))
        .collect()
}

#[cfg(test)]
mod tests;
