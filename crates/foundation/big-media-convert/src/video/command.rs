//! The FFmpeg runs that make one file, and the check of what they made.
//!
//! One run writes it. Before that go, each to a file of ours, sounds that
//! change with the picture beside them, pictures of parts far from each other
//! and those of a file that has to stay under a size.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, PoisonError};

use big_media_data::i18n::i18n;
use big_media_data::media_probe::LOCAL_INPUT_PROTOCOLS;
use big_media_data::staging::{StagedFile, staging_prefix};
use serde_json::Value;

use super::card::Card;
use super::limit::Way;
use super::overlay;
use super::parts::{Copied, Piece, Run, Shot, Shown, chapters};
use super::picture::{Attempt, Drawing, new_size};
use super::sound::Changed;
use super::source::{Cover, PictureTrack, SubtitleTrack, VideoSource};
use super::streams::Streams;
use super::subtitles::{as_text, cut_subtitle, subtitle_ends};
use super::{Picture, PictureCodec, PictureEncoding, Turn, VideoEntry, VideoFormat};
use crate::batch::side_by_side;
use crate::error::{Error, Result};
use crate::filters::Chain;
use crate::media::{self, Cut, Identity, ffprobe, report};
use crate::news::Step;
use crate::output::fitting;
use crate::process::{Cancel, Printed, Tell, all_of, beside, run_in_background, together};
use crate::render::{PROGRESS, advanced, ffmpeg, later};
use crate::sequence::{Sequence, open_own};
use crate::video_cut::VideoCut;

/// A new file shorter than its source by more than this many seconds, or this
/// part of it, misses what could not be read. A part is never more than the
/// most, however long the source.
const LEAST_MISSING: f64 = 1.0;
const PART_MISSING: f64 = 0.02;
const MOST_MISSING: f64 = 10.0;
/// Part of the time that changing the sound takes where the picture waits for
/// it, by a guess: far less than the picture, except to clean it or beside one
/// that is only copied.
const SOUND_TAKES: f64 = 0.05;
const CLEANING_TAKES: f64 = 0.3;
const SOUND_ALONE_TAKES: f64 = 0.95;
/// Part of the time after which only writing the file is left.
const ENCODING_TAKES: f64 = 0.98;
/// The largest picture of which two are encoded at once, in pixels.
const FULL_HD: u64 = 1920 * 1088;
/// Part of the time of a picture that watching how it moves takes, and that
/// counting what each frame needs does.
const WATCHING_TAKES: f64 = 0.2;
const COUNTING_TAKES: f64 = 0.3;
/// A subtitle that began more than this many seconds before a piece of the
/// video is not in it.
const LONGEST_SUBTITLE: f64 = 30.0;
/// Nothing for FFmpeg to be told of an input.
const PLAIN: [&str; 0] = [];

/// A video on its way to one file or several.
#[derive(Clone, Copy)]
pub(super) struct Making<'a> {
    pub(super) entry: &'a VideoEntry,
    /// What it shows, in order: one of them, unless it is a film.
    pub(super) clips: &'a [Shown<'a>],
    /// Its picture, where that is copied in parts.
    pub(super) cut: Option<&'a VideoCut>,
    /// The piece of the new video that `clips` are, when it has several files.
    pub(super) piece: Option<Piece>,
    pub(super) chain: &'a Chain,
    pub(super) streams: &'a Streams<'a>,
    /// The name wanted for the file.
    pub(super) wanted: &'a Path,
    /// `None` is the processor.
    pub(super) card: Option<&'a Card>,
    pub(super) cancel: &'a Cancel,
    pub(super) tell: Tell<'a>,
}

/// One new file, written but not yet under its name.
pub(super) struct Written {
    pub(super) file: StagedFile,
    pub(super) wanted: PathBuf,
    /// The files for [`Streams::beside`], in the same order.
    pub(super) beside: Vec<StagedFile>,
    /// Whether all that was wanted of the source is in it.
    pub(super) is_complete: bool,
}

impl Written {
    /// The size of the video.
    pub(super) fn bytes(&self) -> io::Result<u64> {
        Ok(std::fs::metadata(self.file.path())?.len())
    }
}

/// Files of ours that go into the new ones.
pub(super) struct Prepared {
    folder: tempfile::TempDir,
    /// Names of the artwork in `folder`, for the format that takes it so.
    covers: Vec<String>,
    /// The file of each sound, where it had to change.
    pub(super) sounds: Vec<Option<MadeSound>>,
    /// Where the run that writes the file does not encode them.
    pub(super) pictures: Option<Pictures>,
    is_complete: bool,
}

impl Prepared {
    pub(super) fn path(&self) -> &Path {
        self.folder.path()
    }
}

/// A sound made before the rest: a file with it alone, or FFmpeg's list of
/// several.
#[derive(Debug, Clone)]
pub(super) struct MadeSound {
    pub(super) path: PathBuf,
    /// The second of the new video it is heard from.
    pub(super) begins: f64,
}

/// Pictures encoded before the rest.
pub(super) struct Pictures {
    pub(super) path: PathBuf,
    /// The files `path` lists for FFmpeg, where they are several.
    pub(super) list: Option<Sequence>,
    /// The bytes of each file that was encoded.
    pub(super) sizes: Vec<u64>,
    /// The second of the new video the first is shown at.
    pub(super) begins: f64,
    pub(super) is_complete: bool,
}

/// The picture of one shot.
struct Encoded {
    bytes: u64,
    is_complete: bool,
}

/// The options and the inputs of a run, and then what it writes.
struct Writer {
    command: Command,
    inputs: u32,
    tracks: u32,
}

impl Writer {
    fn new() -> Result<Self> {
        Ok(Self {
            command: ffmpeg()?,
            inputs: 0,
            tracks: 0,
        })
    }

