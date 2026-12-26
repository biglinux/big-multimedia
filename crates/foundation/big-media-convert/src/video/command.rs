//! The FFmpeg runs that make one file, and the check of what they made.
//!
//! One run writes it. Before that go, each to a file of ours, sounds that
//! change and pictures of parts far from each other.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use big_media_data::i18n::i18n;
use big_media_data::media_probe::LOCAL_INPUT_PROTOCOLS;
use serde_json::Value;

use super::parts::{Run, chapters, runs, seconds, subtitle_filters};
use super::picture::Drawing;
use super::sound::Changed;
use super::source::{Cover, VideoSource};
use super::streams::Streams;
use super::{Picture, PictureCodec, PictureEncoding, Turn, VideoEntry, VideoFormat, VideoJob};
use crate::error::{Error, Result};
use crate::filters::Chain;
use crate::media::{Cut, Identity, ffprobe, report};
use crate::process::{Cancel, Printed, run_in_background};
use crate::render::{PROGRESS, advanced, ffmpeg};

/// Largest source whose MP4 gets its index at the front, so that it plays while
/// it downloads. That writes the whole file a second time.
const LARGEST_FOR_THE_WEB: u64 = 4 << 30;
/// A new file shorter than its source by more than this many seconds, or this
/// part of it, misses what could not be read.
const LEAST_MISSING: f64 = 1.0;
const PART_MISSING: f64 = 0.02;
/// Part of the time that changing the sound takes, by a guess: far less than
/// the picture, except to clean it.
const SOUND_TAKES: f64 = 0.05;
const CLEANING_TAKES: f64 = 0.3;
/// Part of the time of a picture that watching how it moves takes.
const WATCHING_TAKES: f64 = 0.2;

/// One file on its way.
pub(super) struct Making<'a> {
    pub(super) source: &'a VideoSource,
    pub(super) entry: &'a VideoEntry,
    pub(super) job: &'a VideoJob,
    /// What to keep, in order. Empty for all of it.
    pub(super) parts: &'a [Cut],
    pub(super) chain: &'a Chain,
    pub(super) streams: &'a Streams<'a>,
    /// The file to write, alone in a folder of ours.
    pub(super) path: &'a Path,
    /// The files for [`Streams::beside`], in the same order.
    pub(super) beside: &'a [&'a Path],
    pub(super) cancel: &'a Cancel,
    /// Told the fraction done.
    pub(super) report: &'a dyn Fn(f64),
}

