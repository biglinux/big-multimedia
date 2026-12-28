//! Parts of a video in a new file with its picture as it was: what lies between
//! two key frames is copied, and only the frames from a cut to the next key
//! frame are encoded again.
//!
//! Every time here is a tick of the stream's own time base, as the file has it,
//! so a frame is chosen by its exact time stamp and never by a rounded second.

mod look;
mod parameters;
mod save;

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use big_media_data::i18n::i18n;
use big_media_data::media_probe::LOCAL_INPUT_PROTOCOLS;
use big_media_data::staging::{StagedFile, staging_prefix};
use big_media_engines::media_files::extension;
use serde_json::Value;

use self::look::Look;
use self::save::{ENCODING_WEIGHT, Saving};
use crate::error::{Error, Result};
use crate::media::{Cut, END_TOLERANCE, Identity, check_is_file, ffprobe, number, seconds};
use crate::news::Step;
use crate::output::publish;
use crate::process::{Cancel, Tell};
use crate::sequence::Sequence;

/// Where the parts of a video begin and end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ends {
    /// At the frames chosen; the frames up to a key frame are encoded again.
    Exact,
    /// At the key frames around each part, so everything is copied.
    KeyFrames,
}

/// Why a video cannot be cut by copying it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Obstacle {
    /// The picture has a codec whose pieces cannot be joined.
    Picture,
    /// A sound track has one.
    Sound,
    /// Each frame is two fields.
    Interlaced,
    /// The picture carries Dolby Vision, which the encoded frames would lack.
    DolbyVision,
    /// There is no key frame to use, or a frame has no time stamp.
    KeyFrames,
}

/// What a file made of parts does not take from its source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LeftOut {
    /// Subtitle tracks.
    Subtitles,
    /// The names of chapters.
    Chapters,
    /// Images, fonts, data and further pictures.
    Other,
}

/// A cut that was looked into and can be saved.
#[derive(Debug, Clone)]
pub struct VideoCut {
    path: PathBuf,
    identity: Identity,
    source: Source,
    stretches: Vec<Stretch>,
    left_out: BTreeSet<LeftOut>,
}

/// Which tracks of a source its pieces hold.
#[derive(Clone, Copy)]
enum Taken<'a> {
    All,
    /// The picture and the sounds of these streams.
    Picture(&'a [u32]),
}

impl Taken<'_> {
    fn has(self, sound: Option<u32>) -> bool {
        match self {
            Self::All => true,
            Self::Picture(sounds) => sound.is_some_and(|sound| sounds.contains(&sound)),
        }
    }
}

/// The pieces of a cut, not yet joined, as FFmpeg's lists of them.
pub(crate) struct Pieces {
    pub(crate) picture: PathBuf,
    pub(crate) pictures: Sequence,
    pub(crate) sounds: Vec<SoundPieces>,
}

/// The pieces of the sound at `stream` of the source, heard from the second
/// `begins`.
pub(crate) struct SoundPieces {
    pub(crate) stream: u32,
    pub(crate) list: PathBuf,
    pub(crate) begins: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct TimeBase {
    numerator: i64,
    denominator: i64,
}

impl TimeBase {
    fn read(stream: &Value) -> Option<Self> {
        let (numerator, denominator) = stream.get("time_base")?.as_str()?.split_once('/')?;
        let base = Self {
            numerator: numerator.parse().ok()?,
            denominator: denominator.parse().ok()?,
        };
        (base.numerator > 0 && base.denominator > 0).then_some(base)
    }

    fn seconds(self, ticks: i64) -> f64 {
        ticks as f64 * self.numerator as f64 / self.denominator as f64
    }

