//! What a source holds, and the parts of it to convert.

use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use big_media_data::i18n::i18n;
use big_media_data::media_probe::LOCAL_INPUT_PROTOCOLS;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{Error, Result};
use crate::process::{Cancel, captured, program};

/// Players hand over the end of a file as they measured it: a part that ends
/// this close past the end, above one video frame, means "to the end".
pub(crate) const END_TOLERANCE: f64 = 0.05;
/// Bytes of ffprobe's report on one file.
const REPORT_LIMIT: usize = 8 * 1024 * 1024;
/// Parts one file may be handed over with.
const MAX_SEGMENTS: usize = 10_000;

/// What people write about a song, by FFmpeg's names. Other tags are mostly
/// the traces of a program.
const TAGS: [&str; 14] = [
    "album",
    "album_artist",
    "artist",
    "comment",
    "composer",
    "copyright",
    "date",
    "disc",
    "genre",
    "lyrics",
    "performer",
    "publisher",
    "title",
    "track",
];

/// The one of [`TAGS`] that `key` is. Lyrics name their language after it.
fn tag(key: &str) -> Option<&'static str> {
    let name = key.split_once('-').map_or(key, |(name, _)| name);
    TAGS.into_iter().find(|tag| tag.eq_ignore_ascii_case(name))
}

/// A marked part of a source, in seconds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Cut {
    /// Where it begins.
    pub start: f64,
    /// Where it ends, after `start`.
    pub stop: f64,
}

impl Cut {
    pub(crate) fn seconds(self) -> f64 {
        self.stop - self.start
    }

    /// First sample and the one after the last, at `rate`.
    pub(crate) fn samples(self, rate: u32) -> (u64, u64) {
        let sample = |seconds: f64| (seconds * f64::from(rate)).round() as u64;
        (sample(self.start), sample(self.stop))
    }

    pub(crate) fn is_valid(self) -> bool {
        self.start.is_finite()
            && self.stop.is_finite()
            && 0.0 <= self.start
            && self.start < self.stop
    }

    /// This part of a source `duration` seconds long, if it is one.
    fn within(self, duration: Option<f64>, rate: u32) -> Result<Self> {
        if !self.is_valid() {
            return Err(Error::new(i18n(
                "Every segment must have a finite end time after its start.",
            )));
        }
        let mut cut = self;
        if let Some(duration) = duration {
            if cut.start >= duration || cut.stop > duration + END_TOLERANCE {
                return Err(Error::new(i18n(
                    "A segment extends beyond the source audio. Adjust its end time.",
                )));
            }
            cut.stop = cut.stop.min(duration);
        }
        let (first, end) = cut.samples(rate);
        if first == end {
            return Err(Error::new(i18n(
                "A segment must contain at least one audio sample.",
            )));
        }
        Ok(cut)
    }
}

/// The parts in `START-END[,START-END...]`, in seconds, as a player hands them
/// over on the command line.
///
/// # Errors
///
/// Anything malformed, so a bad hand-over never converts the whole file.
pub fn parse_segments(text: &str) -> std::result::Result<Vec<Cut>, String> {
    let mut cuts = Vec::new();
    for part in text.split(',') {
        let part = part.trim();
        let cut = part
            .split_once('-')
            .and_then(|(start, stop)| {
                Some(Cut {
                    start: start.trim().parse().ok()?,
                    stop: stop.trim().parse().ok()?,
                })
            })
            .filter(|cut| cut.is_valid())
            .ok_or_else(|| format!("segment {part:?} is not START-END"))?;
        cuts.push(cut);
        if cuts.len() > MAX_SEGMENTS {
            return Err(format!("more than {MAX_SEGMENTS} segments"));
        }
    }
    Ok(cuts)
}

/// `cuts` checked against the source `media`, in the source's order unless
/// `in_marked_order`.
pub(crate) fn placed(
    cuts: &[Cut],
    media: &Media,
    stream: &Stream,
    in_marked_order: bool,
) -> Result<Vec<Cut>> {
    let mut placed = cuts
        .iter()
        .map(|cut| cut.within(media.end(stream), stream.rate))
        .collect::<Result<Vec<_>>>()?;
    if !in_marked_order {
        placed.sort_by(|one, other| one.start.total_cmp(&other.start));
    }
    Ok(placed)
}

