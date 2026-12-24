//! What a source holds, and the parts of it to convert.

use std::os::unix::fs::MetadataExt;
use std::path::Path;

use big_media_data::i18n::i18n;
use big_media_data::media_probe::LOCAL_INPUT_PROTOCOLS;
use serde_json::Value;

use crate::error::{Error, Result};
use crate::process::{Cancel, captured, program};

/// Players hand over the end of a file as they measured it: a part that ends
/// this close past the end, above one video frame, means "to the end".
const END_TOLERANCE: f64 = 0.05;
/// Bytes of ffprobe's report on one file.
const REPORT_LIMIT: usize = 8 * 1024 * 1024;
/// Parts one file may be handed over with.
const MAX_SEGMENTS: usize = 10_000;

/// A marked part of a source, in seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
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

    fn is_valid(self) -> bool {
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

/// What no part of `cuts`, in order, covers.
pub(crate) fn rest(cuts: &[Cut], media: &Media, stream: &Stream) -> Result<Vec<Cut>> {
    let end = media.end(stream).ok_or_else(|| {
        Error::new(i18n(
            "The length of this file is unknown, so marked segments cannot be removed. Keep them instead.",
        ))
    })?;
    let mut rest = Vec::with_capacity(cuts.len() + 1);
    let mut from = 0.0_f64;
    let ending = Cut {
        start: end,
        stop: end,
    };
    for cut in cuts.iter().copied().chain([ending]) {
        let kept = Cut {
            start: from,
            stop: cut.start,
        };
        let (first, after) = kept.samples(stream.rate);
        if after > first {
            rest.push(kept);
        }
        from = from.max(cut.stop);
    }
    if rest.is_empty() {
        return Err(Error::new(i18n("The whole file is marked for removal.")));
    }
    Ok(rest)
}

/// What changes when a file is replaced or rewritten.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

    pub(crate) fn has_content(self) -> bool {
        self.size > 0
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
    start: f64,
    duration: Option<f64>,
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
    start: Option<f64>,
    duration: Option<f64>,
}

/// ffprobe writes most numbers as text.
fn number<T: std::str::FromStr>(object: &Value, key: &str) -> Option<T> {
    match object.get(key)? {
        Value::String(text) => text.parse().ok(),
        Value::Number(number) => number.to_string().parse().ok(),
        _ => None,
    }
}

fn seconds(object: &Value, key: &str) -> Option<f64> {
    number(object, key).filter(|seconds: &f64| seconds.is_finite())
}

impl Stream {
    pub(crate) fn is_float_pcm(&self) -> bool {
        // A lossy codec decodes to floating point too, but tells no precision.
        self.bits > 0 && matches!(self.sample_format.trim_end_matches('p'), "flt" | "dbl")
    }

    fn read(stream: &Value) -> Option<Self> {
        let field = |key| {
            stream
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let cover = stream
            .pointer("/disposition/attached_pic")
            .and_then(Value::as_i64)
            == Some(1);
        let kind = match field("codec_type").as_str() {
            "audio" => Kind::Audio,
            _ if cover => Kind::Cover,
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
        Some(Self {
            index: number(stream, "index")?,
            kind,
            codec,
            sample_format: field("sample_fmt"),
            rate: number(stream, "sample_rate").unwrap_or(0),
            channels: number(stream, "channels").unwrap_or(0),
            bits: bits.unwrap_or(0),
            start: seconds(stream, "start_time"),
            duration: seconds(stream, "duration").filter(|&seconds| seconds > 0.0),
        })
    }
}

impl Media {
    /// Ask ffprobe about the file at `path`, which is absolute.
    pub(crate) fn probe(path: &Path, cancel: &Cancel) -> Result<Self> {
        // Reading a pipe or a device could wait forever.
        if !std::fs::metadata(path)?.is_file() {
            return Err(Error::new(i18n("Select a valid local media file.")));
        }
        let report = ffprobe(path, &[], cancel).map_err(|error| match error {
            Error::Cancelled => error,
            Error::Failed { details, .. } => Error::with_details(
                i18n("The media file could not be read. It may be damaged or unsupported."),
                details,
            ),
        })?;
        Self::read(&report)
    }

    pub(crate) fn read(report: &Value) -> Result<Self> {
        let streams = report.get("streams").and_then(Value::as_array);
        let streams = streams
            .ok_or_else(|| Error::new(i18n("FFprobe returned incomplete media information.")))?;
        let format = report.get("format").unwrap_or(&Value::Null);
        Ok(Self {
            streams: streams.iter().filter_map(Stream::read).collect(),
            chapters: report
                .get("chapters")
                .and_then(Value::as_array)
                .map_or(0, Vec::len),
            format: format
                .get("format_name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            start: seconds(format, "start_time").unwrap_or(0.0),
            duration: seconds(format, "duration").filter(|&seconds| seconds > 0.0),
        })
    }

    /// The audio stream `index`, or the first one: FFmpeg by itself takes the
    /// one with the most channels.
    pub(crate) fn audio(&self, index: Option<u32>) -> Result<&Stream> {
        self.streams
            .iter()
            .filter(|stream| stream.kind == Kind::Audio && stream.rate > 0 && stream.channels > 0)
            .find(|stream| index.is_none_or(|index| stream.index == index))
            .ok_or_else(|| Error::new(i18n("This file does not contain the selected audio track.")))
    }

    /// Length of `stream` in seconds, 0 when unknown.
    pub(crate) fn seconds(&self, stream: &Stream) -> f64 {
        stream.duration.or(self.duration).unwrap_or(0.0)
    }

    /// The last moment a part can end at. Players measure the whole file,
    /// which may outlast the sound.
    fn end(&self, stream: &Stream) -> Option<f64> {
        match (stream.duration, self.duration) {
            (Some(sound), Some(file)) => Some(sound.max(file)),
            (sound, file) => sound.or(file),
        }
    }

    /// How long after the start of the file `stream` begins, in seconds.
    pub(crate) fn delay(&self, stream: &Stream) -> f64 {
        (stream.start.unwrap_or(self.start) - self.start).max(0.0)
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
