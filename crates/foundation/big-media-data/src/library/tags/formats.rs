//! The tags lofty reads and writes, each edited in its own type: lofty's
//! generic `Tag` rewrites ratings, links and genres on the way through.

use std::borrow::Cow;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use lofty::TextEncoding;
use lofty::aac::AacFile;
use lofty::ape::{ApeFile, ApeItem, ApeTag};
pub(super) use lofty::config::ParsingMode;
use lofty::config::{ParseOptions, WriteOptions};
use lofty::dsf::DsfFile;
use lofty::file::{AudioFile, FileType};
use lofty::flac::FlacFile;
use lofty::id3::v1::{GENRES, Id3v1Tag};
use lofty::id3::v2::{
    CommentFrame, Frame, FrameId, Id3v2Tag, Id3v2Version, TextInformationFrame, TimestampFrame,
};
use lofty::iff::aiff::{AiffFile, AiffTextChunks};
use lofty::iff::wav::{RiffInfoList, WavFile};
use lofty::mp4::{Atom, AtomData, AtomIdent, DataType, Ilst, Mp4File};
use lofty::mpeg::MpegFile;
use lofty::musepack::MpcFile;
use lofty::ogg::tag::VorbisComments;
use lofty::ogg::{OggPictureStorage, OpusFile, SpeexFile, VorbisFile};
use lofty::tag::items::Timestamp;
use lofty::tag::{Accessor, ItemValue, TagExt};
use lofty::wavpack::WavPackFile;

use super::unseen::{self, DATE_FRAMES};
use super::{TagEdits, TagField};
use crate::error::{Error, Result};

/// Between the values of a field that holds several.
const VALUE_SEPARATOR: &str = "; ";

/// The tags of one song.
#[derive(Default)]
pub(super) struct SongTags {
    vorbis: Option<VorbisComments>,
    id3v2: Option<Id3v2Tag>,
    ape: Option<ApeTag>,
    ilst: Option<Ilst>,
    riff: Option<RiffInfoList>,
    aiff: Option<AiffTextChunks>,
    id3v1: Option<Id3v1Tag>,
}

/// One kind of tag and the fields it holds.
trait FieldTag {
    /// Whether a reader finds `field` here; it goes in the format's main tag
    /// otherwise.
    fn holds(&self, _field: TagField) -> bool {
        true
    }

    /// Every value of `field`; none without the tag.
    fn values(&self, field: TagField) -> Vec<String>;

    /// Replace every value of `field`, leaving the other tags as they are.
    fn set(&mut self, field: TagField, values: &[&str]) -> Result<()>;
}

/// What every lofty tag does alike, callable on [`FieldTag`]s of any kind.
trait StoredTag {
    fn save(&self, path: &Path, options: WriteOptions) -> Result<()>;
    /// The bytes the tag is stored as; none for one with nothing in it.
    fn encoded(&self, options: WriteOptions) -> Result<Vec<u8>>;
}

impl<T: TagExt> StoredTag for T {
    fn save(&self, path: &Path, options: WriteOptions) -> Result<()> {
        self.save_to_path(path, options).map_err(edit_failed)
    }

    fn encoded(&self, options: WriteOptions) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        if !self.is_empty() {
            self.dump_to(&mut bytes, options).map_err(edit_failed)?;
        }
        Ok(bytes)
    }
}

trait SongTag: FieldTag + StoredTag {}
impl<T: FieldTag + StoredTag> SongTag for T {}

fn edit_failed(error: impl std::fmt::Display) -> Error {
    Error::internal(format!("tag edit failed: {error}"))
}

/// The lofty type of the song ffprobe described, `None` for a container lofty
/// does not write.
pub(super) fn song_kind(probe: &serde_json::Value) -> Option<FileType> {
    let audio = probe["streams"]
        .as_array()?
        .iter()
        .find(|stream| stream["codec_type"] == "audio")?;
    Some(match probe["format"]["format_name"].as_str()? {
        "mp3" => FileType::Mpeg,
        "flac" => FileType::Flac,
        "ogg" => match audio["codec_name"].as_str()? {
            "vorbis" => FileType::Vorbis,
            "opus" => FileType::Opus,
            "speex" => FileType::Speex,
            _ => return None,
        },
        "mov,mp4,m4a,3gp,3g2,mj2" => FileType::Mp4,
        "aac" => FileType::Aac,
        "wav" => FileType::Wav,
        "aiff" => FileType::Aiff,
        "ape" => FileType::Ape,
        "wv" => FileType::WavPack,
        "mpc" | "mpc8" => FileType::Mpc,
        "dsf" => FileType::Dsf,
        _ => return None,
    })
}

