//! The FFmpeg runs that make one file, and the check of what they made.
//!
//! One run writes it. Before that go, each to a file of ours, sounds that
//! change with the picture beside them, pictures of parts far from each other
//! and those of a file that has to stay under a size.

use std::ffi::OsStr;
use std::fmt::Write as _;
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
use super::parts::{Copied, Piece, Run, chapters, runs, seconds};
use super::picture::{Attempt, Drawing};
use super::sound::Changed;
use super::source::{Cover, SubtitleTrack, VideoSource};
use super::streams::Streams;
use super::subtitles::{as_text, cut_subtitle};
use super::{Picture, PictureCodec, PictureEncoding, Turn, VideoEntry, VideoFormat};
use crate::error::{Error, Result};
use crate::filters::Chain;
use crate::media::{self, Cut, Identity, ffprobe, report};
use crate::news::Step;
use crate::process::{Cancel, Printed, Tell, beside, run_in_background, together};
use crate::render::{PROGRESS, advanced, ffmpeg};

/// A new file shorter than its source by more than this many seconds, or this
/// part of it, misses what could not be read.
const LEAST_MISSING: f64 = 1.0;
const PART_MISSING: f64 = 0.02;
/// Part of the time that changing the sound takes where the picture waits for
/// it, by a guess: far less than the picture, except to clean it or beside one
/// that is only copied.
const SOUND_TAKES: f64 = 0.05;
const CLEANING_TAKES: f64 = 0.3;
const SOUND_ALONE_TAKES: f64 = 0.95;
/// Part of the time after which only writing the file is left.
const ENCODING_TAKES: f64 = 0.98;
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
    pub(super) source: &'a VideoSource,
    pub(super) entry: &'a VideoEntry,
    /// What to keep, in order. Empty for all of it.
    pub(super) parts: &'a [Cut],
    /// The piece of the new video that `parts` are, when it has several files.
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
    pub(super) sounds: Vec<Option<PathBuf>>,
    /// Where the run that writes the file does not encode them.
    pub(super) pictures: Option<Pictures>,
    is_complete: bool,
}

impl Prepared {
    pub(super) fn path(&self) -> &Path {
        self.folder.path()
    }
}

/// Pictures encoded before the rest.
pub(super) struct Pictures {
    pub(super) path: PathBuf,
    /// `path` is FFmpeg's list of several files.
    pub(super) is_list: bool,
    pub(super) bytes: u64,
    /// The second of the new video the first is shown at.
    pub(super) begins: f64,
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