/// What no part of `cuts`, in the order of the source, covers of a source that
/// ends at the second `end`.
#[must_use]
pub fn between(cuts: &[Cut], end: f64) -> Vec<Cut> {
    let mut rest = Vec::with_capacity(cuts.len() + 1);
    let mut from = 0.0_f64;
    let ending = Cut {
        start: end,
        stop: end,
    };
    for cut in cuts.iter().copied().chain([ending]) {
        if cut.start > from {
            rest.push(Cut {
                start: from,
                stop: cut.start,
            });
        }
        from = from.max(cut.stop);
    }
    rest
}

/// What [`between`] leaves of `media`, if anything.
pub(crate) fn rest(cuts: &[Cut], media: &Media, stream: &Stream) -> Result<Vec<Cut>> {
    let end = media.end(stream).ok_or_else(|| {
        Error::new(i18n(
            "The length of this file is unknown, so marked segments cannot be removed. Keep them instead.",
        ))
    })?;
    let mut rest = between(cuts, end);
    rest.retain(|kept| {
        let (first, after) = kept.samples(stream.rate);
        after > first
    });
    if rest.is_empty() {
        return Err(Error::new(i18n("The whole file is marked for removal.")));
    }
    Ok(rest)
}

/// What changes when a file is replaced or rewritten.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Identity {
    device: u64,
    inode: u64,
    size: u64,
    modified: (i64, i64),
}

impl Identity {
    pub(crate) fn of(path: &Path) -> std::io::Result<Self> {
        let file = std::fs::metadata(path)?;
        Ok(Self {
            device: file.dev(),
            inode: file.ino(),
            size: file.size(),
            modified: (file.mtime(), file.mtime_nsec()),
        })
    }

    /// Refuse the file at `path` unless it is the one this was read of.
    pub(crate) fn check(self, path: &Path) -> Result<()> {
        if Self::of(path).ok() == Some(self) {
            return Ok(());
        }
        Err(Error::new(i18n(
            "The source changed during conversion. No output was published; add the file again.",
        )))
    }

    pub(crate) fn has_content(self) -> bool {
        self.size > 0
    }

    /// In bytes.
    pub(crate) fn size(self) -> u64 {
        self.size
    }

    /// Whether both are one file, whatever it held each time.
    pub(crate) fn is_file(self, other: Self) -> bool {
        (self.device, self.inode) == (other.device, other.inode)
    }
}

/// The streams of a file, as ffprobe reports them.
#[derive(Debug, Clone)]
pub(crate) struct Media {
    pub(crate) streams: Vec<Stream>,
    pub(crate) chapters: usize,
    /// FFmpeg's name of the container.
    pub(crate) format: String,
    /// What the file or a sound of it says in each of [`TAGS`].
    pub(crate) tags: BTreeMap<&'static str, String>,
    /// Of the whole file, in seconds.
    pub(crate) duration: Option<f64>,
    /// The second its first picture is shown at, 0 for none.
    first_picture: f64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Kind {
    Audio,
    /// An image attached to the file.
    Cover,
    /// A picture, subtitles, fonts, data.
    Other,
}

#[derive(Debug, Clone)]
pub(crate) struct Stream {
    pub(crate) index: u32,
    pub(crate) kind: Kind,
    pub(crate) codec: String,
    pub(crate) sample_format: String,
    pub(crate) rate: u32,
    pub(crate) channels: u32,
    /// Bits of each sample, 0 when the codec does not say.
    pub(crate) bits: u32,
    /// Encoded bits of each second, where the file tells them.
    pub(crate) bitrate: Option<f64>,
    /// The tag as the file has it, empty for none.
    language: String,
    title: String,
    duration: Option<f64>,
    /// The second of the file it begins at.
    begins: f64,
}

/// An audio track of a file, for a person to choose from.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioTrack {
    /// FFmpeg's index of the stream, as [`Track::stream`](crate::Track::stream) takes it.
    pub stream: u32,
    /// FFmpeg's name of the codec.
    pub codec: String,
    /// In Hz.
    pub sample_rate: u32,
    /// How many channels it has.
    pub channels: u32,
    /// The language its tag names, as the file writes it; often empty.
    pub language: String,
    /// What the file calls it; often empty.
    pub title: String,
    /// In seconds; `None` when the file does not say.
    pub seconds: Option<f64>,
    /// The second of the file it begins at, where that is lost when FFmpeg reads
    /// it alone; else 0.
    pub later: f64,
}

