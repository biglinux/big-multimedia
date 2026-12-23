//! The tags a person edits in a song's file: read as the file holds them, and
//! rewritten in a staged copy that replaces the file only once it was read
//! back with every other tag in place.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use big_os_kit::subprocess::{BigSubprocessOutput, BigSubprocessOutputMode, BigSubprocessSpec};
use tempfile::NamedTempFile;

use self::formats::{ParsingMode, SongTags, song_kind};
use super::metadata::{parse_tag_i32, tag_value};
use crate::error::{Error, Result};
use crate::media_probe::{LOCAL_INPUT_PROTOCOLS, probe_json};

mod formats;
mod unseen;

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
            Self::AlbumArtist => &["album_artist", "albumartist", "album artist"],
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
/// order; empty where the file has no such tag, and `; ` between the values of
/// one that has several. Blocking.
///
/// # Errors
///
/// The file or its tags cannot be read.
pub fn read_tags(path: &str) -> Result<[String; 9]> {
    let probe = probe_json(path, &AtomicBool::new(false))?;
    if let Some(kind) = song_kind(&probe) {
        // A frame against its standard hides only itself; no save drops it.
        let path = big_media_engines::url::media_path(path);
        let tags = SongTags::read(&path, kind, ParsingMode::Relaxed)?;
        return Ok(TagField::ALL.map(|field| tags.text(field)));
    }
    Ok(TagField::ALL.map(|field| tag_value(&probe, field.probe_keys()).unwrap_or_default()))
}

/// Write `edits` into the file at `path`, a link's target included. A second
/// name of the file (a hard link) keeps the old tags. Blocking.
///
/// # Errors
///
/// The file cannot be read, copied, edited or replaced, another program
/// changed it meanwhile, or the edited copy has other sound, lacks a tag the
/// file has or lacks an edit. The file is then unchanged.
pub fn write_tags(path: &str, edits: &TagEdits) -> Result<()> {
    /// Two saves of one file would each start from the tags the other replaces.
    static SAVING: Mutex<()> = Mutex::new(());
    let _saving = SAVING.lock().unwrap_or_else(PoisonError::into_inner);

    let named = big_media_engines::url::media_path(path);
    let source = &fs::canonicalize(&named)?;
    let version = file_version(source)?;
    let parent = source
        .parent()
        .ok_or(Error::not_found("folder of the song"))?;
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
    if let Some(kind) = song_kind(&before) {
        let mut tags = SongTags::read(source, kind, ParsingMode::BestAttempt)?;
        tags.check_complete(source, kind)?;
        let copied = tags.edit(kind, edits)?;
        // Not `fs::copy`, whose copy of a read-only song could not be edited.
        io::copy(&mut fs::File::open(source)?, &mut staged.as_file())?;
        tags.save(staged.path())?;
        let written = SongTags::read(staged.path(), kind, ParsingMode::BestAttempt)?;
        if written.encoded(tags.id3v23())? != tags.encoded(tags.id3v23())? {
            return Err(Error::internal("the tags do not read back as written"));
        }
        let mut changed = edited_fields(edits);
        // ffprobe reads ID3v1 in another encoding, and no APE tag of an MP3; the
        // tag that now holds these fields was read back above.
        changed.extend(copied);
        let renamed = !tags.keeps_frame_names();
        check_kept(&before, &probe_file(staged.path())?, &changed, renamed)?;
    } else {
        check_remux(source, &before)?;
        remux(source, staged.path(), &extension, edits)?;
        let after = probe_file(staged.path())?;
        if after["format"]["format_name"] != before["format"]["format_name"] {
            return Err(Error::internal("the song would change to another format"));
        }
        check_duration(&before, &after)?;
        check_kept(&before, &after, &edited_fields(edits), false)?;
        check_edits(&after, edits)?;
    }
    if sound_hash(staged.path())? != sound_hash(source)? {
        return Err(Error::internal("the song would sound different"));
    }

    publish(staged, source, version)
}

/// Put the edited copy in the place of the song, unless `source` is no longer
/// at `version`, the one the copy was made from.
fn publish(staged: NamedTempFile, source: &Path, version: [i64; 7]) -> Result<()> {
    copy_attributes(source, staged.path())?;
    // The rewrite replaces the user's only copy of the file: its data must be
    // on disk before the rename can expose it.
    staged.as_file().sync_all()?;
    if file_version(source)? != version {
        return Err(Error::internal(
            "another program changed the song meanwhile",
        ));
    }
    staged
        .persist(source)
        .map_err(|e| Error::internal(format!("failed to promote rewritten tags: {}", e.error)))?;
    if let Err(error) = crate::staging::sync_parent(source) {
        log::warn!("tag rewrite renamed but not synced: {error}");
    }
    Ok(())
}

/// What changes when another program writes the file, its attributes included.
fn file_version(path: &Path) -> io::Result<[i64; 7]> {
    let meta = fs::metadata(path)?;
    Ok([
        meta.dev().cast_signed(),
        meta.ino().cast_signed(),
        meta.size().cast_signed(),
        meta.mtime(),
        meta.mtime_nsec(),
        meta.ctime(),
        meta.ctime_nsec(),
    ])
}