    /// Open `path` with `options`. Returns its number.
    fn open(&mut self, options: &[impl AsRef<OsStr>], path: &Path) -> u32 {
        self.command
            .args(options)
            .args(LOCAL_INPUT_PROTOCOLS)
            .arg("-i")
            .arg(path);
        self.inputs += 1;
        self.inputs - 1
    }

    /// [`Self::open`] a file made before, or FFmpeg's list of several.
    fn open_made(&mut self, options: &[impl AsRef<OsStr>], path: &Path) -> u32 {
        open_own(self.command.args(options), path);
        self.inputs += 1;
        self.inputs - 1
    }

    /// Write the stream `index` of the input `input` with the tags of the
    /// stream `described` of the source, the first input.
    fn write(&mut self, (input, index): (u32, u32), described: u32) {
        self.command
            .args(["-map", &format!("{input}:{index}")])
            .arg(format!("-map_metadata:s:{}", self.tracks))
            .arg(format!("0:s:{described}"));
        self.tracks += 1;
    }

    /// Write the first track of `input`, which is none of the source's.
    fn write_new(&mut self, input: u32) {
        self.command.args(["-map", &format!("{input}:0")]);
        self.tracks += 1;
    }
}

/// Give FFmpeg the option `name` through the file `path`: filters for many parts
/// are longer than an argument can be.
pub(super) fn read_option(
    command: &mut Command,
    name: &str,
    path: &Path,
    value: &str,
) -> Result<()> {
    std::fs::write(path, value)?;
    command.arg(format!("-/{name}")).arg(path);
    Ok(())
}

/// The options that encode `drawing` as the first picture of an output. The
/// filters go through a file in `folder`, where they find other files, and take
/// the picture of `tiles` where it is stored so.
fn draw(
    command: &mut Command,
    drawing: &Drawing<'_>,
    tiles: Option<u32>,
    folder: &Path,
) -> Result<()> {
    // SVT-AV1 tells about itself outside FFmpeg's levels.
    command.env("SVT_LOG", "1");
    let path = folder.join("picture.filters");
    match tiles {
        None => read_option(command, "filter:v:0", &path, &drawing.filters)?,
        Some(group) => {
            // It lasts no time once put together, and `fps` drops such a picture.
            let filters = format!("[0:g:{group}]loop=1:1,{}[picture]", drawing.filters);
            read_option(command, "filter_complex", &path, &filters)?;
            command.args(["-map", "[picture]"]);
        }
    }
    command.current_dir(folder).args(&drawing.encoder);
    Ok(())
}