    /// Write the stream `index` of the input `input` with the tags of the
    /// stream `described` of the source, the first input.
    fn write(&mut self, (input, index): (u32, u32), described: u32) {
        self.command
            .args(["-map", &format!("{input}:{index}")])
            .arg(format!("-map_metadata:s:{}", self.tracks))
            .arg(format!("0:s:{described}"));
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
/// filters go through a file in `folder`, where they find other files.
fn draw(command: &mut Command, drawing: &Drawing<'_>, folder: &Path) -> Result<()> {
    // SVT-AV1 tells about itself outside FFmpeg's levels.
    command.env("SVT_LOG", "1");
    let path = folder.join("picture.filters");
    read_option(command, "filter:v:0", &path, &drawing.filters)?;
    command.current_dir(folder).args(&drawing.encoder);
    Ok(())
}

impl Making<'_> {
    /// Write the file, or several where the job limits their size. `None` when
    /// that cannot be on `way`.
    pub(super) fn run(&self, way: Way) -> Result<Option<Vec<Written>>> {
        let mut prepared = self.prepare()?;
        let runs = self.runs();
        let is_apart =
            runs.len() > 1 || self.card.is_some_and(Card::changes_headers) || self.changes_sound();
        let mut done = 0.0;
        if let Picture::Encoded(encoding) = self.streams.picture
            && self.entry.output.limit.is_none()
            && is_apart
        {
            done = ENCODING_TAKES;
            let attempt = self.attempt(encoding);
            self.encode_at_once(&attempt, &runs, &mut prepared, &(0.0..done))?;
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
        (self.is_cut() || output.changes_sound() || output.limit.is_some())
            && self
                .streams
                .sounds
                .iter()
                .any(|(_, sound)| !sound.is_copy())
    }

    /// Encode `runs` while the sounds that change are made, both for `prepared`.
    /// The fraction done, of the slower, goes through `span`.
    fn encode_at_once(
        &self,
        attempt: &Attempt<'_>,
        runs: &[Option<Run<'_>>],
        prepared: &mut Prepared,
        span: &Range<f64>,
    ) -> Result<()> {
        let folder = prepared.path();
        if !self.changes_sound() {
            prepared.pictures = Some(self.pictures(attempt, runs, folder, span)?);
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
                self.under(cancel, &tell)
                    .pictures(attempt, runs, folder, &(0.0..1.0))
            },
        )?;
        prepared.sounds = sounds;
        prepared.is_complete = is_complete;
        prepared.pictures = Some(pictures);
        Ok(())
    }

    /// The file in `folder` of each sound that changes, and whether all of it
    /// was read.
    fn sounds(&self, folder: &Path) -> Result<(Vec<Option<PathBuf>>, bool)> {
        Changed {
            source: self.source,
            streams: self.streams,
            parts: self.parts,
            chain: self.chain,
            options: &self.entry.output.options,
            standard_volume: self.entry.output.effects.standard_volume,
            delay: self.entry.sound_delay,
            cancel: self.cancel,
            tell: self.tell,
        }
        .write(folder)
    }

    /// The folder for what comes before the new file.
    fn prepare(&self) -> Result<Prepared> {
        // Beside the new file, where there is room for what a film holds.
        let folder = tempfile::Builder::new()
            .prefix(&staging_prefix())
            .tempdir_in(self.wanted.parent().unwrap_or(Path::new("/")))?;
        self.entry.look.place_table(folder.path())?;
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
        let file = StagedFile::new(self.wanted)?;
        let beside = self.streams.beside.iter();
        let beside = beside
            .map(|_| StagedFile::new(&self.wanted.with_extension("srt")))
            .collect::<io::Result<Vec<_>>>()?;
        let run = self.runs().first().copied().flatten();
        let mut begin = span.start;
        let mut is_complete = prepared.is_complete;
        match (&prepared.pictures, self.streams.picture) {
            (Some(pictures), _) => is_complete &= pictures.is_complete,
            (None, Picture::Encoded(encoding)) => {
                begin = self.watch(&self.attempt(encoding), run, prepared.path(), &span)?;
            }
            (None, Picture::Kept) => {}
        }
        let command = self.command(prepared, run, file.path(), &beside)?;
        let printed = self.encode(command, self.seconds(), begin..span.end)?;
        is_complete &= self.check(file.path(), &printed)?;
        Ok(Written {
            file,
            wanted: self.wanted.to_owned(),
            beside,
            is_complete,
        })
    }

    pub(super) fn attempt(&self, encoding: PictureEncoding) -> Attempt<'_> {
        Attempt::new(encoding, self.card)
    }

    fn is_cut(&self) -> bool {
        !self.parts.is_empty()
    }

    /// What one encoding of the picture makes at a time; `None` is all of it.
    pub(super) fn runs(&self) -> Vec<Option<Run<'_>>> {
        if self.is_cut() {
            let runs = runs(self.parts, self.entry.look.is_steady);
            runs.into_iter().map(Some).collect()
        } else {
            vec![None]
        }
    }

    /// Length of the new file, 0 when unknown.
    pub(super) fn seconds(&self) -> f64 {
        if self.is_cut() {
            seconds(self.parts)
        } else {
            self.source.seconds().unwrap_or(0.0)
        }
    }