    fn ticks(self, seconds: f64) -> i64 {
        (seconds * self.denominator as f64 / self.numerator as f64).round() as i64
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Codec {
    H264,
    Hevc,
    /// Copied only, and every frame is a key frame.
    Whole,
    /// Copied only: AV1, VP9, MPEG-2, MPEG-4 part 2.
    Other,
}

impl Codec {
    fn of(name: &str) -> Option<Self> {
        Some(match name {
            "h264" => Self::H264,
            "hevc" => Self::Hevc,
            _ if is_whole_frames(name) => Self::Whole,
            "av1" | "vp9" | "mpeg2video" | "mpeg4" => Self::Other,
            _ => return None,
        })
    }

    /// The container of a piece: MP4 has no name for most of the whole frames.
    fn container(self) -> &'static str {
        match self {
            Self::Whole => "mov",
            Self::H264 | Self::Hevc | Self::Other => "mp4",
        }
    }

    /// Puts the parameter sets before each key frame, since the encoded frames
    /// have others than the copied ones.
    fn filter(self) -> &'static str {
        match self {
            Self::H264 => "h264_mp4toannexb,",
            Self::Hevc => "hevc_mp4toannexb,",
            Self::Whole | Self::Other => "",
        }
    }

    /// Keeps those parameter sets in an MP4 or MOV file. Under the name `hvc1`,
    /// which phones give HEVC, FFmpeg takes them out of the picture.
    fn name(self) -> &'static [&'static str] {
        match self {
            Self::Hevc => &["-tag:v", "hev1"],
            Self::H264 | Self::Whole | Self::Other => &[],
        }
    }

    /// Encodes frames that can stand among the copied ones.
    fn encoder(self) -> Option<&'static [&'static str]> {
        Some(match self {
            // An id of its own keeps these parameter sets apart from the source's.
            Self::H264 => &["libx264", "-x264-params", "sps-id=7"],
            Self::Hevc => &["libx265", "-x265-params", "log-level=error"],
            Self::Whole | Self::Other => return None,
        })
    }
}

/// Whether `codec` makes every frame a key frame.
pub(crate) fn is_whole_frames(codec: &str) -> bool {
    matches!(codec, "mjpeg" | "prores" | "dnxhd" | "dvvideo")
}

#[derive(Debug, Clone)]
struct Track {
    index: u32,
    base: TimeBase,
    /// The codec of sound that loses nothing when it is encoded again, so it is
    /// cut between any two samples.
    samples: Option<String>,
}

#[derive(Debug, Clone)]
struct Source {
    picture: Track,
    codec: Codec,
    pixels: String,
    /// Frames the decoder holds back, by the container.
    reordered: i64,
    sounds: Vec<Track>,
    /// The time stamp a player shows as zero, in seconds.
    origin: f64,
    /// The file as wanted: `mp4`, `mov`, `mkv` or `webm`.
    extension: &'static str,
}

/// A packet as the file has it, in the order of the file.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Packet {
    stream: u32,
    shown: i64,
    decoded: Option<i64>,
    lasts: i64,
    is_key: bool,
}

/// Frames shown from the tick `from` until `to`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Span {
    from: i64,
    to: i64,
}

/// Frames encoded again.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Encoded {
    span: Span,
    /// The key frame their decoding starts at. FFmpeg can land beside it in a
    /// file without an index and would tell of frames it cannot decode.
    key: i64,
    frames: u64,
}

/// Frames copied from the key frame at the start of `span`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Copied {
    span: Span,
    /// When the first of them is decoded.
    decoded: i64,
    /// When the key frame after them is, where the part does not end the file.
    decoded_until: Option<i64>,
}

impl Copied {
    fn delay(self) -> i64 {
        self.span.from - self.decoded
    }

    /// The time each frame is decoded at in a piece that starts at zero, `delay`
    /// before the first is shown.
    ///
    /// Before a key frame of an open group come frames shown after the piece
    /// ends, so the piece takes longer to decode than to show. Its times are
    /// drawn together, or they would run into those of the next piece.
    fn decoding(self, delay: i64) -> String {
        let start = self.decoded;
        let shown = self.span.to - self.span.from;
        match self.decoded_until.map(|until| until - start) {
            Some(taken) if taken > shown => {
                format!("floor((DTS-({start}))*{shown}/{taken})-{delay}")
            }
            _ => format!("DTS-({start})-{delay}"),
        }
    }
}