impl SongTags {
    pub(super) fn read(path: &Path, kind: FileType, mode: ParsingMode) -> Result<Self> {
        let xiph = matches!(
            kind,
            FileType::Flac | FileType::Vorbis | FileType::Opus | FileType::Speex
        );
        let options = ParseOptions::new()
            .read_properties(false)
            .parsing_mode(mode)
            // Joins the date parts of ID3v2.3, and rewrites a Vorbis `03`.
            .implicit_conversions(!xiph);
        let mut tags = Self::parse(&mut BufReader::new(File::open(path)?), kind, options)
            .map_err(|e| Error::internal(format!("tags not read: {e}")))?;
        tags.settle();
        Ok(tags)
    }

    fn parse(
        song: &mut BufReader<File>,
        kind: FileType,
        options: ParseOptions,
    ) -> std::result::Result<Self, Box<dyn std::error::Error>> {
        let mut tags = Self::default();
        match kind {
            FileType::Mpeg => {
                let mut file = MpegFile::read_from(song, options)?;
                tags.id3v2 = file.remove_id3v2();
                tags.ape = file.remove_ape();
                tags.id3v1 = file.remove_id3v1();
            }
            FileType::Aac => {
                let mut file = AacFile::read_from(song, options)?;
                tags.id3v2 = file.remove_id3v2();
                tags.id3v1 = file.remove_id3v1();
            }
            FileType::Flac => {
                let mut file = FlacFile::read_from(song, options)?;
                let mut vorbis = file.remove_vorbis_comments().unwrap_or_default();
                // The pictures have blocks of their own, which saving the
                // comments alone would remove.
                for (picture, info) in file.pictures() {
                    vorbis.insert_picture(picture.clone(), Some(*info))?;
                }
                tags.vorbis = Some(vorbis);
            }
            FileType::Vorbis => {
                tags.vorbis = Some(VorbisFile::read_from(song, options)?.remove_vorbis_comments());
            }
            FileType::Opus => {
                tags.vorbis = Some(OpusFile::read_from(song, options)?.remove_vorbis_comments());
            }
            FileType::Speex => {
                tags.vorbis = Some(SpeexFile::read_from(song, options)?.remove_vorbis_comments());
            }
            FileType::Mp4 => tags.ilst = Mp4File::read_from(song, options)?.remove_ilst(),
            FileType::Wav => {
                let mut file = WavFile::read_from(song, options)?;
                tags.id3v2 = file.remove_id3v2();
                tags.riff = file.remove_riff_info();
            }
            FileType::Aiff => {
                let mut file = AiffFile::read_from(song, options)?;
                tags.id3v2 = file.remove_id3v2();
                tags.aiff = file.remove_text_chunks();
            }
            FileType::Ape => {
                let mut file = ApeFile::read_from(song, options)?;
                tags.ape = file.remove_ape();
                tags.id3v2 = file.remove_id3v2();
                tags.id3v1 = file.remove_id3v1();
            }
            FileType::WavPack => {
                let mut file = WavPackFile::read_from(song, options)?;
                tags.ape = file.remove_ape();
                tags.id3v1 = file.remove_id3v1();
            }
            FileType::Mpc => {
                let mut file = MpcFile::read_from(song, options)?;
                tags.ape = file.remove_ape();
            }
            FileType::Dsf => tags.id3v2 = DsfFile::read_from(song, options)?.remove_id3v2(),
            _ => {}
        }
        Ok(tags)
    }