/// The audio tracks of the file at `path`, which is absolute. Blocks while
/// ffprobe reads it.
///
/// # Errors
///
/// `path` is no regular file, ffprobe cannot read it or is not installed, it
/// holds no audio, or `cancel` was asked for.
pub fn audio_tracks(path: &Path, cancel: &Cancel) -> Result<Vec<AudioTrack>> {
    let tracks = Media::probe(path, cancel)?.tracks();
    if tracks.is_empty() {
        return Err(Error::new(i18n("This file has no supported audio track.")));
    }
    Ok(tracks)
}

/// ffprobe writes most numbers as text.
pub(crate) fn number<T: std::str::FromStr>(object: &Value, key: &str) -> Option<T> {
    match object.get(key)? {
        Value::String(text) => text.parse().ok(),
        Value::Number(number) => number.to_string().parse().ok(),
        _ => None,
    }
}

pub(crate) fn text<'a>(object: &'a Value, key: &str) -> &'a str {
    object.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// Whether ffprobe tells `disposition` of `stream`.
pub(crate) fn is_marked(stream: &Value, disposition: &str) -> bool {
    let mark = stream.pointer(&format!("/disposition/{disposition}"));
    mark.and_then(Value::as_i64) == Some(1)
}

pub(crate) fn seconds(object: &Value, key: &str) -> Option<f64> {
    number(object, key).filter(|seconds: &f64| seconds.is_finite())
}

impl Stream {
    pub(crate) fn is_float_pcm(&self) -> bool {
        // A lossy codec decodes to floating point too, but tells no precision.
        self.bits > 0 && matches!(self.sample_format.trim_end_matches('p'), "flt" | "dbl")
    }

    fn read(stream: &Value, origin: f64) -> Option<Self> {
        let field = |key| text(stream, key).to_owned();
        let named = |tag| {
            let name = stream.pointer(tag).and_then(Value::as_str);
            name.unwrap_or_default().to_owned()
        };
        let kind = match text(stream, "codec_type") {
            "audio" => Kind::Audio,
            _ if is_marked(stream, "attached_pic") => Kind::Cover,
            _ => Kind::Other,
        };
        let codec = field("codec_name");
        let is_linear = codec
            .strip_prefix("pcm_")
            .is_some_and(|kind| kind.starts_with(['s', 'u', 'f', 'd', 'b']) && kind != "sga");
        // Of any other codec `bits_per_sample` is the size of its codes.
        let bits = number(stream, "bits_per_raw_sample")
            .filter(|&bits| bits > 0)
            .or_else(|| number(stream, "bits_per_sample").filter(|_| is_linear));
        // Matroska programs write it in a tag, some with a language after it.
        let tags = stream.get("tags").and_then(Value::as_object);
        let told = tags
            .into_iter()
            .flatten()
            .find(|(name, _)| name.starts_with("BPS"));
        let told = told.and_then(|(_, bits)| bits.as_str()?.parse().ok());
        Some(Self {
            index: number(stream, "index")?,
            kind,
            codec,
            sample_format: field("sample_fmt"),
            rate: number(stream, "sample_rate").unwrap_or(0),
            channels: number(stream, "channels").unwrap_or(0),
            bits: bits.unwrap_or(0),
            bitrate: number(stream, "bit_rate")
                .or(told)
                .filter(|&bits: &f64| bits.is_finite() && bits > 0.0),
            language: named("/tags/language"),
            title: named("/tags/title"),
            duration: seconds(stream, "duration").filter(|&seconds| seconds > 0.0),
            begins: seconds(stream, "start_time").map_or(0.0, |begins| begins - origin),
        })
    }
}

/// Refuse what is no regular file: reading a pipe or a device could wait
/// forever.
pub(crate) fn check_is_file(path: &Path) -> Result<()> {
    let metadata = std::fs::metadata(path).map_err(|error| Error::reading(path, error))?;
    if metadata.is_file() {
        return Ok(());
    }
    Err(Error::new(if metadata.is_dir() {
        i18n("Folders cannot be added. Add the files inside them.")
    } else {
        i18n("Select a valid local media file.")
    }))
}

impl Media {
    /// Ask ffprobe about the file at `path`, which is absolute.
    pub(crate) fn probe(path: &Path, cancel: &Cancel) -> Result<Self> {
        Self::read(&report(path, cancel)?)
    }