/// One part: what is encoded before the copied frames, those, and after.
#[derive(Debug, Clone, PartialEq)]
struct Stretch {
    head: Option<Encoded>,
    copied: Option<Copied>,
    tail: Option<Encoded>,
    /// For each sound of [`Source::sounds`], what is copied and the second of
    /// the output it begins at.
    sounds: Vec<Option<(Span, f64)>>,
}

impl Stretch {
    fn span(&self) -> Option<Span> {
        let spans = [
            self.head.map(|head| head.span),
            self.copied.map(|copied| copied.span),
            self.tail.map(|tail| tail.span),
        ];
        let mut spans = spans.into_iter().flatten();
        let first = spans.next()?;
        Some(Span {
            from: first.from,
            to: spans.last().map_or(first.to, |last| last.to),
        })
    }
}

type Found<T> = std::result::Result<T, Obstacle>;

/// Look into keeping `kept`, in seconds and in the order of the source, of the
/// video at `path`, which is absolute. Blocks while the packets around each cut
/// are read.
///
/// # Errors
///
/// `path` cannot be read, a part lies outside the video, or `cancel` was asked
/// for. That the video cannot be cut by copying is no error but an
/// [`Obstacle`].
pub fn plan_video_cut(
    path: &Path,
    kept: &[Cut],
    ends: Ends,
    cancel: &Cancel,
) -> Result<std::result::Result<VideoCut, Obstacle>> {
    check_is_file(path)?;
    let is_ordered = kept.windows(2).all(|two| two[0].stop <= two[1].start);
    if kept.is_empty() || !is_ordered || !kept.iter().all(|cut| cut.is_valid()) {
        return Err(Error::new(i18n(
            "Every segment must have a finite end time after its start.",
        )));
    }
    plan(path, kept, ends, Taken::All, cancel)
}

/// Look into keeping the picture and the `sounds` of `kept`, valid parts of the
/// video at `path` in any order, at the frames chosen.
pub(crate) fn plan_picture_cut(
    path: &Path,
    kept: &[Cut],
    sounds: &[u32],
    cancel: &Cancel,
) -> Result<std::result::Result<VideoCut, Obstacle>> {
    plan(path, kept, Ends::Exact, Taken::Picture(sounds), cancel)
}

fn plan(
    path: &Path,
    kept: &[Cut],
    ends: Ends,
    taken: Taken<'_>,
    cancel: &Cancel,
) -> Result<std::result::Result<VideoCut, Obstacle>> {
    let identity = Identity::of(path)?;
    let report = ffprobe(path, &[], cancel)?;
    let (source, left_out) = match Source::read(path, &report, ends, taken) {
        Ok(read) => read,
        Err(obstacle) => return Ok(Err(obstacle)),
    };
    let length = report
        .pointer("/format")
        .and_then(|format| seconds(format, "duration"));
    let kept = within(kept, length)?;
    let look = Look {
        path,
        source: &source,
        cancel,
    };
    let found = match ends {
        Ends::Exact => look.exact(&kept)?,
        Ends::KeyFrames => look.widened(&kept)?,
    };
    let found = match found {
        Ok(found) => found,
        Err(obstacle) => return Ok(Err(obstacle)),
    };
    let is_encoded = |(one, _): &(Stretch, _)| one.head.is_some() || one.tail.is_some();
    if source.codec.encoder().is_none() && found.iter().any(is_encoded) {
        return Ok(Err(Obstacle::Picture));
    }
    let base = source.picture.base;
    let mut stretches = Vec::with_capacity(found.len());
    let mut length = 0.0;
    let mut heard = vec![0.0; source.sounds.len()];
    for (mut stretch, around) in found {
        let Some(span) = stretch.span() else {
            return Ok(Err(Obstacle::KeyFrames));
        };
        let wanted = Cut {
            start: base.seconds(span.from),
            stop: base.seconds(span.to),
        };
        stretch.sounds = source
            .sounds
            .iter()
            .zip(&mut heard)
            .map(|(track, heard)| heard_in(&around, track, wanted, length, heard))
            .collect();
        length += wanted.seconds();
        stretches.push(stretch);
    }
    Ok(Ok(VideoCut {
        path: path.to_owned(),
        identity,
        source,
        stretches,
        left_out,
    }))
}