    /// The song's tags, the first to be read first.
    fn each(&self) -> impl Iterator<Item = &dyn SongTag> {
        fn tag<T: SongTag>(tag: &Option<T>) -> Option<&dyn SongTag> {
            tag.as_ref().map(|tag| tag as &dyn SongTag)
        }
        [
            tag(&self.vorbis),
            tag(&self.id3v2),
            tag(&self.ape),
            tag(&self.ilst),
            tag(&self.riff),
            tag(&self.aiff),
            tag(&self.id3v1),
        ]
        .into_iter()
        .flatten()
    }

    fn each_mut(&mut self) -> impl Iterator<Item = &mut dyn SongTag> {
        fn tag<T: SongTag>(tag: &mut Option<T>) -> Option<&mut dyn SongTag> {
            tag.as_mut().map(|tag| tag as &mut dyn SongTag)
        }
        [
            tag(&mut self.vorbis),
            tag(&mut self.id3v2),
            tag(&mut self.ape),
            tag(&mut self.ilst),
            tag(&mut self.riff),
            tag(&mut self.aiff),
            tag(&mut self.id3v1),
        ]
        .into_iter()
        .flatten()
    }

    fn main_tag(&mut self, kind: FileType) -> &mut dyn SongTag {
        match kind {
            FileType::Mp4 => self.ilst.get_or_insert_default(),
            FileType::Ape | FileType::WavPack | FileType::Mpc => self.ape.get_or_insert_default(),
            FileType::Flac | FileType::Vorbis | FileType::Opus | FileType::Speex => {
                self.vorbis.get_or_insert_default()
            }
            _ => self.id3v2.get_or_insert_default(),
        }
    }

    fn values(&self, field: TagField) -> Vec<String> {
        self.each()
            .map(|tag| tag.values(field))
            .find(|values| !values.is_empty())
            .unwrap_or_default()
    }

    /// The text of `field` as the editor shows it.
    pub(super) fn text(&self, field: TagField) -> String {
        self.values(field).join(VALUE_SEPARATOR)
    }

    /// Refuse a file with more ID3v2 frames than were read: a later one of the
    /// same kind takes the place of the first, and a broken one is skipped.
    pub(super) fn check_complete(&self, path: &Path, kind: FileType) -> Result<()> {
        let Some(tag) = &self.id3v2 else {
            return Ok(());
        };
        let read = tag.iter().map(Frame::id_str);
        let read = read.filter(|id| !DATE_FRAMES.contains(id)).count();
        match unseen::id3v2_frames(path, kind)? {
            Some(frames) if frames <= read => Ok(()),
            _ => Err(unseen::would_lose()),
        }
    }

    /// The value of `field` to copy into the format's main tag. For a date, the
    /// first one a tag of any kind can hold: an APE tag takes any text.
    fn to_copy(&self, field: TagField) -> Vec<String> {
        if field != TagField::Date {
            return self.values(field);
        }
        let dates = self.each().flat_map(|tag| tag.values(field));
        dates.filter_map(|date| whole_date(&date)).take(1).collect()
    }

    /// Apply `edits`. A field another tag holds and the format's main one lacks
    /// is copied into that one, and is among those returned.
    pub(super) fn edit(&mut self, kind: FileType, edits: &TagEdits) -> Result<Vec<TagField>> {
        let mut copied = Vec::new();
        // Nothing reads the APE tag of an MP3, and ID3v1 holds neither long
        // text nor every field.
        let only_id3v1 = self.id3v1.is_some() && self.each().count() == 1;
        if kind == FileType::Mpeg || only_id3v1 {
            self.main_tag(kind);
            for field in TagField::ALL {
                let edited = edits.iter().any(|(edited, _)| *edited == field);
                if edited || !self.main_tag(kind).values(field).is_empty() {
                    continue;
                }
                let values = self.to_copy(field);
                if !values.is_empty() {
                    let values: Vec<&str> = values.iter().map(String::as_str).collect();
                    self.main_tag(kind).set(field, &values)?;
                    copied.push(field);
                }
            }
        }
        for (field, text) in edits {
            // Only where the file has several values is the separator one.
            let several = self.values(*field).len() > 1;
            let values: Vec<&str> = if several {
                text.split(VALUE_SEPARATOR).collect()
            } else {
                vec![text]
            };
            let values: Vec<&str> = values.into_iter().filter(|v| !v.is_empty()).collect();
            let mut held = values.is_empty();
            for tag in self.each_mut() {
                tag.set(*field, &values)?;
                held |= tag.holds(*field);
            }
            if !held {
                self.main_tag(kind).set(*field, &values)?;
            }
        }
        if let Some(tag) = &self.id3v2
            && let Some(frame) = tag
                .iter()
                .find(|frame| matches!(frame.id(), FrameId::Outdated(_)))
        {
            let id = frame.id_str();
            return Err(Error::internal(format!("the frame {id} would be lost")));
        }
        if let Some(tag) = &mut self.vorbis
            && kind == FileType::Flac
            && tag.items().len() == 0
        {
            // FLAC drops the block that names the encoder with its last comment.
            tag.set_vendor(String::new());
        }
        self.settle();
        Ok(copied)
    }