    pub(crate) fn read(report: &Value) -> Result<Self> {
        let streams = report.get("streams").and_then(Value::as_array);
        let streams = streams
            .ok_or_else(|| Error::new(i18n("FFprobe returned incomplete media information.")))?;
        let format = report.get("format").unwrap_or(&Value::Null);
        // FFmpeg counts the time of everything from here.
        let origin = seconds(format, "start_time").unwrap_or(0.0);
        let stream = |stream| Stream::read(stream, origin);
        let mut pictures = streams
            .iter()
            .filter(|stream| stream.get("codec_type").is_some_and(|kind| kind == "video"))
            .filter_map(|stream| seconds(stream, "start_time"));
        Ok(Self {
            streams: streams.iter().filter_map(stream).collect(),
            chapters: report
                .get("chapters")
                .and_then(Value::as_array)
                .map_or(0, Vec::len),
            format: text(format, "format_name").to_owned(),
            tags: streams
                .iter()
                .filter(|stream| stream.get("codec_type").is_some_and(|kind| kind == "audio"))
                .chain([format])
                .filter_map(|part| part.get("tags")?.as_object())
                .flatten()
                .filter_map(|(key, value)| Some((tag(key)?, value.as_str()?.to_owned())))
                .collect(),
            duration: seconds(format, "duration").filter(|&seconds| seconds > 0.0),
            first_picture: pictures.next().map_or(0.0, |picture| picture - origin),
        })
    }

    /// The audio streams FFmpeg can decode, for a person to choose from.
    pub(crate) fn tracks(&self) -> Vec<AudioTrack> {
        self.sounds()
            .map(|stream| AudioTrack {
                stream: stream.index,
                codec: stream.codec.clone(),
                sample_rate: stream.rate,
                channels: stream.channels,
                language: stream.language.clone(),
                title: stream.title.clone(),
                seconds: stream.duration.or(self.duration),
                later: self.offset([stream.index], 0.0),
            })
            .collect()
    }

    /// The audio streams FFmpeg can decode.
    fn sounds(&self) -> impl Iterator<Item = &Stream> {
        self.streams
            .iter()
            .filter(|stream| stream.kind == Kind::Audio && stream.rate > 0 && stream.channels > 0)
    }

    /// The audio stream `index`, or the first one: FFmpeg by itself takes the
    /// one with the most channels.
    pub(crate) fn audio(&self, index: Option<u32>) -> Result<&Stream> {
        self.sounds()
            .find(|stream| index.is_none_or(|index| stream.index == index))
            .ok_or_else(|| Error::new(i18n("This file does not contain the selected audio track.")))
    }

    /// Length of `stream` in seconds, 0 when unknown.
    pub(crate) fn seconds(&self, stream: &Stream) -> f64 {
        stream.duration.or(self.duration).unwrap_or(0.0)
    }

    /// Whether it is of the kinds that televisions and discs have, whose clock may
    /// start anew, so that FFmpeg takes the start of the streams it reads as that of
    /// the file.
    fn restarts_its_clock(&self) -> bool {
        matches!(self.format.as_str(), "mpegts" | "mpeg" | "ogg")
    }

    /// The seconds `-itsoffset` has to add where FFmpeg reads only the streams
    /// `read`, from the second `from` on, for them to keep the time they have in the
    /// file.
    pub(crate) fn offset(&self, read: impl IntoIterator<Item = u32>, from: f64) -> f64 {
        if !self.restarts_its_clock() {
            return 0.0;
        }
        let begins = read.into_iter().filter_map(|index| {
            let stream = self.streams.iter().find(|stream| stream.index == index);
            stream.map(|stream| stream.begins)
        });
        let first = begins.min_by(f64::total_cmp);
        first.map_or(0.0, |first| (first - from).max(0.0))
    }

    /// [`AudioTrack::later`] of the stream FFmpeg calls `name`, as `1` or `a:0`.
    pub(crate) fn later(&self, name: &str) -> f64 {
        let index = match name.strip_prefix("a:") {
            Some(place) => {
                let mut sounds = self.streams.iter().filter(|it| it.kind == Kind::Audio);
                let place = place.parse().ok();
                place.and_then(|place| sounds.nth(place)).map(|it| it.index)
            }
            None => name.parse().ok(),
        };
        self.offset(index, 0.0)
    }

    /// Where to start reading for the sound since `from`: FFmpeg goes to the key frame
    /// of a picture, and before the first of them it would leave out all until that.
    pub(crate) fn sought(&self, from: f64) -> f64 {
        if from <= self.first_picture {
            0.0
        } else {
            from
        }
    }