/// `kept` ending with a source `length` seconds long, whose end a player may
/// have rounded.
fn within(kept: &[Cut], length: Option<f64>) -> Result<Vec<Cut>> {
    let Some(length) = length else {
        return Ok(kept.to_vec());
    };
    let cuts = kept.iter().map(|&cut| {
        if cut.start >= length || cut.stop > length + END_TOLERANCE {
            return Err(outside());
        }
        Ok(Cut {
            stop: cut.stop.min(length),
            ..cut
        })
    });
    cuts.collect()
}

fn outside() -> Error {
    Error::new(i18n(
        "A segment extends beyond the end of the video. Adjust its end time.",
    ))
}

/// The packets of `track` to copy for the part `wanted`, which the output shows
/// from the second `shown`; `heard` is where the sound before it ends.
///
/// Packets have a length of their own, so sound follows sound without a gap and
/// is off its picture by half a packet at most, however many parts there are.
fn heard_in(
    around: &[Packet],
    track: &Track,
    wanted: Cut,
    shown: f64,
    heard: &mut f64,
) -> Option<(Span, f64)> {
    let packets = || around.iter().filter(|packet| packet.stream == track.index);
    let at = |ticks| track.base.seconds(ticks);
    if track.samples.is_some() {
        let first = packets().map(|packet| packet.shown).min()?;
        let last = packets().map(|packet| packet.shown + packet.lasts).max()?;
        let span = Span {
            from: track.base.ticks(wanted.start).max(first),
            to: track.base.ticks(wanted.stop).min(last),
        };
        let begins = shown + at(span.from) - wanted.start;
        *heard = begins + at(span.to - span.from);
        return (span.to > span.from).then_some((span, begins.max(0.0)));
    }
    let start = wanted.start + (*heard - shown);
    let nearest = |time: f64, of: fn(&Packet) -> i64| {
        packets().min_by(|one, other| {
            let distance = |packet| (at(of(packet)) - time).abs();
            distance(one).total_cmp(&distance(other))
        })
    };
    let first = nearest(start, |packet| packet.shown)?;
    let last = nearest(wanted.stop, |packet| packet.shown + packet.lasts)?;
    let span = Span {
        from: first.shown,
        to: last.shown + last.lasts,
    };
    if span.to <= span.from {
        return None;
    }
    // Sound that begins later than its picture stays late.
    let silence = at(first.shown) - start;
    let begins = if silence > at(first.lasts) {
        *heard + silence
    } else {
        *heard
    };
    *heard = begins + at(span.to - span.from);
    Some((span, begins))
}