    /// Bring the tags to the shape they have when read back from a file.
    fn settle(&mut self) {
        if let Some(tag) = &mut self.id3v2 {
            // The parts of an ID3v2.3 date and its credits move to the end.
            let mut frames = tag.to_vec();
            frames.sort_by(|a, b| a.id_str().cmp(b.id_str()));
            tag.clear();
            for frame in frames {
                tag.insert(frame);
            }
            let mut flags = *tag.flags();
            flags.unsynchronisation = false;
            tag.set_flags(flags);
        }
        if let Some(tag) = &mut self.ilst {
            keep_integer_sizes(tag);
        }
    }

    /// Whether the song keeps ID3v2.3, for the players that read nothing
    /// newer: not when a frame has no place there.
    pub(super) fn id3v23(&self) -> bool {
        const SINCE_V4: [&str; 14] = [
            "ASPI", "EQU2", "RVA2", "SEEK", "SIGN", "TDEN", "TDRL", "TDTG", "TMOO", "TPRO", "TSOA",
            "TSOP", "TSOT", "TSST",
        ];
        self.id3v2.as_ref().is_some_and(|tag| {
            tag.original_version() == Id3v2Version::V3
                && !tag.iter().any(|frame| match frame {
                    // Its date is a year alone, or with a month and a day.
                    Frame::Timestamp(date) if frame.id_str() == "TDRC" => {
                        date.timestamp.month.is_some() && date.timestamp.day.is_none()
                    }
                    _ => SINCE_V4.contains(&frame.id_str()),
                })
        })
    }

    /// Whether saving leaves the frames under the names they had.
    pub(super) fn keeps_frame_names(&self) -> bool {
        self.id3v2
            .as_ref()
            .is_none_or(|tag| tag.original_version() == Id3v2Version::V4 || self.id3v23())
    }

    pub(super) fn save(&self, path: &Path) -> Result<()> {
        let options = write_options(self.id3v23());
        self.each().try_for_each(|tag| tag.save(path, options))
    }

    /// The bytes of each tag, equal for two songs that hold the same.
    pub(super) fn encoded(&self, id3v23: bool) -> Result<Vec<Vec<u8>>> {
        self.each()
            .map(|tag| tag.encoded(write_options(id3v23)))
            .filter(|bytes| !bytes.as_ref().is_ok_and(Vec::is_empty))
            .collect()
    }
}

/// Hold the atoms of a fixed size as the bytes they are: lofty would write four
/// for each, and other programs would then read another number.
fn keep_integer_sizes(tag: &mut Ilst) {
    const SIZES: [([u8; 4], usize); 4] =
        [(*b"stik", 1), (*b"rtng", 1), (*b"akID", 1), (*b"tmpo", 2)];
    for atom in std::mem::take(tag) {
        let id = atom.ident().clone().into_owned();
        let size = SIZES
            .iter()
            .find(|(name, _)| id == AtomIdent::Fourcc(*name))
            .map(|(_, size)| *size);
        let number = atom.data().find_map(|data| match data {
            AtomData::SignedInteger(number) => Some(*number),
            _ => None,
        });
        if let (Some(size), Some(number)) = (size, number) {
            let data = number.to_be_bytes()[4 - size..].to_vec();
            let code = DataType::BeSignedInteger;
            tag.insert(Atom::new(id, AtomData::Unknown { code, data }));
        } else {
            tag.insert(atom);
        }
    }
}