impl Making<'_> {
    /// Write the file, or several where the job limits their size. `None` when
    /// that cannot be on `way`.
    pub(super) fn run(&self, way: Way) -> Result<Option<Vec<Written>>> {
        let mut prepared = self.prepare()?;
        let shots = self.shots();
        let is_apart = shots.len() > 1
            || self.entry.film.is_some()
            || self.card.is_some_and(Card::changes_headers)
            || self.changes_sound();
        let mut done = 0.0;
        if let Some(cut) = self.cut {
            done = ENCODING_TAKES;
            let mut copied = BTreeMap::new();
            self.with_sounds(&mut prepared, &(0.0..done), |making, folder| {
                let (pictures, sounds) = making.copied(cut, folder)?;
                copied = sounds;
                Ok(pictures)
            })?;
            for ((track, sound), made) in self.streams.sounds.iter().zip(&mut prepared.sounds) {
                if sound.is_copy() {
                    *made = copied.remove(&track.stream);
                }
            }
        } else if let Picture::Encoded(encoding) = self.streams.picture
            && self.entry.output.limit.is_none()
            && is_apart
        {
            done = ENCODING_TAKES;
            let attempt = self.attempt(encoding);
            self.with_sounds(&mut prepared, &(0.0..done), |making, folder| {
                making.pictures(&attempt, &[], &shots, folder, &(0.0..1.0))
            })?;
        } else if self.changes_sound() {
            done = match self.streams.picture {
                Picture::Kept => SOUND_ALONE_TAKES,
                Picture::Encoded(_) if self.chain.is_slow => CLEANING_TAKES,
                Picture::Encoded(_) => SOUND_TAKES,
            };
            let tell = |step: Step<'_>| (self.tell)(step.within(&(0.0..done)));
            let making = self.under(self.cancel, &tell);
            (prepared.sounds, prepared.is_complete) = making.sounds(prepared.path())?;
        }
        if let Some(limit) = self.entry.output.limit {
            return self.within(limit, way, &mut prepared, done..1.0);
        }
        Ok(Some(vec![self.write(&prepared, done..1.0)?]))
    }

    /// The clip the file is made from; the first one of a film.
    fn first(&self) -> &Shown<'_> {
        &self.clips[0]
    }

    pub(super) fn source(&self) -> &VideoSource {
        self.first().source
    }

    fn parts(&self) -> &[Cut] {
        &self.first().parts
    }

    /// The same work, which ends with `cancel` and tells `tell`.
    fn under<'b>(&self, cancel: &'b Cancel, tell: Tell<'b>) -> Making<'b>
    where
        Self: 'b,
    {
        Making {
            cancel,
            tell,
            ..*self
        }
    }

    /// Whether sounds have to be made before the file is written.
    fn changes_sound(&self) -> bool {
        let output = &self.entry.output;
        (self.is_cut()
            || self.entry.film.is_some()
            || self.entry.changes_sound()
            || output.limit.is_some())
            && self
                .streams
                .sounds
                .iter()
                .any(|(_, sound)| !sound.is_copy())
    }

    /// Make `pictures` while the sounds that change are made, both for `prepared`.
    /// The fraction done, of the slower, goes through `span`.
    fn with_sounds(
        &self,
        prepared: &mut Prepared,
        span: &Range<f64>,
        pictures: impl FnOnce(&Making<'_>, &Path) -> Result<Pictures>,
    ) -> Result<()> {
        let folder = prepared.path();
        if !self.changes_sound() {
            let tell = |step: Step<'_>| (self.tell)(step.within(span));
            prepared.pictures = Some(pictures(&self.under(self.cancel, &tell), folder)?);
            return Ok(());
        }
        let reached = Mutex::new(([0.0_f64; 2], None));
        let tell = |place: usize, mut step: Step<'_>| {
            if let Step::Reached {
                fraction,
                frames_per_second,
            } = &mut step
            {
                let mut reached = reached.lock().unwrap_or_else(PoisonError::into_inner);
                let (fractions, frames) = &mut *reached;
                fractions[place] = *fraction;
                *fraction = fractions[0].min(fractions[1]);
                *frames = frames_per_second.or(*frames);
                *frames_per_second = *frames;
            }
            (self.tell)(step.within(span));
        };
        let ((sounds, is_complete), pictures) = together(
            self.cancel,
            |cancel| {
                let tell = |step: Step<'_>| tell(0, step);
                self.under(cancel, &tell).sounds(folder)
            },
            |cancel| {
                let tell = |step: Step<'_>| tell(1, step);
                pictures(&self.under(cancel, &tell), folder)
            },
        )?;
        prepared.sounds = sounds;
        prepared.is_complete = is_complete;
        prepared.pictures = Some(pictures);
        Ok(())
    }

    /// The file in `folder` of each sound that changes, and whether all of it
    /// was read.
    fn sounds(&self, folder: &Path) -> Result<(Vec<Option<MadeSound>>, bool)> {
        let changed = Changed {
            clips: self.clips,
            streams: self.streams,
            chain: self.chain,
            options: &self.entry.output.options,
            standard_volume: self.entry.output.effects.standard_volume,
            music: self.entry.music.as_ref(),
            cancel: self.cancel,
            tell: self.tell,
        };
        let (paths, is_complete) = changed.write(folder, self.entry.film.is_some())?;
        let made = |path| MadeSound { path, begins: 0.0 };
        let sounds = paths.into_iter().map(|path| path.map(made));
        Ok((sounds.collect(), is_complete))
    }

    /// The folder for what comes before the new file.
    fn prepare(&self) -> Result<Prepared> {
        // Beside the new file, where there is room for what a film holds.
        let folder = tempfile::Builder::new()
            .prefix(&staging_prefix())
            .tempdir_in(self.wanted.parent().unwrap_or(Path::new("/")))?;
        self.entry.clip.look.place_table(folder.path())?;
        let first = self.first();
        overlay::place(&first.clip.overlays, first.over, folder.path(), self.cancel)?;
        Ok(Prepared {
            covers: self.attached_covers(folder.path())?,
            sounds: vec![None; self.streams.sounds.len()],
            pictures: None,
            is_complete: true,
            folder,
        })
    }

    /// Write one file, with its picture encoded now where `prepared` has none.
    /// The fraction done goes through `span`.
    pub(super) fn write(&self, prepared: &Prepared, span: Range<f64>) -> Result<Written> {
        let wanted = self.wanted_with_subtitles();
        let file = StagedFile::new(&wanted)?;
        let beside = self.streams.beside.iter();
        let beside = beside
            .map(|_| StagedFile::new(&wanted.with_extension("srt")))
            .collect::<io::Result<Vec<_>>>()?;
        let shots = self.shots();
        let shown;
        let mut shot = shots[0];
        let mut begin = span.start;
        let mut is_complete = prepared.is_complete;
        match (&prepared.pictures, self.streams.picture) {
            (Some(pictures), _) => is_complete &= pictures.is_complete,
            (None, Picture::Encoded(encoding)) => {
                shown = shot.shown_from(self.cancel)?;
                shot = shot.led(&shown, self.cancel)?;
                begin = self.watch(&self.attempt(encoding), shot, prepared.path(), &span)?;
            }
            (None, Picture::Kept) => {}
        }
        let command = if self.entry.film.is_some() {
            self.film_command(prepared, file.path())?
        } else {
            self.command(prepared, shot, file.path(), &beside)?
        };
        let printed = self.encode(command, self.seconds(), begin..span.end)?;
        is_complete &= self.check(file.path(), &printed)?;
        Ok(Written {
            file,
            wanted,
            beside,
            is_complete,
        })
    }

    /// The name wanted, which that of each file beside it can begin with too:
    /// players look for the subtitles there.
    fn wanted_with_subtitles(&self) -> PathBuf {
        let extension = self.wanted.extension().unwrap_or_default();
        let ends = subtitle_ends(&self.streams.beside);
        let longest = ends.iter().map(|end| end.len()).max().unwrap_or(0);
        let stem = self.wanted.file_stem().unwrap_or_default();
        let mut name = fitting(stem, longest.max(1 + extension.len())).to_owned();
        name.push(".");
        name.push(extension);
        self.wanted.with_file_name(name)
    }

    pub(super) fn attempt(&self, encoding: PictureEncoding) -> Attempt<'_> {
        Attempt::new(encoding, self.card)
    }

    fn is_cut(&self) -> bool {
        !self.parts().is_empty()
    }

    /// What one encoding of the picture makes at a time.
    pub(super) fn shots(&self) -> Vec<Shot<'_>> {
        self.clips.iter().flat_map(Shown::shots).collect()
    }

    /// Length of the new file, 0 when unknown.
    pub(super) fn seconds(&self) -> f64 {
        self.clips.iter().map(Shown::seconds).sum()
    }

    /// Run `command`, which writes `seconds` while the fraction done goes
    /// through `span`.
    fn encode(&self, command: Command, seconds: f64, span: Range<f64>) -> Result<Printed> {
        let told = advanced(|reached, frames_per_second| {
            if seconds > 0.0 {
                let step = Step::Reached {
                    fraction: (reached / seconds).clamp(0.0, 1.0),
                    frames_per_second,
                };
                (self.tell)(step.within(&span));
            }
        });
        run_in_background(self.cancel, vec![command], self.tell, told)
    }

    /// Encode each of `shots` to a file in `folder` while the fraction done goes
    /// through `span`. They share a bitrate by what each took in the run before:
    /// by `sizes`, or else by a run that only counts, where the encoder has one.
    pub(super) fn pictures(
        &self,
        attempt: &Attempt<'_>,
        sizes: &[u64],
        shots: &[Shot<'_>],
        folder: &Path,
        span: &Range<f64>,
    ) -> Result<Pictures> {
        if shots.len() > 1
            && sizes.is_empty()
            && let Some(sharing) = attempt.sharing()
        {
            let counted = span.start + (span.end - span.start) * COUNTING_TAKES;
            let counting = span.start..counted;
            let Pictures { sizes, .. } = self.pictures(&sharing, &[], shots, folder, &counting)?;
            let attempt = Attempt {
                is_counted: true,
                ..*attempt
            };
            return self.pictures(&attempt, &sizes, shots, folder, &(counted..span.end));
        }
        let muxer = match attempt.encoding.codec {
            PictureCodec::ProRes => "mov",
            PictureCodec::H264 | PictureCodec::Hevc | PictureCodec::Av1 | PictureCodec::Vp9 => {
                "mp4"
            }
        };
        let name = |number: usize| format!("shot-{number}/picture.{muxer}");
        let seconds: f64 = shots.iter().map(|shot| shot.seconds()).sum();
        let bytes_a_second = sizes.iter().sum::<u64>() as f64 / seconds;
        let all = self.cancel.follower();
        let reached = Mutex::new(vec![(0.0, None); shots.len()]);
        let encoded = side_by_side(self.shots_at_once(attempt)?, shots.len(), |number| {
            let shot = shots[number];
            let part = if seconds > 0.0 {
                shot.seconds() / seconds
            } else {
                0.0
            };
            let tell = |mut step: Step<'_>| {
                if let Step::Reached {
                    fraction,
                    frames_per_second,
                } = &mut step
                {
                    let mut reached = reached.lock().unwrap_or_else(PoisonError::into_inner);
                    let frames = frames_per_second.or(reached[number].1);
                    reached[number] = (*fraction * part, frames.filter(|_| *fraction < 1.0));
                    *fraction = reached.iter().map(|(fraction, _)| fraction).sum();
                    let of_each = reached.iter().filter_map(|(_, frames)| *frames);
                    *frames_per_second = of_each.reduce(|one, other| one + other);
                }
                (self.tell)(step.within(span));
            };
            let attempt = match sizes.get(number) {
                Some(&size) if shots.len() > 1 => {
                    attempt.for_part(size as f64 / shot.seconds() / bytes_a_second)
                }
                _ => *attempt,
            };
            self.under(&all, &tell)
                .encode_shot(&attempt, shot, &folder.join(name(number)))
                .inspect_err(|_| all.cancel())
        });
        let mut files = Sequence::default();
        let mut is_complete = true;
        let mut sizes = Vec::new();
        for (number, (shot, encoded)) in shots.iter().zip(all_of(encoded)?).enumerate() {
            sizes.push(encoded.bytes);
            is_complete &= encoded.is_complete;
            files.add(name(number), shot.seconds());
        }
        let list = (shots.len() > 1).then_some(files);
        let path = match &list {
            Some(files) => {
                let path = folder.join("pictures.ffconcat");
                files.write(&path)?;
                path
            }
            None => folder.join(name(0)),
        };
        let begins = match shots {
            // The source does not tell it: a recording can begin with frames that
            // cannot be decoded, and AVI only orders them.
            [Shot { run: None, .. }] => {
                let report = ffprobe(&path, &[], self.cancel)?;
                let format = report.pointer("/format").unwrap_or(&Value::Null);
                media::seconds(format, "start_time").unwrap_or(0.0)
            }
            _ => 0.0,
        };
        Ok(Pictures {
            path,
            list,
            sizes,
            begins,
            is_complete,
        })
    }

    /// How many shots to encode at once. While one starts or ends, most of a
    /// processor or a card waits, but two large pictures can take all the memory.
    pub(super) fn shots_at_once(&self, attempt: &Attempt<'_>) -> Result<usize> {
        let area = |(width, height): (u32, u32)| u64::from(width) * u64::from(height);
        let source = &self.source().picture;
        let made = new_size(source, self.entry, &attempt.encoding)?;
        let read = self.clips.iter().map(|shown| shown.source.picture.stored);
        let largest = read.chain([made]).map(area).max();
        let is_several = self.shots().len() > 1 && largest <= Some(FULL_HD);
        Ok(if is_several { 2 } else { 1 })
    }

    /// Encode the picture of `shot` to `path`, in a folder of its own that stays
    /// for the next attempt.
    fn encode_shot(&self, attempt: &Attempt<'_>, shot: Shot<'_>, path: &Path) -> Result<Encoded> {
        let folder = path.parent().unwrap_or(path);
        std::fs::create_dir_all(folder)?;
        shot.shown.clip.look.place_table(folder)?;
        let Shown { clip, over, .. } = shot.shown;
        overlay::place(&clip.overlays, over, folder, self.cancel)?;
        let shown = shot.shown_from(self.cancel)?;
        let shot = shot.led(&shown, self.cancel)?;
        let lasts = shot.seconds();
        let mut done = self.watch(attempt, shot, folder, &(0.0..1.0))?;
        if attempt.needs_counting() {
            let mut command = self.picture_alone(attempt, shot, folder)?;
            command
                .args(attempt.run_options(1))
                .args(PROGRESS)
                .args(["-f", "null", "-"]);
            let counted = done + (1.0 - done) * COUNTING_TAKES;
            self.encode(command, lasts, done..counted)?;
            done = counted;
        }
        let mut command = self.picture_alone(attempt, shot, folder)?;
        let muxer = path.extension().unwrap_or_default();
        command
            .args(attempt.run_options(2))
            .args(["-map_metadata", "-1", "-map_chapters", "-1", "-f"])
            .arg(muxer)
            .args(PROGRESS)
            .arg("-y")
            .arg(path);
        let printed = self.encode(command, lasts, done..1.0)?;
        (self.tell)(Step::at(1.0));
        Ok(Encoded {
            bytes: std::fs::metadata(path)?.len(),
            is_complete: !printed.has_errors,
        })
    }

    /// The start of a run that encodes the picture and nothing else.
    fn picture_alone(
        &self,
        attempt: &Attempt<'_>,
        shot: Shot<'_>,
        folder: &Path,
    ) -> Result<Command> {
        let mut writer = Writer::new()?;
        let drawing = self.drawing(attempt, shot)?;
        let PictureTrack { index, tiles, .. } = shot.shown.source.picture;
        self.open_shot(&mut writer, &drawing, shot, [index]);
        if tiles.is_none() {
            writer.write((0, index), index);
        }
        draw(&mut writer.command, &drawing, tiles, folder)?;
        Ok(writer.command)
    }

    fn drawing<'a>(&self, attempt: &Attempt<'a>, shot: Shot<'_>) -> Result<Drawing<'a>> {
        let film = self.entry.film.as_ref();
        let canvas = film.map(|film| film.canvas(attempt.encoding.fit, shot));
        Drawing::new(shot, &self.entry.output, attempt, canvas.as_ref())
    }

    /// Open what `drawing` is made from, where the streams `read` are.
    fn open_shot(
        &self,
        writer: &mut Writer,
        drawing: &Drawing<'_>,
        shot: Shot<'_>,
        read: impl IntoIterator<Item = u32>,
    ) -> u32 {
        if let Some(card) = drawing.card {
            card.prepare(&mut writer.command);
        }
        let mut options = drawing.input();
        options.extend(self.entry.output.options.source());
        let run = shot.picked();
        let from = run.map_or(0.0, Run::from);
        options.extend(later(shot.shown.source.media.offset(read, from)));
        options.extend(run.into_iter().flat_map(Run::input));
        writer.open(&options, &shot.shown.source.path)
    }

    /// Write the artwork into `folder`, for the format that takes it only as
    /// files. Returns their names.
    fn attached_covers(&self, folder: &Path) -> Result<Vec<String>> {
        if self.entry.output.format != VideoFormat::Mkv || self.streams.covers.is_empty() {
            return Ok(Vec::new());
        }
        let mut writer = Writer::new()?;
        writer.open(&PLAIN, &self.source().path);
        let mut names = Vec::new();
        for (number, Cover { index, codec }) in self.streams.covers.iter().enumerate() {
            let kind = if codec == "png" { "png" } else { "jpg" };
            // Players look for this name.
            let name = match number {
                0 => format!("cover.{kind}"),
                _ => format!("cover-{number}.{kind}"),
            };
            writer
                .command
                .args(["-map", &format!("0:{index}"), "-c", "copy", "-f", "image2"])
                .args(["-update", "1", "-y"])
                .arg(folder.join(&name));
            names.push(name);
        }
        run_in_background(self.cancel, vec![writer.command], self.tell, |_| Ok(true))?;
        Ok(names)
    }

    /// The options that mark the stream `index` of an input, a copied picture, as
    /// turned, where that is otherwise than the source's.
    fn written_turn(&self, index: u32) -> Vec<String> {
        // Counterclockwise, as FFmpeg has it.
        let more = match self.entry.clip.turn {
            Turn::None => return Vec::new(),
            Turn::Right => -90,
            Turn::Half => 180,
            Turn::Left => 90,
        };
        let picture = &self.source().picture;
        let told = picture.rotation + more;
        // FFmpeg mirrors a picture after it turned it. When it reads the marks of
        // one, it tells the turn as if the mirroring were from top to bottom.
        let turn = if picture.is_mirrored {
            180 - told
        } else {
            told
        };
        let mut options = vec![
            format!("-display_rotation:{index}"),
            turn.rem_euclid(360).to_string(),
        ];
        if picture.is_mirrored {
            options.push(format!("-display_hflip:{index}"));
        }
        options
    }

    /// Watch how the picture moves, where it has to be steady, for the run that
    /// encodes `shot` in `folder` afterwards. The fraction done goes through a
    /// part of `span`. Returns its end.
    fn watch(
        &self,
        attempt: &Attempt<'_>,
        shot: Shot<'_>,
        folder: &Path,
        span: &Range<f64>,
    ) -> Result<f64> {
        let drawing = self.drawing(attempt, shot)?;
        let Some(filters) = &drawing.watching else {
            return Ok(span.start);
        };
        let mut writer = Writer::new()?;
        let index = shot.shown.source.picture.index;
        self.open_shot(&mut writer, &drawing, shot, [index]);
        let mut command = writer.command;
        command.args(["-map", &format!("0:{index}")]);
        read_option(
            &mut command,
            "filter:v",
            &folder.join("watching.filters"),
            filters,
        )?;
        command
            .current_dir(folder)
            .args(PROGRESS)
            .args(["-f", "null", "-"]);
        let end = span.start + (span.end - span.start) * WATCHING_TAKES;
        self.encode(command, shot.seconds(), span.start..end)?;
        Ok(end)
    }

    /// The run that writes everything to `path` and `beside`. `shot` is the only
    /// one, unless `prepared` has the pictures.
    fn command(
        &self,
        prepared: &Prepared,
        shot: Shot<'_>,
        path: &Path,
        beside: &[StagedFile],
    ) -> Result<Command> {
        let Self {
            entry,
            streams,
            piece,
            ..
        } = self;
        let source = self.source();
        let format = entry.output.format;
        let options = &entry.output.options;
        let is_quicktime = self.is_quicktime();
        let picture = &source.picture;

        let drawing = match streams.picture {
            Picture::Encoded(encoding) if prepared.pictures.is_none() => {
                Some(self.drawing(&self.attempt(encoding), shot)?)
            }
            Picture::Encoded(_) | Picture::Kept => None,
        };
        let mut writer = Writer::new()?;
        match (piece, &drawing, shot.run) {
            // For its tags and attached files, which come first.
            (Some(_), ..) => writer.open(&["-t", "1"], &source.path),
            (None, Some(drawing), None) => {
                self.open_shot(&mut writer, drawing, shot, self.read_first(prepared))
            }
            (None, ..) => {
                let mut input = later(source.media.offset(self.read_first(prepared), 0.0));
                input.extend(self.kept_options());
                writer.open(&input, &source.path)
            }
        };
        let picture_from = self.open_picture(&mut writer, prepared, drawing.as_ref(), shot)?;
        let sound_from = self.open_sound(&mut writer);
        let is_early = self.moves_sound() && piece.is_none() && entry.clip.sound_delay < 0.0;
        let sounds: Vec<_> = prepared
            .sounds
            .iter()
            .map(|sound| Some(self.open_made(&mut writer, sound.as_ref()?)))
            .collect();
        let has_subtitles = !streams.subtitles.is_empty() || !streams.beside.is_empty();
        let (subtitles_from, subtitles_start) = match (piece, self.parts()) {
            (Some(_), [first, .., last] | [first @ last]) if has_subtitles => {
                let start = (first.start - LONGEST_SUBTITLE).max(0.0);
                let length = last.stop - start;
                let mut input = later(source.media.offset(self.read_subtitles(), start));
                input.extend(["-ss".to_owned(), format!("{start:.6}")]);
                input.extend(["-t".to_owned(), format!("{length:.6}")]);
                (writer.open(&input, &source.path), start)
            }
            _ => (0, 0.0),
        };
        let chapters_from = if self.is_cut() {
            let path = prepared.path().join("chapters.txt");
            std::fs::write(&path, chapters(self.parts(), &source.chapters))?;
            writer.open(&["-f", "ffmetadata"], &path)
        } else {
            0
        };
        if !options.replace_tags() {
            // Named, since FFmpeg leaves the date out by itself.
            writer.command.args(["-map_metadata", "0"]);
        }
        writer
            .command
            .args(["-map_chapters", &chapters_from.to_string()]);

        writer.write(picture_from, picture.index);
        let hevc_name = self.write_picture(&mut writer, prepared, drawing.as_ref())?;
        if let Some(name) = hevc_name.filter(|_| is_quicktime) {
            // Apple's programs and some televisions know no other name.
            writer.command.args(["-tag:v:0", name]);
        }
        for (number, (track, sound)) in streams.sounds.iter().enumerate() {
            let input = sounds.get(number).copied().flatten();
            if let Some(input) = input.filter(|_| streams.is_only_added) {
                writer.write_new(input);
                writer.command.args([&format!("-c:a:{number}"), "copy"]);
            } else if let Some(input) = input {
                writer.write((input, 0), track.stream);
                writer.command.args([&format!("-c:a:{number}"), "copy"]);
                self.mark(&mut writer.command, 'a', number, track.stream);
            } else {
                writer.write((sound_from, track.stream), track.stream);
                writer
                    .command
                    .args(sound.options_alone(number, track.channels, is_early));
                if !sound.is_copy() {
                    writer.command.args(options.sound(number, number));
                }
            }
            if let Some(piece) = piece {
                let made = prepared.sounds.get(number).and_then(Option::as_ref);
                let later = made.map_or(self.entry.clip.sound_delay, |made| made.begins);
                writer
                    .command
                    .args([&format!("-bsf:a:{number}"), &piece.of(later).filters(false)]);
            }
            if (input.is_some() || piece.is_some() || !sound.is_copy()) && !streams.is_only_added {
                self.forget_measures(&mut writer.command, 'a', number, track.stream);
            }
        }
        for (number, (track, codec)) in streams.subtitles.iter().enumerate() {
            writer.write((subtitles_from, track.stream), track.stream);
            writer.command.args([&format!("-c:s:{number}"), *codec]);
            self.cut_subtitle(
                &mut writer.command,
                prepared,
                (number, track),
                subtitles_start,
            )?;
        }
        self.write_attachments(&mut writer, prepared);

        if self.is_cut() || format == VideoFormat::Mp4 {
            // MP4 players would show it as a track of its own, and after a cut
            // it is wrong.
            let command = &mut writer.command;
            command.args(["-metadata", "timecode=", "-metadata:s:v:0", "timecode="]);
        }
        let takes_place = is_quicktime && !options.replace_tags();
        if let Some(place) = source.apple_place.as_ref().filter(|_| takes_place) {
            // FFmpeg drops Apple's own tags from these formats.
            writer
                .command
                .args(["-metadata", &format!("location={place}")]);
        }
        if is_quicktime {
            // The index comes first, so that it plays while it downloads.
            writer.command.args(["-movflags", "+faststart"]);
        }
        let mut command = writer.command;
        if self.entry.clip.sound_delay > 0.0 && self.seconds() > 0.0 && piece.is_none() {
            // Else the sound goes on after the picture.
            command.args(["-t", &format!("{:.6}", self.seconds())]);
        }
        command
            .args(options.file())
            .args(PROGRESS)
            .arg("-y")
            .arg(path);
        for (track, file) in streams.beside.iter().zip(beside) {
            command.args(as_text(subtitles_from, track));
            self.cut_subtitle(&mut command, prepared, (0, track), subtitles_start)?;
            command.arg("-y").arg(file.path());
        }
        Ok(command)
    }

    /// The run that writes a film to `path`, all of which `prepared` has.
    fn film_command(&self, prepared: &Prepared, path: &Path) -> Result<Command> {
        let mut writer = Writer::new()?;
        let shots = self.shots();
        self.open_picture(&mut writer, prepared, None, shots[0])?;
        let sounds: Vec<_> = prepared.sounds.iter().flatten().collect();
        for sound in &sounds {
            self.open_made(&mut writer, sound);
        }
        let command = &mut writer.command;
        for input in 0..=sounds.len() {
            command.args(["-map", &format!("{input}:0")]);
        }
        command.args(["-map_metadata", "-1", "-c", "copy"]);
        if let Some(piece) = self.piece {
            let picture = piece.of(0.0).filters(piece.takes_next);
            command.args(["-bsf:v:0", &picture]);
            if !sounds.is_empty() {
                command.args(["-bsf:a:0", &piece.of(0.0).filters(false)]);
            }
        }
        if let Picture::Encoded(encoding) = self.streams.picture
            && self.is_quicktime()
        {
            if encoding.codec == PictureCodec::Hevc {
                command.args(["-tag:v:0", "hvc1"]);
            }
            command.args(["-movflags", "+faststart"]);
        }
        command
            .args(self.entry.output.options.file())
            .args(PROGRESS)
            .arg("-y")
            .arg(path);
        Ok(writer.command)
    }

    /// Whether the file is one of those `QuickTime` began.
    fn is_quicktime(&self) -> bool {
        matches!(
            self.entry.output.format,
            VideoFormat::Mp4 | VideoFormat::Mov
        )
    }

    /// The options of the input a picture is copied from.
    fn kept_options(&self) -> Vec<String> {
        let mut options = self.entry.output.options.source();
        if self.streams.picture != Picture::Kept {
            return options;
        }
        // AVI and raw streams tell no time for some frames.
        options.extend(["-fflags".to_owned(), "+genpts".to_owned()]);
        options.extend(self.written_turn(self.source().picture.index));
        options
    }

    /// The input and the stream the picture is taken from.
    fn open_picture(
        &self,
        writer: &mut Writer,
        prepared: &Prepared,
        drawing: Option<&Drawing<'_>>,
        shot: Shot<'_>,
    ) -> Result<(u32, u32)> {
        let index = self.source().picture.index;
        let Some(pictures) = &prepared.pictures else {
            let input = match (self.piece, drawing, shot.run) {
                (Some(piece), ..) => {
                    let mut options = self.kept_options();
                    options.extend(self.input_of(piece, 0.0, [index]));
                    writer.open(&options, &self.source().path)
                }
                (None, Some(drawing), Some(_)) => self.open_shot(writer, drawing, shot, [index]),
                (None, ..) => 0,
            };
            return Ok((input, index));
        };
        let mut options = Vec::new();
        if self.cut.is_some() {
            options.extend(self.written_turn(0));
        }
        let mut path = Cow::Borrowed(&pictures.path);
        if let Some(piece) = self.piece {
            let mut copied = piece.of(pictures.begins);
            if let Some(files) = &pictures.list {
                let (files, begins) = files.since(copied.from);
                copied.from -= begins;
                let list = format!("pictures-{:.6}.ffconcat", piece.stretch.start);
                path = Cow::Owned(pictures.path.with_file_name(list));
                files.write(&path)?;
            }
            options.extend(copied.input());
        } else {
            options.extend(later(pictures.begins));
        }
        Ok((writer.open_made(&options, &path), 0))
    }

    fn open_made(&self, writer: &mut Writer, sound: &MadeSound) -> u32 {
        let MadeSound { path, begins } = sound;
        match self.piece {
            Some(piece) => writer.open_made(&piece.of(*begins).input(), path),
            None => writer.open_made(&later(*begins), path),
        }
    }

    /// The input with the sounds that go into the file as they are, or are only
    /// encoded: the source, opened again where they have to come at another time.
    fn open_sound(&self, writer: &mut Writer) -> u32 {
        let delay = self.entry.clip.sound_delay;
        let source = self.source();
        let tracks = self.streams.sounds.iter().map(|(track, _)| track.stream);
        if let Some(piece) = self.piece {
            return writer.open(&self.input_of(piece, delay, tracks), &source.path);
        }
        if !self.moves_sound() {
            return 0;
        }
        let input = later(source.media.offset(tracks, 0.0) + delay);
        writer.open(&input, &source.path)
    }

    /// Whether the sounds are read apart from the picture, to come at another time.
    fn moves_sound(&self) -> bool {
        self.entry.clip.sound_delay != 0.0 && !self.is_cut() && !self.entry.changes_sound()
    }

    /// The options that open the streams `read` of the source for `piece`, which has
    /// them `delay` seconds later.
    fn input_of(
        &self,
        piece: Piece,
        delay: f64,
        read: impl IntoIterator<Item = u32>,
    ) -> Vec<String> {
        let copied = piece.of(delay);
        let mut input = later(self.source().media.offset(read, copied.from));
        input.extend(copied.input());
        input
    }

    /// The streams with a clock that the new file takes from the source where it is
    /// opened first.
    fn read_first(&self, prepared: &Prepared) -> impl Iterator<Item = u32> {
        let picture = prepared.pictures.is_none() && !self.is_cut();
        let picture = picture.then_some(self.source().picture.index);
        let sounds = self.streams.sounds.iter().enumerate();
        let kept = sounds.filter(|(number, _)| {
            let made = prepared.sounds.get(*number);
            !self.moves_sound() && made.is_none_or(Option::is_none)
        });
        let kept = kept.map(|(_, (track, _))| track.stream);
        picture.into_iter().chain(kept).chain(self.read_subtitles())
    }

    fn read_subtitles(&self) -> impl Iterator<Item = u32> {
        let tracks = self.streams.subtitles.iter().map(|(track, _)| track);
        tracks.chain(&self.streams.beside).map(|track| track.stream)
    }

    /// The options for the picture. Returns the name MP4 files give it, for
    /// HEVC.
    fn write_picture(
        &self,
        writer: &mut Writer,
        prepared: &Prepared,
        drawing: Option<&Drawing<'_>>,
    ) -> Result<Option<&'static str>> {
        let picture = &self.source().picture;
        let command = &mut writer.command;
        let later = prepared
            .pictures
            .as_ref()
            .map_or(0.0, |pictures| pictures.begins);
        let mut filters = Vec::new();
        let hevc_name = match self.streams.picture {
            Picture::Kept => {
                command.args(["-c:v:0", "copy"]);
                if picture.codec == "mpeg4" {
                    // AVI keeps two frames in one packet, which others do not.
                    filters.push("mpeg4_unpack_bframes".to_owned());
                }
                if picture.is_dolby_vision {
                    // FFmpeg lets MP4 say so only when allowed beyond the
                    // standard.
                    command.args(["-strict", "unofficial"]);
                }
                if self.cut.is_some() {
                    self.mark(command, 'v', 0, picture.index);
                }
                // `hvc1` promises that nothing about the picture changes on the
                // way, as it does where an encoded part meets a copied one.
                let is_mixed = self.cut.is_some_and(|cut| cut.encoded_seconds() > 0.0);
                (picture.codec == "hevc").then_some(if picture.is_only_dolby_vision {
                    "dvh1"
                } else if is_mixed {
                    "hev1"
                } else {
                    "hvc1"
                })
            }
            Picture::Encoded(encoding) => {
                if let Some(drawing) = drawing {
                    draw(command, drawing, None, prepared.path())?;
                } else {
                    // The name of the encoder would be that of the source.
                    command.args(["-c:v:0", "copy", "-metadata:s:v:0", "encoder="]);
                }
                self.mark(command, 'v', 0, picture.index);
                (encoding.codec == PictureCodec::Hevc).then_some("hvc1")
            }
        };
        if let Some(piece) = self.piece {
            filters.push(piece.of(later).filters(piece.takes_next));
        }
        if !filters.is_empty() {
            command.args(["-bsf:v:0", &filters.join(",")]);
        }
        if self.piece.is_some() || self.cut.is_some() || self.streams.picture != Picture::Kept {
            self.forget_measures(command, 'v', 0, picture.index);
        }
        Ok(hevc_name)
    }

    /// The option that keeps, of the subtitles `number` of an output, those of
    /// the parts. The source is read from the second `from`.
    fn cut_subtitle(
        &self,
        command: &mut Command,
        prepared: &Prepared,
        (number, track): (usize, &SubtitleTrack),
        from: f64,
    ) -> Result<()> {
        match self.piece {
            // Pictures do not say how long they are shown.
            Some(piece) if !track.is_text() => {
                let filters = Copied::read_from(from, piece).filters(false);
                command.args([&format!("-bsf:s:{number}"), &filters]);
                Ok(())
            }
            _ if self.is_cut() => {
                cut_subtitle(command, number, self.parts(), from, prepared.path())
            }
            _ => Ok(()),
        }
    }

    fn write_attachments(&self, writer: &mut Writer, prepared: &Prepared) {
        for &index in self.streams.attachments {
            writer.write((0, index), index);
        }
        let command = &mut writer.command;
        command.args(["-c:t", "copy"]);
        for (number, name) in prepared.covers.iter().enumerate() {
            let track = self.streams.attachments.len() + number;
            let track = format!("-metadata:s:t:{track}");
            let kind = if name.ends_with("png") { "png" } else { "jpeg" };
            command.arg("-attach").arg(prepared.path().join(name));
            command.args([&track, &format!("mimetype=image/{kind}")]);
            command.args([&track, &format!("filename={name}")]);
        }
        if prepared.covers.is_empty() {
            for (number, cover) in self.streams.covers.iter().enumerate() {
                let number = number + 1;
                writer.write((0, cover.index), cover.index);
                writer
                    .command
                    .args([&format!("-c:v:{number}"), "copy"])
                    .args([&format!("-disposition:v:{number}"), "attached_pic"]);
            }
        }
    }

    /// Give the track `number` of a kind the marks of the track `index` of the
    /// source.
    fn mark(&self, command: &mut Command, kind: char, number: usize, index: u32) {
        if let Some(notes) = self.source().notes.get(&index) {
            command.args([&format!("-disposition:{kind}:{number}"), &notes.marks]);
        }
    }

    fn forget_measures(&self, command: &mut Command, kind: char, number: usize, index: u32) {
        let notes = self.source().notes.get(&index);
        for name in notes.into_iter().flat_map(|notes| &notes.measures) {
            command.args([&format!("-metadata:s:{kind}:{number}"), &format!("{name}=")]);
        }
    }

    /// Whether the new file at `path`, which has to play, holds all that was
    /// wanted.
    fn check(&self, path: &Path, printed: &Printed) -> Result<bool> {
        let unreadable = |details: String| {
            Error::with_details(
                i18n("The new video cannot be played. No file was published."),
                details,
            )
        };
        let decoded = [
            "-show_frames",
            "-select_streams",
            "v:0",
            "-read_intervals",
            "%+#4",
        ];
        let (decoded, made) = beside(
            || ffprobe(path, &decoded, self.cancel),
            || report(path, self.cancel),
        );
        let decoded = decoded.map_err(|error| match error {
            Error::Cancelled => error,
            Error::Failed { details, .. } => unreadable(details),
        })?;
        let frames = decoded.get("frames").and_then(Value::as_array);
        let made = VideoSource::read(path, Identity::of(path)?, &made?)?;
        let streams = self.streams;
        // MP4 has no place for a track in which nothing is heard or read.
        let has_sounds = made.sounds().len() == streams.sounds.len() || self.piece.is_some();
        let has_subtitles = made.subtitles.len() == streams.subtitles.len() || self.is_cut();
        if frames.is_none_or(Vec::is_empty) || !has_sounds || !has_subtitles {
            return Err(unreadable(
                String::from_utf8_lossy(&printed.text).into_owned(),
            ));
        }
        let wanted = self.seconds();
        let missing = wanted - made.seconds().unwrap_or(0.0);
        let is_long =
            wanted > 0.0 && missing <= (wanted * PART_MISSING).clamp(LEAST_MISSING, MOST_MISSING);
        Ok(is_long && !printed.has_errors)
    }
}