impl Source {
    fn read(
        path: &Path,
        report: &Value,
        ends: Ends,
        taken: Taken<'_>,
    ) -> Found<(Self, BTreeSet<LeftOut>)> {
        let text = |stream: &Value, key: &str| {
            let text = stream.get(key).and_then(Value::as_str);
            text.unwrap_or_default().to_owned()
        };
        let mut picture = None;
        let mut sounds = Vec::new();
        let mut left_out = BTreeSet::new();
        let streams = report.get("streams").and_then(Value::as_array);
        for stream in streams.into_iter().flatten() {
            let is_image = stream
                .pointer("/disposition/attached_pic")
                .and_then(Value::as_i64)
                == Some(1);
            let track = number(stream, "index")
                .zip(TimeBase::read(stream))
                .map(|(index, base)| Track {
                    index,
                    base,
                    samples: None,
                });
            match text(stream, "codec_type").as_str() {
                "video" if !is_image && picture.is_none() => {
                    picture = Some((stream, track.ok_or(Obstacle::Picture)?));
                }
                "audio" if taken.has(number(stream, "index")) => {
                    let codec = text(stream, "codec_name");
                    // The order of bytes on a disc is in its own files alone.
                    let is_samples = codec.starts_with("pcm_")
                        && !matches!(codec.as_str(), "pcm_bluray" | "pcm_dvd");
                    if !is_samples && !is_copied_sound(&codec) {
                        return Err(Obstacle::Sound);
                    }
                    sounds.push(Track {
                        samples: is_samples.then_some(codec),
                        ..track.ok_or(Obstacle::Sound)?
                    });
                }
                "subtitle" => {
                    left_out.insert(LeftOut::Subtitles);
                }
                _ => {
                    left_out.insert(LeftOut::Other);
                }
            }
        }
        let (stream, picture) = picture.ok_or(Obstacle::Picture)?;
        let codec = Codec::of(&text(stream, "codec_name")).ok_or(Obstacle::Picture)?;
        if ends == Ends::Exact && codec.encoder().is_some() {
            let sides = stream.get("side_data_list").and_then(Value::as_array);
            let has_dolby = |side: &Value| text(side, "side_data_type").contains("DOVI");
            if sides.into_iter().flatten().any(has_dolby) {
                return Err(Obstacle::DolbyVision);
            }
            if !matches!(
                text(stream, "field_order").as_str(),
                "" | "unknown" | "progressive"
            ) {
                return Err(Obstacle::Interlaced);
            }
        }
        let chapters = report.get("chapters").and_then(Value::as_array);
        if chapters.is_some_and(|chapters| !chapters.is_empty()) {
            left_out.insert(LeftOut::Chapters);
        }
        let format = report.get("format").unwrap_or(&Value::Null);
        // Few programs know PCM in an MP4 file.
        let needs_mov = codec == Codec::Whole || sounds.iter().any(|one| one.samples.is_some());
        let source = Self {
            picture,
            codec,
            pixels: text(stream, "pix_fmt"),
            reordered: number(stream, "has_b_frames").unwrap_or(0),
            sounds,
            origin: seconds(format, "start_time").unwrap_or(0.0),
            extension: match (text(format, "format_name"), extension(path).as_deref()) {
                (name, Some("webm")) if name.starts_with("matroska") => "webm",
                (name, _) if name.starts_with("matroska") => "mkv",
                (name, Some("mov")) if name.starts_with("mov") => "mov",
                (name, _) if !name.starts_with("mov") && needs_mov => "mov",
                _ => "mp4",
            },
        };
        Ok((source, left_out))
    }
}

/// Whether each packet of the codec decodes by itself, or settles within the
/// next one.
pub(crate) fn is_copied_sound(codec: &str) -> bool {
    matches!(
        codec,
        "aac" | "ac3" | "eac3" | "opus" | "flac" | "alac" | "mp2"
    )
}

/// Open the source from a second before `from` for `length` seconds after it,
/// keeping its time stamps.
fn open(command: &mut Command, path: &Path, source: &Source, from: f64, length: f64) {
    // By itself FFmpeg would drop what comes before the second sought, counted
    // from the start of the file though the seek is not.
    command.args(["-copyts", "-noautorotate", "-noaccurate_seek"]);
    let mut length = length + 2.0;
    if from - 1.0 > source.origin {
        command.args(["-seek_timestamp", "1", "-ss", &format!("{:.6}", from - 1.0)]);
    } else {
        length += from - source.origin;
    }
    command
        .args(["-t", &format!("{length:.6}")])
        .args(LOCAL_INPUT_PROTOCOLS)
        .arg("-i")
        .arg(path);
}

impl VideoCut {
    /// The parts as the new file has them, in seconds of the source. With
    /// [`Ends::KeyFrames`] they are longer than asked for, and those that meet
    /// are one.
    #[must_use]
    pub fn parts(&self) -> Vec<Cut> {
        let base = self.source.picture.base;
        let at = |ticks| (base.seconds(ticks) - self.source.origin).max(0.0);
        let spans = self.stretches.iter().filter_map(Stretch::span);
        spans
            .map(|span| Cut {
                start: at(span.from),
                stop: at(span.to),
            })
            .collect()
    }