fn write_options(id3v23: bool) -> WriteOptions {
    let mut options = WriteOptions::default();
    options.use_id3v23(id3v23);
    options
}

/// The number and the total of `3/12`, or of a number alone.
fn number_and_total(text: &str) -> (&str, Option<&str>) {
    match text.split_once('/') {
        Some((number, total)) => (number, Some(total)),
        None => (text, None),
    }
}

impl FieldTag for VorbisComments {
    fn values(&self, field: TagField) -> Vec<String> {
        let mut values: Vec<String> = vorbis_names(self, field)
            .iter()
            .map(|name| self.get_all(name).map(str::to_owned).collect::<Vec<_>>())
            .find(|values| !values.is_empty())
            .unwrap_or_default();
        if let [number] = &mut values[..]
            && !number.contains('/')
            && let Some(total) = vorbis_totals(field).iter().find_map(|name| self.get(name))
        {
            *number = format!("{number}/{total}");
        }
        values
    }

    fn set(&mut self, field: TagField, values: &[&str]) -> Result<()> {
        let names = vorbis_names(self, field);
        let totals = vorbis_totals(field);
        let is_one = |names: &[&str], key: &str| names.iter().any(|n| n.eq_ignore_ascii_case(key));
        // A song may repeat the field under each name, for different players.
        let mut used: Vec<String> = Vec::new();
        let mut totals_used: Vec<String> = Vec::new();
        let items: Vec<_> = self.take_items().collect();
        for (key, value) in items {
            let used = if is_one(names, &key) {
                &mut used
            } else if is_one(totals, &key) {
                &mut totals_used
            } else {
                self.push(key, value);
                continue;
            };
            if !used.iter().any(|name| name.eq_ignore_ascii_case(&key)) {
                used.push(key);
            }
        }
        if used.is_empty() {
            used.push(names[0].to_owned());
        }
        if totals_used.is_empty() {
            totals_used.extend(totals.first().map(|&name| name.to_owned()));
        }
        for value in values {
            let (number, total) = if totals.is_empty() {
                (*value, None)
            } else {
                number_and_total(value)
            };
            for name in &used {
                self.push(name.clone(), number.to_owned());
            }
            for name in &totals_used {
                if let Some(total) = total {
                    self.push(name.clone(), total.to_owned());
                }
            }
        }
        Ok(())
    }
}

/// The names programs give `field`, the usual one first.
fn vorbis_names(tag: &VorbisComments, field: TagField) -> &'static [&'static str] {
    match field {
        TagField::Title => &["TITLE"],
        TagField::Artist => &["ARTIST"],
        TagField::Album => &["ALBUM"],
        TagField::AlbumArtist => &["ALBUMARTIST", "ALBUM ARTIST", "ALBUM_ARTIST"],
        TagField::Genre => &["GENRE"],
        TagField::Date => &["DATE", "YEAR"],
        TagField::Track => &["TRACKNUMBER"],
        TagField::Disc => &["DISCNUMBER"],
        // ffmpeg names a comment so; beside a real one it is something else.
        TagField::Comment if tag.get("COMMENT").is_none() && tag.get("DESCRIPTION").is_some() => {
            &["DESCRIPTION"]
        }
        TagField::Comment => &["COMMENT"],
    }
}

fn vorbis_totals(field: TagField) -> &'static [&'static str] {
    match field {
        TagField::Track => &["TRACKTOTAL", "TOTALTRACKS"],
        TagField::Disc => &["DISCTOTAL", "TOTALDISCS"],
        _ => &[],
    }
}

/// `text` when ID3v2 holds all of it as a date, or the year it starts with.
fn whole_date(text: &str) -> Option<String> {
    let text = text.trim();
    let digits = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    let ends = |rest: &str| !rest.starts_with(|c: char| c.is_ascii_digit());
    let whole = text
        .parse::<Timestamp>()
        .ok()
        .filter(|date| is_storable_date(*date))
        .map(|date| date.to_string())
        .filter(|date| {
            let compact = text.len() == 8 && digits(text);
            compact || text.strip_prefix(date.as_str()).is_some_and(ends)
        });
    let date = whole.or_else(|| {
        let (year, rest) = text.split_at_checked(4)?;
        (digits(year) && ends(rest)).then(|| year.to_owned())
    });
    date.filter(|date| !date.starts_with("0000"))
}