/// Files of ours that go into the new one.
struct Prepared {
    folder: tempfile::TempDir,
    /// Names of the artwork in `folder`, for the format that takes it so.
    covers: Vec<String>,
    /// The sounds, where they had to change.
    sounds: Vec<PathBuf>,
    /// FFmpeg's list of the pictures, where one run cannot make them.
    pictures: Option<PathBuf>,
    chapters: Option<PathBuf>,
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
    fn open(&mut self, options: &[&str], path: &Path) -> u32 {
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
fn read_option(command: &mut Command, name: &str, path: &Path, value: &str) -> Result<()> {
    std::fs::write(path, value)?;
    command.arg(format!("-/{name}")).arg(path);
    Ok(())
}

impl Making<'_> {
    /// Write the files. Returns whether all that was wanted of the source is
    /// in them.
    pub(super) fn run(&self) -> Result<bool> {
        // Beside the new file, where there is room for what a film holds.
        let folder = self.path.parent().unwrap_or(Path::new("/"));
        let folder = tempfile::tempdir_in(folder)?;
        let mut is_complete = true;
        let mut done = 0.0;

        let mut sounds = Vec::new();
        let has_sound = !self.streams.sounds.is_empty();
        if has_sound && (self.is_cut() || self.job.changes_sound()) {
            done = if self.chain.is_slow {
                CLEANING_TAKES
            } else {
                SOUND_TAKES
            };
            (sounds, is_complete) = Changed {
                source: self.source,
                streams: self.streams,
                parts: self.parts,
                chain: self.chain,
                standard_volume: self.job.effects.standard_volume,
                delay: self.entry.sound_delay,
                cancel: self.cancel,
                report: &|fraction| (self.report)(fraction * done),
            }
            .write(folder.path())?;
        }

        if let Some(name) = self.entry.look.table_name()
            && let Some(table) = &self.entry.look.table
        {
            std::fs::copy(table, folder.path().join(name))?;
        }
        let runs = runs(self.parts, self.entry.look.is_steady);
        let mut pictures = None;
        if let (Picture::Encoded(encoding), [_, _, ..]) = (&self.job.output.picture, &*runs) {
            let after = 0.98;
            let (list, was_read) = self.pictures(encoding, &runs, folder.path(), done..after)?;
            pictures = Some(list);
            is_complete &= was_read;
            done = after;
        } else if let Picture::Encoded(encoding) = &self.job.output.picture {
            let span = done..1.0;
            let run = runs.first().copied();
            done = self.watch(encoding, run, folder.path(), &span)?;
        }
        let chapters = if self.is_cut() {
            let path = folder.path().join("chapters.txt");
            std::fs::write(&path, chapters(self.parts, &self.source.chapters))?;
            Some(path)
        } else {
            None
        };
        let prepared = Prepared {
            covers: self.attached_covers(folder.path())?,
            sounds,
            pictures,
            chapters,
            folder,
        };
        let command = self.command(&prepared, runs.first().copied())?;
        let printed = self.encode(command, self.seconds(), done..1.0)?;
        Ok(self.check(&printed)? && is_complete)
    }

    fn is_cut(&self) -> bool {
        !self.parts.is_empty()
    }

    /// Length of the new file, 0 when unknown.
    fn seconds(&self) -> f64 {
        if self.is_cut() {
            seconds(self.parts)
        } else {
            self.source.seconds().unwrap_or(0.0)
        }
    }

    /// Run `command`, which writes `seconds` while the fraction done goes
    /// through `span`.
    fn encode(
        &self,
        command: Command,
        seconds: f64,
        span: std::ops::Range<f64>,
    ) -> Result<Printed> {
        let told = advanced(|reached| {
            if seconds > 0.0 {
                let fraction = (reached / seconds).clamp(0.0, 1.0);
                (self.report)(span.start + fraction * (span.end - span.start));
            }
        });
        run_in_background(self.cancel, vec![command], told)
    }

    /// Encode the parts of each of `runs` to a file in `folder`. Returns the
    /// list of them, and whether all of them was read.
    fn pictures(
        &self,
        encoding: &PictureEncoding,
        runs: &[Run<'_>],
        folder: &Path,
        span: std::ops::Range<f64>,
    ) -> Result<(PathBuf, bool)> {
        let muxer = match encoding.codec {
            PictureCodec::ProRes => "mov",
            PictureCodec::H264 | PictureCodec::Hevc | PictureCodec::Av1 | PictureCodec::Vp9 => {
                "mp4"
            }
        };
        let mut list = "ffconcat version 1.0\n".to_owned();
        let mut is_complete = true;
        let share = (span.end - span.start) / self.seconds();
        let mut before = span.start;
        for (number, run) in runs.iter().enumerate() {
            let name = format!("picture-{number}.{muxer}");
            let after = before + run.seconds() * share;
            before = self.watch(encoding, Some(*run), folder, &(before..after))?;
            let mut writer = Writer::new()?;
            writer.open(
                &run.input().each_ref().map(String::as_str),
                &self.source.path,
            );
            writer.write((0, self.source.picture.index), self.source.picture.index);
            self.draw(&mut writer.command, encoding, Some(*run), folder)?;
            writer
                .command
                .args(["-map_metadata", "-1", "-map_chapters", "-1", "-f", muxer])
                .args(PROGRESS)
                .arg(folder.join(&name));
            let printed = self.encode(writer.command, run.seconds(), before..after)?;
            is_complete &= !printed.has_errors;
            before = after;
            let _ = writeln!(list, "file '{name}'\nduration {:.6}", run.seconds());
        }
        let path = folder.join("pictures.ffconcat");
        std::fs::write(&path, list)?;
        Ok((path, is_complete))
    }

    /// Write the artwork into `folder`, for the format that takes it only as
    /// files. Returns their names.
    fn attached_covers(&self, folder: &Path) -> Result<Vec<String>> {
        if self.job.output.format != VideoFormat::Mkv || self.streams.covers.is_empty() {
            return Ok(Vec::new());
        }
        let mut writer = Writer::new()?;
        writer.open(&[], &self.source.path);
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
        run_in_background(self.cancel, vec![writer.command], |_| Ok(true))?;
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
    /// encodes `parts` in `folder` afterwards. The fraction done goes through a
    /// part of `span`. Returns its end.
    fn watch(
        &self,
        encoding: &PictureEncoding,
        parts: Option<Run<'_>>,
        folder: &Path,
        span: &std::ops::Range<f64>,
    ) -> Result<f64> {
        let drawing = Drawing::new(&self.source.picture, self.entry, encoding, parts)?;
        let Some(filters) = drawing.watching else {
            return Ok(span.start);
        };
        let input = parts.map(Run::input);
        let input = input
            .as_ref()
            .map(|input| input.each_ref().map(String::as_str));
        let mut writer = Writer::new()?;
        writer.open(input.as_ref().map_or(&[], |input| input), &self.source.path);
        let mut command = writer.command;
        command.args(["-map", &format!("0:{}", self.source.picture.index)]);
        read_option(
            &mut command,
            "filter:v",
            &folder.join("watching.filters"),
            &filters,
        )?;
        command
            .current_dir(folder)
            .args(PROGRESS)
            .args(["-f", "null", "-"]);
        let end = span.start + (span.end - span.start) * WATCHING_TAKES;
        let seconds = parts.map_or_else(|| self.seconds(), Run::seconds);
        self.encode(command, seconds, span.start..end)?;
        Ok(end)
    }

    /// The options that encode the first picture of an output. The filters go
    /// through a file in `folder`, where they find other files.
    fn draw(
        &self,
        command: &mut Command,
        encoding: &PictureEncoding,
        parts: Option<Run<'_>>,
        folder: &Path,
    ) -> Result<()> {
        let drawing = Drawing::new(&self.source.picture, self.entry, encoding, parts)?;
        // SVT-AV1 tells about itself outside FFmpeg's levels.
        command.env("SVT_LOG", "1");
        let path = folder.join("picture.filters");
        read_option(command, "filter:v:0", &path, &drawing.filters)?;
        command.current_dir(folder);
        command.args(drawing.encoder);
        Ok(())
    }

    /// The run that writes everything. `parts` are the only ones, unless
    /// `prepared` has the pictures.
    fn command(&self, prepared: &Prepared, parts: Option<Run<'_>>) -> Result<Command> {
        let Self {
            source,
            streams,
            job,
            ..
        } = self;
        let format = job.output.format;
        let is_quicktime = matches!(format, VideoFormat::Mp4 | VideoFormat::Mov);
        let picture = &source.picture;

        let mut writer = Writer::new()?;
        let rotation = format!("-display_rotation:{}", picture.index);
        let turn = self.written_turn().map(|turn| turn.to_string());
        let mut options = Vec::new();
        if job.output.picture == Picture::Kept {
            // AVI and raw streams tell no time for some frames.
            options.extend(["-fflags", "+genpts"]);
            if let Some(turn) = &turn {
                options.extend([rotation.as_str(), turn]);
            }
        }
        writer.open(&options, &source.path);
        let picture_from = match (&prepared.pictures, parts) {
            (Some(list), _) => (writer.open(&["-f", "concat"], list), 0),
            (None, Some(run)) => {
                let options = run.input();
                let options = options.each_ref().map(String::as_str);
                (writer.open(&options, &source.path), picture.index)
            }
            (None, None) => (0, picture.index),
        };
        let sound_from = self.open_sound(&mut writer);
        let sounds: Vec<_> = prepared
            .sounds
            .iter()
            .map(|path| writer.open(&[], path))
            .collect();
        let chapters = prepared
            .chapters
            .as_ref()
            .map_or(0, |path| writer.open(&["-f", "ffmetadata"], path));
        // Named, since FFmpeg leaves the date out by itself.
        writer.command.args(["-map_metadata", "0"]);
        writer
            .command
            .args(["-map_chapters", &chapters.to_string()]);

        writer.write(picture_from, picture.index);
        let hevc_name = self.write_picture(&mut writer, prepared, parts)?;
        if let Some(name) = hevc_name.filter(|_| is_quicktime) {
            // Apple's programs and some televisions know no other name.
            writer.command.args(["-tag:v:0", name]);
        }
        for (number, (track, sound)) in streams.sounds.iter().enumerate() {
            if let Some(&input) = sounds.get(number) {
                writer.write((input, 0), track.stream);
                writer.command.args([&format!("-c:a:{number}"), "copy"]);
                self.mark(&mut writer.command, 'a', number, track.stream);
            } else {
                writer.write((sound_from, track.stream), track.stream);
                writer
                    .command
                    .args(sound.options_alone(number, track.channels));
            }
            if !sounds.is_empty() || !sound.is_copy() {
                self.forget_measures(&mut writer.command, 'a', number, track.stream);
            }
        }
        for (number, (track, codec)) in streams.subtitles.iter().enumerate() {
            writer.write((0, track.index), track.index);
            writer.command.args([&format!("-c:s:{number}"), *codec]);
        }
        if self.is_cut() && !streams.subtitles.is_empty() {
            self.cut_subtitles(&mut writer.command, prepared)?;
        }
        self.write_attachments(&mut writer, prepared);

        if self.is_cut() || format == VideoFormat::Mp4 {
            // MP4 players would show it as a track of its own, and after a cut
            // it is wrong.
            let command = &mut writer.command;
            command.args(["-metadata", "timecode=", "-metadata:s:v:0", "timecode="]);
        }
        if let Some(place) = source.apple_place.as_ref().filter(|_| is_quicktime) {
            // FFmpeg drops Apple's own tags from these formats.
            writer
                .command
                .args(["-metadata", &format!("location={place}")]);
        }
        if is_quicktime && source.identity.size() <= LARGEST_FOR_THE_WEB {
            writer.command.args(["-movflags", "+faststart"]);
        }
        let mut command = writer.command;
        if self.entry.sound_delay > 0.0 && self.seconds() > 0.0 {
            // Else the sound goes on after the picture.
            command.args(["-t", &format!("{:.6}", self.seconds())]);
        }
        command.args(PROGRESS).arg("-y").arg(self.path);
        for (track, path) in streams.beside.iter().zip(self.beside) {
            command
                .args(["-map", &format!("0:{}", track.index)])
                .args(["-c:s", "subrip", "-f", "srt"]);
            if self.is_cut() {
                self.cut_subtitles(&mut command, prepared)?;
            }
            command.arg("-y").arg(path);
        }
        Ok(command)
    }

    /// The input with the sounds that go into the file as they are, or are only
    /// encoded: the source, opened again where they have to come at another time.
    fn open_sound(&self, writer: &mut Writer) -> u32 {
        let delay = self.entry.sound_delay;
        if delay == 0.0 || self.is_cut() || self.job.changes_sound() {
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
        parts: Option<Run<'_>>,
    ) -> Result<Option<&'static str>> {
        let picture = &self.source.picture;
        let command = &mut writer.command;
        match self.job.output.picture {
            Picture::Kept => {
                command.args(["-c:v:0", "copy"]);
                if picture.codec == "mpeg4" {
                    // AVI keeps two frames in one packet, which others do not.
                    command.args(["-bsf:v:0", "mpeg4_unpack_bframes"]);
                }
                if picture.is_dolby_vision {
                    // FFmpeg lets MP4 say so only when allowed beyond the
                    // standard.
                    command.args(["-strict", "unofficial"]);
                }
                Ok(
                    (picture.codec == "hevc").then_some(if picture.is_only_dolby_vision {
                        "dvh1"
                    } else {
                        "hvc1"
                    }),
                )
            }
            Picture::Encoded(encoding) => {
                if prepared.pictures.is_some() {
                    command.args(["-c:v:0", "copy"]);
                } else {
                    self.draw(command, &encoding, parts, prepared.folder.path())?;
                }
                self.mark(command, 'v', 0, picture.index);
                self.forget_measures(command, 'v', 0, picture.index);
                Ok((encoding.codec == PictureCodec::Hevc).then_some("hvc1"))
            }
        }
    }

    /// The option that keeps, of the subtitles of an output, those of the parts.
    fn cut_subtitles(&self, command: &mut Command, prepared: &Prepared) -> Result<()> {
        let path = prepared.folder.path().join("subtitle.filters");
        read_option(command, "bsf:s", &path, &subtitle_filters(self.parts))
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
            command
                .arg("-attach")
                .arg(prepared.folder.path().join(name));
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

    /// Whether the new file, which has to play, holds all that was wanted.
    fn check(&self, printed: &Printed) -> Result<bool> {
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
        let decoded = ffprobe(self.path, &decoded, self.cancel).map_err(|error| match error {
            Error::Cancelled => error,
            Error::Failed { details, .. } => unreadable(details),
        })?;
        let frames = decoded.get("frames").and_then(Value::as_array);
        let made = VideoSource::read(
            self.path,
            Identity::of(self.path)?,
            &report(self.path, self.cancel)?,
        )?;
        let streams = self.streams;
        if frames.is_none_or(Vec::is_empty)
            || made.sounds().len() != streams.sounds.len()
            || made.subtitles.len() != streams.subtitles.len()
        {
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