fn probe_file(path: &Path) -> Result<serde_json::Value> {
    let path = big_media_engines::url::path_text(path);
    probe_json(&path, &AtomicBool::new(false))
}

fn run(spec: &BigSubprocessSpec, task: &str) -> Result<BigSubprocessOutput> {
    let output = spec
        .run()
        .map_err(|e| Error::internal(format!("{task} failed: {e}")))?;
    if output.status.success() {
        return Ok(output);
    }
    let reason = output.stderr_lossy();
    Err(Error::internal(format!("{task} failed: {reason}")))
}

/// Give the copy the permissions, group and extended attributes of the song;
/// file managers keep stars and labels in the last.
fn copy_attributes(source: &Path, staged: &Path) -> Result<()> {
    let spec = BigSubprocessSpec::builder()
        .program("cp")
        .args(["--attributes-only", "--preserve=all"])
        // The new date tells a library scan to read the song again.
        .args(["--no-preserve=timestamps,links", "--"])
        .args([source, staged])
        .timeout(REWRITE_TIMEOUT)
        .build();
    run(&spec, "attribute copy").map(drop)
}

/// A hash of the compressed sound, which editing tags leaves alone.
fn sound_hash(path: &Path) -> Result<Vec<u8>> {
    let spec = BigSubprocessSpec::builder()
        .program("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error"])
        .args(LOCAL_INPUT_PROTOCOLS)
        .arg("-i")
        .arg(path)
        .args(["-map", "0:a", "-c", "copy", "-f", "md5", "-"])
        .timeout(REWRITE_TIMEOUT)
        .build();
    run(&spec, "sound check").map(|output| output.stdout)
}

/// Refuse a song whose tags ffmpeg drops without ffprobe showing it.
fn check_remux(source: &Path, probe: &serde_json::Value) -> Result<()> {
    let lossy = match probe["format"]["format_name"].as_str() {
        // Its numbers become text, its binary attributes go.
        Some("asf") => true,
        // Its ID3 tag becomes an APE tag with the plain texts alone.
        Some("tta") => {
            let mut start = [0; 3];
            io::Read::read_exact(&mut fs::File::open(source)?, &mut start)?;
            start == *b"ID3"
        }
        Some("matroska,webm") => return unseen::check_matroska(source),
        // ffmpeg joins the values of a repeated name so.
        Some("ogg") => tags_of(probe)
            .values()
            .any(|text| text.as_str().is_some_and(|text| text.contains(';'))),
        _ => false,
    };
    if lossy {
        return Err(unseen::would_lose());
    }
    Ok(())
}

/// Write the tags with ffmpeg, for the containers lofty does not know.
fn remux(source: &Path, staged: &Path, extension: &str, edits: &TagEdits) -> Result<()> {
    run(
        &remux_spec(source, staged, extension, edits),
        "ffmpeg tag rewrite",
    )
    .map(drop)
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

fn edited_fields(edits: &TagEdits) -> Vec<TagField> {
    edits.iter().map(|(field, _)| *field).collect()
}

/// Refuse a copy that lost a picture, or whose tags outside `changed` differ;
/// where frames were `renamed`, their text may be under a new name.
fn check_kept(
    before: &serde_json::Value,
    after: &serde_json::Value,
    changed: &[TagField],
    renamed: bool,
) -> Result<()> {
    let edited = |name: &str| {
        changed.iter().any(|field| {
            field.probe_keys().contains(&name)
                || field.companion_keys().contains(&name)
                // ffprobe adds the language.
                || *field == TagField::Comment && name.starts_with("comment-")
        })
    };
    // An ID3v1 year of zeros is none.
    let none = |name: &str, text: &serde_json::Value| {
        name == "date"
            && text
                .as_str()
                .is_some_and(|text| text.bytes().all(|b| b == b'0'))
    };
    let (tags, kept) = (tags_of(before), tags_of(after));
    let moved = |text| {
        renamed
            && kept
                .iter()
                .any(|(name, kept)| *kept == text && !tags.contains_key(name))
    };
    if let Some(name) = tags
        .iter()
        .find(|(name, text)| {
            !edited(name) && kept.get(*name) != Some(text) && !moved(**text) && !none(name, text)
        })
        .map(|(name, _)| name)
    {
        return Err(Error::internal(format!("the tag {name} would change")));
    }
    let pictures = |probe: &serde_json::Value| {
        let streams = probe["streams"].as_array().into_iter().flatten();
        streams
            .filter(|stream| stream["disposition"]["attached_pic"] == 1)
            .count()
    };
    if pictures(after) != pictures(before) {
        return Err(Error::internal("the song's picture would be lost"));
    }
    Ok(())
}

/// Refuse a remuxed copy that does not hold what the person typed.
fn check_edits(after: &serde_json::Value, edits: &TagEdits) -> Result<()> {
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

/// The tags a person or a program gave the song, without those a container
/// writes about itself.
fn tags_of(probe: &serde_json::Value) -> BTreeMap<String, &serde_json::Value> {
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
        .flatten()
        .map(|(name, text)| (name.to_lowercase(), text))
        .filter(|(name, _)| !CONTAINER.contains(&name.as_str()))
        .collect()
}

#[cfg(test)]
mod tests;