/// The limits lofty keeps when it writes a date, and not when it reads one.
fn is_storable_date(date: Timestamp) -> bool {
    let limits = [
        (date.month, 12),
        (date.day, 31),
        (date.hour, 23),
        (date.minute, 59),
        (date.second, 59),
    ];
    limits
        .iter()
        .all(|(value, limit)| value.is_none_or(|value| value <= *limit))
}

/// ffmpeg writes a comment in a `TXXX` frame of this name.
const FFMPEG_COMMENT: &str = "comment";

fn id3v2_frame(tag: &Id3v2Tag, field: TagField) -> FrameId<'static> {
    const RELEASED: FrameId<'static> = FrameId::Valid(Cow::Borrowed("TDRL"));
    FrameId::Valid(Cow::Borrowed(match field {
        TagField::Title => "TIT2",
        TagField::Artist => "TPE1",
        TagField::Album => "TALB",
        TagField::AlbumArtist => "TPE2",
        TagField::Genre => "TCON",
        // ffprobe, and so the library, shows the release over the recording.
        TagField::Date if tag.get(&RELEASED).is_some() => "TDRL",
        TagField::Date => "TDRC",
        TagField::Track => "TRCK",
        TagField::Disc => "TPOS",
        TagField::Comment => "COMM",
    }))
}

/// The date of an ID3v2.4 tag that gives it in the frames of ID3v2.3, as some
/// programs do: a year, and a day before its month.
fn id3v23_date(tag: &Id3v2Tag) -> Option<String> {
    let text = |name| tag.get_text(&FrameId::Valid(Cow::Borrowed(name)));
    let year = text("TYER")?;
    let day_and_month = text("TDAT").and_then(|text| {
        let digits = text.len() == 4 && text.bytes().all(|byte| byte.is_ascii_digit());
        digits.then(|| text.split_at(2))
    });
    Some(match day_and_month {
        Some((day, month)) => format!("{year}-{month}-{day}"),
        None => year.to_owned(),
    })
}

impl FieldTag for Id3v2Tag {
    fn values(&self, field: TagField) -> Vec<String> {
        let id = id3v2_frame(self, field);
        match field {
            TagField::Genre => self
                .genres()
                .map_or_default(|genres| genres.map(str::to_owned).collect()),
            TagField::Date => match self.get(&id) {
                Some(Frame::Timestamp(date)) => vec![date.timestamp.to_string()],
                _ => id3v23_date(self).into_iter().collect(),
            },
            TagField::Comment => self
                .comments()
                .next()
                .map(|comment| comment.content.to_string())
                .or_else(|| self.get_user_text(FFMPEG_COMMENT).map(str::to_owned))
                .into_iter()
                .collect(),
            _ => self
                .get_texts(&id)
                .map_or_default(|texts| texts.map(str::to_owned).collect()),
        }
    }

    fn set(&mut self, field: TagField, values: &[&str]) -> Result<()> {
        let id = id3v2_frame(self, field);
        // Neither ID3v2.3 nor a comment has a way to tell two values from one.
        let separator = if self.original_version() == Id3v2Version::V3 || field == TagField::Comment
        {
            VALUE_SEPARATOR
        } else {
            "\0"
        };
        let text = values.join(separator);
        let encoding = TextEncoding::UTF8;
        if field == TagField::Comment {
            // The other comments have a description, or another language.
            let first = self.comments().next().map(|comment| comment.language);
            self.retain(|frame| match frame {
                Frame::Comment(comment) => {
                    !comment.description.is_empty() || Some(comment.language) != first
                }
                _ => true,
            });
            self.remove_user_text(FFMPEG_COMMENT);
            if !text.is_empty() {
                let language = first.unwrap_or(*b"XXX");
                self.insert(Frame::Comment(CommentFrame::new(
                    encoding, language, "", text,
                )));
            }
            return Ok(());
        }
        drop(self.remove(&id));
        if field == TagField::Date {
            for old in ["TYER", "TDAT", "TIME"] {
                drop(self.remove(&FrameId::Valid(Cow::Borrowed(old))));
            }
        }
        if text.is_empty() {
            if field == TagField::Date {
                // The other of the release and the recording would show instead.
                let other = id3v2_frame(self, field);
                drop(self.remove(&other));
            }
            return Ok(());
        }
        self.insert(if field == TagField::Date {
            let date: Timestamp = text.parse().map_err(edit_failed)?;
            Frame::Timestamp(TimestampFrame::new(id, encoding, date))
        } else {
            Frame::Text(TextInformationFrame::new(id, encoding, text))
        });
        Ok(())
    }
}