    /// The last moment a part can end at. Players measure the whole file,
    /// which may outlast the sound.
    fn end(&self, stream: &Stream) -> Option<f64> {
        match (stream.duration, self.duration) {
            (Some(sound), Some(file)) => Some(sound.max(file)),
            (sound, file) => sound.or(file),
        }
    }

    /// Whether the file holds more than sound and its images.
    pub(crate) fn has_other_streams(&self) -> bool {
        self.streams.iter().any(|stream| stream.kind == Kind::Other)
    }

    /// The images attached to the file.
    pub(crate) fn images(&self) -> impl Iterator<Item = &Stream> {
        self.streams
            .iter()
            .filter(|stream| stream.kind == Kind::Cover)
    }
}

impl Stream {
    /// Whether FFmpeg can copy this image into another file.
    pub(crate) fn is_common_image(&self) -> bool {
        matches!(self.codec.as_str(), "mjpeg" | "png")
    }
}

/// What ffprobe says of the regular file at `path`, which is absolute.
pub(crate) fn report(path: &Path, cancel: &Cancel) -> Result<Value> {
    check_is_file(path)?;
    ffprobe(path, &[], cancel).map_err(|error| match error {
        Error::Cancelled => error,
        Error::Failed { details, .. } => Error::with_details(
            i18n("The media file could not be read. It may be damaged or unsupported."),
            details,
        ),
    })
}

/// What ffprobe says of the file at `path`, asked with `arguments` as well.
pub(crate) fn ffprobe(path: &Path, arguments: &[&str], cancel: &Cancel) -> Result<Value> {
    let mut command = program("ffprobe")?;
    command
        .args(LOCAL_INPUT_PROTOCOLS)
        .args(["-v", "error", "-print_format", "json"])
        .args(["-show_format", "-show_streams", "-show_chapters"])
        .args(arguments)
        .arg("-i")
        .arg(path);
    let report = captured(cancel, command, REPORT_LIMIT)?;
    serde_json::from_slice(&report).map_err(|error| {
        Error::with_details(
            i18n("FFprobe returned incomplete media information."),
            error.to_string(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn media(duration: f64) -> Media {
        let report = serde_json::json!({
            "streams": [{
                "index": 0, "codec_type": "audio", "codec_name": "flac",
                "sample_rate": "48000", "channels": 1,
            }],
            "format": { "duration": duration.to_string(), "start_time": "0.000000" },
        });
        Media::read(&report).unwrap()
    }

    fn cut(start: f64, stop: f64) -> Cut {
        Cut { start, stop }
    }

    fn placed_in(duration: f64, cuts: &[Cut]) -> Result<Vec<Cut>> {
        let media = media(duration);
        placed(cuts, &media, media.audio(None).unwrap(), false)
    }

    #[test]
    fn segments_keep_the_order_given() {
        assert_eq!(
            parse_segments("10-12.25, 1.5-3").unwrap(),
            [cut(10.0, 12.25), cut(1.5, 3.0)]
        );
    }

    #[test]
    fn malformed_segments_are_refused() {
        for text in [
            "", "5", "3-1", "2-2", "-1-4", "a-b", "1-inf", "nan-3", "1-2,",
        ] {
            assert!(parse_segments(text).is_err(), "{text}");
        }
        let many = vec!["1-2"; MAX_SEGMENTS + 1].join(",");
        assert!(parse_segments(&many).is_err());
    }

    #[test]
    fn a_part_ends_within_the_source() {
        let duration = 12.345_678_9;
        let end = placed_in(duration, &[cut(10.0, 12.346)]).unwrap();
        assert_eq!(end, [cut(10.0, duration)]);
        for refused in [cut(10.0, 12.5), cut(13.0, 14.0), cut(5.0, 5.000_001)] {
            assert!(placed_in(duration, &[refused]).is_err(), "{refused:?}");
        }
    }

    #[test]
    fn removal_keeps_what_lies_between() {
        let media = media(10.0);
        let rest_of = |cuts: &[Cut]| rest(cuts, &media, media.audio(None).unwrap());
        let overlapping = [cut(0.0, 2.0), cut(3.0, 6.0), cut(4.0, 5.0)];
        assert_eq!(
            rest_of(&overlapping).unwrap(),
            [cut(2.0, 3.0), cut(6.0, 10.0)]
        );
        assert!(rest_of(&[cut(0.0, 5.0), cut(5.0, 10.0)]).is_err());
    }
}