    /// Seconds of picture encoded again.
    #[must_use]
    pub fn encoded_seconds(&self) -> f64 {
        let spans = self.stretches.iter().flat_map(|one| [one.head, one.tail]);
        spans
            .flatten()
            .fold(0.0, |all, one| all + self.lasts(one.span))
    }

    /// What the new file will not have.
    pub fn left_out(&self) -> impl Iterator<Item = LeftOut> {
        self.left_out.iter().copied()
    }

    /// The extension of the new file, which has the container of the source
    /// where that takes copied pieces.
    #[must_use]
    pub fn extension(&self) -> &'static str {
        self.source.extension
    }

    /// The part at `place` alone.
    pub(crate) fn only(&self, place: usize) -> Self {
        let parts = self.parts();
        let before: f64 = parts[..place].iter().map(|part| part.seconds()).sum();
        let mut stretch = self.stretches[place].clone();
        for (_, begins) in stretch.sounds.iter_mut().flatten() {
            *begins = (*begins - before).max(0.0);
        }
        Self {
            stretches: vec![stretch],
            ..self.clone()
        }
    }

    /// Write the pieces to files in `folder`.
    pub(crate) fn write_pieces(
        &self,
        folder: &Path,
        cancel: &Cancel,
        tell: Tell<'_>,
    ) -> Result<Pieces> {
        let mut saving = self.saving(folder, 1.0, cancel, tell);
        saving.pieces()?;
        let pieces = saving.lists()?;
        saving.check_joints()?;
        tell(Step::at(1.0));
        Ok(pieces)
    }

    /// Work in `folder` that copies the parts `copies` times.
    fn saving<'a>(
        &'a self,
        folder: &'a Path,
        copies: f64,
        cancel: &'a Cancel,
        tell: Tell<'a>,
    ) -> Saving<'a> {
        let copied: f64 = self.parts().iter().map(|part| part.seconds()).sum();
        Saving {
            cut: self,
            cancel,
            tell,
            folder,
            work: copies * copied + self.encoded_seconds() * ENCODING_WEIGHT,
            done: 0.0,
            pictures: Sequence::default(),
            joints: Vec::new(),
        }
    }

    fn lasts(&self, span: Span) -> f64 {
        self.source.picture.base.seconds(span.to - span.from)
    }

    /// Write the parts to `wanted`, which ends in [`Self::extension`], or to a
    /// numbered name beside it when that is taken. `report` gets the fraction
    /// done. The file is checked at every joint before it gets its name.
    ///
    /// # Errors
    ///
    /// The source changed since it was looked into, a joint does not decode,
    /// FFmpeg or the disk failed, or `cancel` was asked for. No file is left.
    pub fn save(
        &self,
        wanted: &Path,
        cancel: &Cancel,
        report: &(dyn Fn(f64) + Sync),
    ) -> Result<PathBuf> {
        self.check_source()?;
        let staged = StagedFile::new(wanted)?;
        let folder = tempfile::Builder::new()
            .prefix(&staging_prefix())
            .tempdir_in(wanted.parent().unwrap_or(Path::new("/")))?;
        // Into pieces and then into the file.
        let tell = |step: Step<'_>| {
            if let Step::Reached { fraction, .. } = step {
                report(fraction);
            }
        };
        let mut saving = self.saving(folder.path(), 2.0, cancel, &tell);
        saving.pieces()?;
        saving.join(staged.path())?;
        saving.check(staged.path())?;
        self.check_source()?;
        let (mut paths, _) = publish(&[(staged, wanted.to_owned())], cancel)?;
        report(1.0);
        paths
            .pop()
            .ok_or_else(|| io::Error::other("no file was placed").into())
    }

    fn check_source(&self) -> Result<()> {
        if Identity::of(&self.path).ok() == Some(self.identity) {
            return Ok(());
        }
        Err(Error::new(i18n(
            "The source changed during conversion. No output was published; add the file again.",
        )))
    }
}