impl FieldTag for ApeTag {
    fn values(&self, field: TagField) -> Vec<String> {
        ape_names(field)
            .iter()
            .find_map(|name| self.get(name)?.text_values())
            .map_or_default(|values| values.map(str::to_owned).collect())
    }

    fn set(&mut self, field: TagField, values: &[&str]) -> Result<()> {
        let names = ape_names(field);
        let used = names.iter().filter_map(|name| Some(self.get(name)?.key()));
        let mut used: Vec<String> = used.map(str::to_owned).collect();
        if used.is_empty() {
            used.push(names[0].to_owned());
        }
        for name in used {
            self.remove(&name);
            if !values.is_empty() {
                let value = ItemValue::Text(values.join("\0"));
                self.insert(ApeItem::new(name, value).map_err(edit_failed)?);
            }
        }
        Ok(())
    }
}

fn ape_names(field: TagField) -> &'static [&'static str] {
    match field {
        TagField::Title => &["Title"],
        TagField::Artist => &["Artist"],
        TagField::Album => &["Album"],
        TagField::AlbumArtist => &["Album Artist", "AlbumArtist", "Album_Artist"],
        TagField::Genre => &["Genre"],
        TagField::Date => &["Year", "Date"],
        TagField::Track => &["Track", "TrackNumber"],
        TagField::Disc => &["Disc", "DiscNumber"],
        TagField::Comment => &["Comment"],
    }
}

fn mp4_atom(field: TagField) -> AtomIdent<'static> {
    AtomIdent::Fourcc(match field {
        TagField::Title => *b"\xa9nam",
        TagField::Artist => *b"\xa9ART",
        TagField::Album => *b"\xa9alb",
        TagField::AlbumArtist => *b"aART",
        TagField::Genre => *b"\xa9gen",
        TagField::Date => *b"\xa9day",
        TagField::Track => *b"trkn",
        TagField::Disc => *b"disk",
        TagField::Comment => *b"\xa9cmt",
    })
}

impl FieldTag for Ilst {
    fn values(&self, field: TagField) -> Vec<String> {
        let (number, total) = match field {
            TagField::Track => (self.track(), self.track_total()),
            TagField::Disc => (self.disk(), self.disk_total()),
            _ => {
                let atom = self.get(&mp4_atom(field));
                return atom
                    .into_iter()
                    .flat_map(Atom::data)
                    .filter_map(|data| match data {
                        AtomData::UTF8(text) | AtomData::UTF16(text) => Some(text.clone()),
                        _ => None,
                    })
                    .collect();
            }
        };
        match (number.unwrap_or(0), total.unwrap_or(0)) {
            (0, 0) => Vec::new(),
            (number, 0) => vec![number.to_string()],
            (number, total) => vec![format!("{number}/{total}")],
        }
    }

    fn set(&mut self, field: TagField, values: &[&str]) -> Result<()> {
        let id = mp4_atom(field);
        drop(self.remove(&id));
        if matches!(field, TagField::Track | TagField::Disc) {
            let Some(value) = values.first() else {
                return Ok(());
            };
            let (number, total) = number_and_total(value);
            let number = u32::from(number.parse::<u16>()?);
            let total = u32::from(total.unwrap_or("0").parse::<u16>()?);
            if field == TagField::Track {
                self.set_track(number);
                self.set_track_total(total);
            } else {
                self.set_disk(number);
                self.set_disk_total(total);
            }
            return Ok(());
        }
        let values = values.iter().map(|&v| AtomData::UTF8(v.to_owned()));
        if let Some(atom) = Atom::from_collection(id, values.collect()) {
            self.insert(atom);
        }
        Ok(())
    }
}