    fn lasts(&self, run: Option<Run<'_>>) -> f64 {
        run.map_or_else(|| self.seconds(), Run::seconds)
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

    /// Encode each of `runs` to a file in `folder` while the fraction done goes
    /// through `span`.
    pub(super) fn pictures(
        &self,
        attempt: &Attempt<'_>,
        runs: &[Option<Run<'_>>],
        folder: &Path,
        span: &Range<f64>,
    ) -> Result<Pictures> {
        let muxer = match attempt.encoding.codec {
            PictureCodec::ProRes => "mov",
            PictureCodec::H264 | PictureCodec::Hevc | PictureCodec::Av1 | PictureCodec::Vp9 => {
                "mp4"
            }
        };
        let mut list = "ffconcat version 1.0\n".to_owned();
        let mut is_complete = true;
        let mut bytes = 0;
        let seconds: f64 = runs.iter().map(|run| self.lasts(*run)).sum();
        let share = if seconds > 0.0 {
            (span.end - span.start) / seconds
        } else {
            0.0
        };
        let mut before = span.start;
        for (number, run) in runs.iter().enumerate() {
            let lasts = self.lasts(*run);
            let after = before + lasts * share;
            before = self.watch(attempt, *run, folder, &(before..after))?;
            let counts = format!("counts-{number}");
            if attempt.needs_counting() {
                let mut command = self.picture_alone(attempt, *run, folder)?;
                command
                    .args(attempt.run_options(1, &counts))
                    .args(PROGRESS)
                    .args(["-f", "null", "-"]);
                let counted = before + (after - before) * COUNTING_TAKES;
                self.encode(command, lasts, before..counted)?;
                before = counted;
            }
            let name = format!("picture-{number}.{muxer}");
            let path = folder.join(&name);
            let mut command = self.picture_alone(attempt, *run, folder)?;
            command
                .args(attempt.run_options(2, &counts))
                .args(["-map_metadata", "-1", "-map_chapters", "-1", "-f", muxer])
                .args(PROGRESS)
                .arg("-y")
                .arg(&path);
            let printed = self.encode(command, lasts, before..after)?;
            is_complete &= !printed.has_errors;
            bytes += std::fs::metadata(path)?.len();
            before = after;
            let _ = writeln!(list, "file '{name}'\nduration {lasts:.6}");
        }
        let is_list = runs.len() > 1;
        let path = if is_list {
            let path = folder.join("pictures.ffconcat");
            std::fs::write(&path, list)?;
            path
        } else {
            folder.join(format!("picture-0.{muxer}"))
        };
        let begins = match runs {
            // FFmpeg takes the first picture of a file as its start.
            [None] if self.source.picture.begins_later => {
                let report = ffprobe(&path, &[], self.cancel)?;
                let format = report.pointer("/format").unwrap_or(&Value::Null);
                media::seconds(format, "start_time").unwrap_or(0.0)
            }
            [None] => self.source.picture.begins.max(0.0),
            _ => 0.0,
        };
        Ok(Pictures {
            path,
            is_list,
            bytes,
            begins,
            is_complete,
        })
    }

    /// The start of a run that encodes the picture and nothing else.
    fn picture_alone(
        &self,
        attempt: &Attempt<'_>,
        run: Option<Run<'_>>,
        folder: &Path,
    ) -> Result<Command> {
        let mut writer = Writer::new()?;
        let drawing = self.drawing(attempt, run)?;
        self.open_source(&mut writer, &drawing, run);
        let index = self.source.picture.index;
        writer.write((0, index), index);
        draw(&mut writer.command, &drawing, folder)?;
        Ok(writer.command)
    }

    fn drawing<'a>(&self, attempt: &Attempt<'a>, run: Option<Run<'_>>) -> Result<Drawing<'a>> {
        Drawing::new(&self.source.picture, self.entry, attempt, run)
    }

    /// Open what `drawing` is made from.
    fn open_source(&self, writer: &mut Writer, drawing: &Drawing<'_>, run: Option<Run<'_>>) -> u32 {
        if let Some(card) = drawing.card {
            card.prepare(&mut writer.command);
        }
        let mut options = drawing.input();
        options.extend(self.entry.output.options.source());
        options.extend(run.into_iter().flat_map(Run::input));
        writer.open(&options, &self.source.path)
    }

    /// Write the artwork into `folder`, for the format that takes it only as
    /// files. Returns their names.
    fn attached_covers(&self, folder: &Path) -> Result<Vec<String>> {
        if self.entry.output.format != VideoFormat::Mkv || self.streams.covers.is_empty() {
            return Ok(Vec::new());
        }
        let mut writer = Writer::new()?;
        writer.open(&PLAIN, &self.source.path);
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

    /// The turn a copied picture is marked with, counterclockwise as FFmpeg
    /// has it, where it is another than the source's.
    fn written_turn(&self) -> Option<i32> {
        let more = match self.entry.turn {
            Turn::None => return None,
            Turn::Right => -90,
            Turn::Half => 180,
            Turn::Left => 90,
        };
        Some((self.source.picture.rotation + more).rem_euclid(360))
    }

    /// Watch how the picture moves, where it has to be steady, for the run that
    /// encodes `run` in `folder` afterwards. The fraction done goes through a
    /// part of `span`. Returns its end.
    fn watch(
        &self,
        attempt: &Attempt<'_>,
        run: Option<Run<'_>>,
        folder: &Path,
        span: &Range<f64>,
    ) -> Result<f64> {
        let drawing = self.drawing(attempt, run)?;
        let Some(filters) = &drawing.watching else {
            return Ok(span.start);
        };
        let mut writer = Writer::new()?;
        self.open_source(&mut writer, &drawing, run);
        let mut command = writer.command;
        command.args(["-map", &format!("0:{}", self.source.picture.index)]);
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
        self.encode(command, self.lasts(run), span.start..end)?;
        Ok(end)
    }

    /// The run that writes everything to `path` and `beside`. `run` is the only
    /// one, unless `prepared` has the pictures.
    fn command(
        &self,
        prepared: &Prepared,
        run: Option<Run<'_>>,
        path: &Path,
        beside: &[StagedFile],
    ) -> Result<Command> {
        let Self {
            source,
            entry,
            streams,
            piece,
            ..
        } = self;
        let format = entry.output.format;
        let options = &entry.output.options;
        let is_quicktime = matches!(format, VideoFormat::Mp4 | VideoFormat::Mov);
        let picture = &source.picture;

        let drawing = match streams.picture {
            Picture::Encoded(encoding) if prepared.pictures.is_none() => {
                Some(self.drawing(&self.attempt(encoding), run)?)
            }
            Picture::Encoded(_) | Picture::Kept => None,
        };
        let mut writer = Writer::new()?;
        match (piece, &drawing, run) {
            // For its tags and attached files, which come first.
            (Some(_), ..) => writer.open(&["-t", "1"], &source.path),
            (None, Some(drawing), None) => self.open_source(&mut writer, drawing, None),
            (None, ..) => writer.open(&self.kept_options(), &source.path),
        };
        let picture_from = self.open_picture(&mut writer, prepared, drawing.as_ref(), run);
        let sound_from = self.open_sound(&mut writer);
        let sounds: Vec<_> = prepared
            .sounds
            .iter()
            .map(|path| {
                let path = path.as_ref()?;
                Some(match piece {
                    Some(piece) => writer.open(&piece.of(0.0).input(), path),
                    None => writer.open(&PLAIN, path),
                })
            })
            .collect();
        let has_subtitles = !streams.subtitles.is_empty() || !streams.beside.is_empty();
        let (subtitles_from, subtitles_start) = match (piece, self.parts) {
            (Some(_), [first, .., last] | [first @ last]) if has_subtitles => {
                let start = (first.start - LONGEST_SUBTITLE).max(0.0);
                let length = last.stop - start;
                let options = ["-ss", &format!("{start:.6}"), "-t", &format!("{length:.6}")];
                (writer.open(&options, &source.path), start)
            }
            _ => (0, 0.0),
        };
        let chapters_from = if self.is_cut() {
            let path = prepared.path().join("chapters.txt");
            std::fs::write(&path, chapters(self.parts, &source.chapters))?;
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
            if let Some(input) = input {
                writer.write((input, 0), track.stream);
                writer.command.args([&format!("-c:a:{number}"), "copy"]);
                self.mark(&mut writer.command, 'a', number, track.stream);
            } else {
                writer.write((sound_from, track.stream), track.stream);
                writer
                    .command
                    .args(sound.options_alone(number, track.channels));
                if !sound.is_copy() {
                    writer.command.args(options.sound(number, number));
                }
            }
            if let Some(piece) = piece {
                let later = if input.is_some() {
                    0.0
                } else {
                    self.entry.sound_delay
                };
                writer
                    .command
                    .args([&format!("-bsf:a:{number}"), &piece.of(later).filters(false)]);
            }
            if input.is_some() || piece.is_some() || !sound.is_copy() {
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
        if self.entry.sound_delay > 0.0 && self.seconds() > 0.0 && piece.is_none() {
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

    /// The options of the input a picture is copied from.
    fn kept_options(&self) -> Vec<String> {
        let mut options = self.entry.output.options.source();
        if self.streams.picture != Picture::Kept {
            return options;
        }
        // AVI and raw streams tell no time for some frames.
        options.extend(["-fflags".to_owned(), "+genpts".to_owned()]);
        if let Some(turn) = self.written_turn() {
            options.push(format!("-display_rotation:{}", self.source.picture.index));
            options.push(turn.to_string());
        }
        options
    }

    /// The input and the stream the picture is taken from.
    fn open_picture(
        &self,
        writer: &mut Writer,
        prepared: &Prepared,
        drawing: Option<&Drawing<'_>>,
        run: Option<Run<'_>>,
    ) -> (u32, u32) {
        let index = self.source.picture.index;
        let Some(pictures) = &prepared.pictures else {
            let input = match (self.piece, drawing, run) {
                (Some(piece), ..) => {
                    let mut options = self.kept_options();
                    options.extend(piece.of(0.0).input());
                    writer.open(&options, &self.source.path)
                }
                (None, Some(drawing), Some(_)) => self.open_source(writer, drawing, run),
                (None, ..) => 0,
            };
            return (input, index);
        };
        let mut options = Vec::new();
        if pictures.is_list {
            options.extend(["-f".to_owned(), "concat".to_owned()]);
        }
        if let Some(piece) = self.piece {
            options.extend(piece.of(pictures.begins).input());
        } else if pictures.begins > 0.0 {
            options.extend(["-itsoffset".to_owned(), format!("{:.6}", pictures.begins)]);
        }
        (writer.open(&options, &pictures.path), 0)
    }

    /// The input with the sounds that go into the file as they are, or are only
    /// encoded: the source, opened again where they have to come at another time.
    fn open_sound(&self, writer: &mut Writer) -> u32 {
        let delay = self.entry.sound_delay;
        if let Some(piece) = self.piece {
            return writer.open(&piece.of(delay).input(), &self.source.path);
        }
        if delay == 0.0 || self.is_cut() || self.entry.output.changes_sound() {
            return 0;
        }
        let option = if delay > 0.0 { "-itsoffset" } else { "-ss" };
        writer.open(&[option, &format!("{:.6}", delay.abs())], &self.source.path)
    }

    /// The options for the picture. Returns the name MP4 files give it, for
    /// HEVC.
    fn write_picture(
        &self,
        writer: &mut Writer,
        prepared: &Prepared,
        drawing: Option<&Drawing<'_>>,
    ) -> Result<Option<&'static str>> {
        let picture = &self.source.picture;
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
                (picture.codec == "hevc").then_some(if picture.is_only_dolby_vision {
                    "dvh1"
                } else {
                    "hvc1"
                })
            }
            Picture::Encoded(encoding) => {
                if let Some(drawing) = drawing {
                    draw(command, drawing, prepared.path())?;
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
        if self.piece.is_some() || self.streams.picture != Picture::Kept {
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
            _ if self.is_cut() => cut_subtitle(command, number, self.parts, from, prepared.path()),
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
        if let Some(notes) = self.source.notes.get(&index) {
            command.args([&format!("-disposition:{kind}:{number}"), &notes.marks]);
        }
    }

    fn forget_measures(&self, command: &mut Command, kind: char, number: usize, index: u32) {
        let notes = self.source.notes.get(&index);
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
        let is_long = wanted > 0.0 && missing <= LEAST_MISSING.max(wanted * PART_MISSING);
        Ok(is_long && !printed.has_errors)
    }
}