fn riff_names(field: TagField) -> &'static [&'static str] {
    match field {
        TagField::Title => &["INAM"],
        TagField::Artist => &["IART"],
        TagField::Album => &["IPRD"],
        TagField::Genre => &["IGNR"],
        TagField::Date => &["ICRD"],
        TagField::Track => &["IPRT", "ITRK"],
        TagField::Comment => &["ICMT"],
        TagField::AlbumArtist | TagField::Disc => &[],
    }
}

impl FieldTag for RiffInfoList {
    fn holds(&self, field: TagField) -> bool {
        !riff_names(field).is_empty()
    }

    fn values(&self, field: TagField) -> Vec<String> {
        let value = riff_names(field).iter().find_map(|name| self.get(name));
        value.map(str::to_owned).into_iter().collect()
    }

    fn set(&mut self, field: TagField, values: &[&str]) -> Result<()> {
        let names = riff_names(field);
        for name in names {
            self.remove(name);
        }
        if let Some(&name) = names.first()
            && !values.is_empty()
        {
            self.insert(name.to_owned(), values.join(VALUE_SEPARATOR));
        }
        Ok(())
    }
}

impl FieldTag for AiffTextChunks {
    /// ffprobe, and so the library, reads the author as no artist.
    fn holds(&self, field: TagField) -> bool {
        matches!(field, TagField::Title | TagField::Comment)
    }

    fn values(&self, field: TagField) -> Vec<String> {
        match field {
            TagField::Title => self.name.iter().cloned().collect(),
            TagField::Artist => self.author.iter().cloned().collect(),
            TagField::Comment => self.annotations.clone().unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    fn set(&mut self, field: TagField, values: &[&str]) -> Result<()> {
        let text = (!values.is_empty()).then(|| values.join(VALUE_SEPARATOR));
        match field {
            TagField::Title => self.name = text,
            TagField::Artist => self.author = text,
            TagField::Comment => {
                let notes: Vec<_> = values.iter().map(|&value| value.to_owned()).collect();
                self.annotations = (!notes.is_empty()).then_some(notes);
            }
            _ => {}
        }
        Ok(())
    }
}

/// Short copies of the fields for old players, cut to their places on saving.
impl FieldTag for Id3v1Tag {
    fn holds(&self, _field: TagField) -> bool {
        false
    }

    fn values(&self, field: TagField) -> Vec<String> {
        let value = match field {
            TagField::Title => self.title.clone(),
            TagField::Artist => self.artist.clone(),
            TagField::Album => self.album.clone(),
            TagField::Genre => self
                .genre
                .and_then(|genre| GENRES.get(usize::from(genre)))
                .map(|&genre| genre.to_owned()),
            TagField::Date => self.year.map(|year| year.to_string()),
            TagField::Track => self.track_number.map(|number| number.to_string()),
            TagField::Comment => self.comment.clone(),
            TagField::AlbumArtist | TagField::Disc => None,
        };
        // Some programs pad the fixed width with spaces.
        let value = value.map(|text| text.trim_end().to_owned());
        value.into_iter().filter(|text| !text.is_empty()).collect()
    }

    fn set(&mut self, field: TagField, values: &[&str]) -> Result<()> {
        let text = values.first().map(|&value| value.to_owned());
        match field {
            TagField::Title => self.title = text,
            TagField::Artist => self.artist = text,
            TagField::Album => self.album = text,
            TagField::Genre => {
                self.genre = text
                    .and_then(|text| GENRES.iter().position(|genre| *genre == text))
                    .and_then(|genre| genre.try_into().ok());
            }
            TagField::Date => {
                self.year = text.and_then(|text| text.get(..4)?.parse().ok());
            }
            TagField::Track => {
                self.track_number = text.and_then(|text| number_and_total(&text).0.parse().ok());
            }
            TagField::Comment => self.comment = text,
            TagField::AlbumArtist | TagField::Disc => {}
        }
        Ok(())
    }
}
