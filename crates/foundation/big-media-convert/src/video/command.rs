//! The FFmpeg run that makes one file, and the check of what it made.

use std::path::Path;
use std::process::Command;

use big_media_data::i18n::i18n;
use big_media_data::media_probe::LOCAL_INPUT_PROTOCOLS;
use serde_json::Value;

use super::picture::Drawing;
use super::source::{Cover, VideoSource};
use super::streams::{SoundAs, Streams};
use super::{
    Picture, PictureCodec, SoundCodec, SoundEncoding, Turn, VideoEntry, VideoFormat, VideoOutput,
};
use crate::encoding::OPUS_LAYOUTS;
use crate::error::{Error, Result};
use crate::job::Channels;
use crate::media::{Identity, ffprobe, report};
use crate::process::{Cancel, Printed, run_in_background};
use crate::render::{PROGRESS, advanced, ffmpeg};

/// Largest source whose MP4 gets its index at the front, so that it plays while
/// it downloads. That writes the whole file a second time.
const LARGEST_FOR_THE_WEB: u64 = 4 << 30;
/// A new file shorter than its source by more than this many seconds, or this
/// part of it, misses what could not be read.
const LEAST_MISSING: f64 = 1.0;
const PART_MISSING: f64 = 0.02;

/// One file on its way.
pub(super) struct Making<'a> {
    pub(super) source: &'a VideoSource,
    pub(super) entry: &'a VideoEntry,
    pub(super) output: &'a VideoOutput,
    pub(super) streams: &'a Streams<'a>,
    /// The file to write, alone in a folder of ours.
    pub(super) path: &'a Path,
    /// The files for [`Streams::beside`], in the same order.
    pub(super) beside: &'a [&'a Path],
    pub(super) cancel: &'a Cancel,
    /// Told the fraction done.
    pub(super) report: &'a dyn Fn(f64),
}

impl SoundCodec {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Aac => "aac",
            Self::Opus => "opus",
            Self::Ac3 => "ac3",
        }
    }
}

impl SoundEncoding {
    /// In kbit/s, for a track that has `channels`.
    fn bitrate_of(self, channels: u32) -> u32 {
        let channels = self.channels.map_or(channels, |chosen| chosen as u32);
        self.bitrate.unwrap_or(match (self.codec, channels) {
            (SoundCodec::Aac, _) => 64 * channels,
            (SoundCodec::Opus, _) => 48 * channels,
            (SoundCodec::Ac3, 0..=2) => 96 * channels,
            (SoundCodec::Ac3, _) => 448,
        })
    }
}

impl Making<'_> {
    /// Write the files. Returns whether all of the source is in them.
    pub(super) fn run(&self) -> Result<bool> {
        // Beside the new file, where there is room for what a film holds.
        let folder = self.path.parent().unwrap_or(Path::new("/"));
        let folder = tempfile::tempdir_in(folder)?;
        let covers = self.attached_covers(folder.path())?;
        let seconds = self.source.seconds().unwrap_or(0.0);
        let told = advanced(|reached| {
            if seconds > 0.0 {
                (self.report)((reached / seconds).clamp(0.0, 1.0));
            }
        });
        let printed = run_in_background(
            self.cancel,
            vec![self.command(folder.path(), &covers)?],
            told,
        )?;
        self.check(&printed)
    }

    /// Write the artwork into `folder`, for the format that takes it only as
    /// files. Returns their names.
    fn attached_covers(&self, folder: &Path) -> Result<Vec<String>> {
        if self.output.format != VideoFormat::Mkv || self.streams.covers.is_empty() {
            return Ok(Vec::new());
        }
        let mut command = self.opened()?;
        let mut names = Vec::new();
        for (number, Cover { index, codec }) in self.streams.covers.iter().enumerate() {
            let kind = if codec == "png" { "png" } else { "jpg" };
            // Players look for this name.
            let name = match number {
                0 => format!("cover.{kind}"),
                _ => format!("cover-{number}.{kind}"),
            };
            command
                .args(["-map", &format!("0:{index}"), "-c", "copy", "-f", "image2"])
                .args(["-update", "1", "-y"])
                .arg(folder.join(&name));
            names.push(name);
        }
        run_in_background(self.cancel, vec![command], |_| Ok(true))?;
        Ok(names)
    }

    /// FFmpeg with the source as its input.
    fn opened(&self) -> Result<Command> {
        let mut command = ffmpeg()?;
        if self.output.picture == Picture::Kept {
            // AVI and raw streams tell no time for some frames.
            command.args(["-fflags", "+genpts"]);
            if let Some(turn) = self.written_turn() {
                let option = format!("-display_rotation:{}", self.source.picture.index);
                command.args([&option, &turn.to_string()]);
            }
        }
        command
            .args(LOCAL_INPUT_PROTOCOLS)
            .arg("-i")
            .arg(&self.source.path);
        Ok(command)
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

    /// The run that writes everything, with `covers` out of `folder`.
    fn command(&self, folder: &Path, covers: &[String]) -> Result<Command> {
        let Self {
            source,
            streams,
            output,
            ..
        } = self;
        let format = output.format;
        let is_quicktime = matches!(format, VideoFormat::Mp4 | VideoFormat::Mov);
        // SVT-AV1 tells about itself outside FFmpeg's levels.
        let mut command = self.opened()?;
        command.env("SVT_LOG", "1");
        let map = |command: &mut Command, index: u32| {
            command.args(["-map", &format!("0:{index}")]);
        };
        // Named, since FFmpeg leaves the date out by itself.
        command.args(["-map_metadata", "0", "-map_chapters", "0"]);

        map(&mut command, source.picture.index);
        let hevc_name = match output.picture {
            Picture::Kept => {
                command.args(["-c:v:0", "copy"]);
                if source.picture.codec == "mpeg4" {
                    // AVI keeps two frames in one packet, which others do not.
                    command.args(["-bsf:v:0", "mpeg4_unpack_bframes"]);
                }
                if source.picture.is_dolby_vision && is_quicktime {
                    // FFmpeg writes what says so only when allowed beyond the standard.
                    command.args(["-strict", "unofficial"]);
                }
                (source.picture.codec == "hevc").then_some(if source.picture.is_only_dolby_vision {
                    "dvh1"
                } else {
                    "hvc1"
                })
            }
            Picture::Encoded(encoding) => {
                let drawing = Drawing::new(&source.picture, self.entry, &encoding)?;
                command.args(["-filter:v:0", &drawing.filters]);
                command.args(drawing.encoder);
                for name in &source.picture.measures {
                    command.args(["-metadata:s:v:0", &format!("{name}=")]);
                }
                (encoding.codec == PictureCodec::Hevc).then_some("hvc1")
            }
        };
        if let Some(name) = hevc_name.filter(|_| is_quicktime) {
            // Apple's programs and some televisions know no other name.
            command.args(["-tag:v:0", name]);
        }
        if let Some(place) = source.apple_place.as_ref().filter(|_| is_quicktime) {
            // FFmpeg drops Apple's own tags from these formats.
            command.args(["-metadata", &format!("location={place}")]);
        }
        if format == VideoFormat::Mp4 {
            // Players would show it as a track of its own.
            command.args(["-metadata", "timecode=", "-metadata:s:v:0", "timecode="]);
        }

        for (number, (track, sound)) in streams.sounds.iter().enumerate() {
            map(&mut command, track.stream);
            command.args(sound_arguments(number, track.channels, *sound));
        }
        for (number, (track, codec)) in streams.subtitles.iter().enumerate() {
            map(&mut command, track.index);
            command.args([&format!("-c:s:{number}"), *codec]);
        }
        for &index in streams.attachments {
            map(&mut command, index);
        }
        command.args(["-c:t", "copy"]);
        for (number, name) in covers.iter().enumerate() {
            let track = format!("-metadata:s:t:{}", streams.attachments.len() + number);
            let kind = if name.ends_with("png") { "png" } else { "jpeg" };
            command.arg("-attach").arg(folder.join(name));
            command.args([&track, &format!("mimetype=image/{kind}")]);
            command.args([&track, &format!("filename={name}")]);
        }
        if covers.is_empty() {
            for (number, cover) in streams.covers.iter().enumerate() {
                let number = number + 1;
                map(&mut command, cover.index);
                command
                    .args([&format!("-c:v:{number}"), "copy"])
                    .args([&format!("-disposition:v:{number}"), "attached_pic"]);
            }
        }
        if is_quicktime && source.identity.size() <= LARGEST_FOR_THE_WEB {
            command.args(["-movflags", "+faststart"]);
        }
        command.args(PROGRESS).arg("-y").arg(self.path);
        for (track, path) in streams.beside.iter().zip(self.beside) {
            map(&mut command, track.index);
            command
                .args(["-c:s", "subrip", "-f", "srt", "-y"])
                .arg(path);
        }
        Ok(command)
    }

    /// Whether the new file, which has to play, holds all of the source.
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
        let is_complete = match (self.source.seconds(), made.seconds()) {
            (Some(wanted), Some(written)) => {
                wanted - written <= LEAST_MISSING.max(wanted * PART_MISSING)
            }
            _ => false,
        };
        Ok(is_complete && !printed.has_errors)
    }
}

/// The options for the sound track `number` of the output, which has
/// `channels` in the source.
fn sound_arguments(number: usize, channels: u32, sound: SoundAs) -> Vec<String> {
    let codec = |name: &str| vec![format!("-c:a:{number}"), name.to_owned()];
    let SoundAs::Encoded(encoding) = sound else {
        return codec(if sound == SoundAs::Copy {
            "copy"
        } else {
            "flac"
        });
    };
    let mut arguments = codec(match encoding.codec {
        SoundCodec::Opus => "libopus",
        SoundCodec::Aac | SoundCodec::Ac3 => encoding.codec.name(),
    });
    arguments.push(format!("-b:a:{number}"));
    arguments.push(format!("{}k", encoding.bitrate_of(channels)));
    match encoding.channels {
        Some(chosen @ (Channels::Mono | Channels::Stereo)) => {
            arguments.push(format!("-ac:a:{number}"));
            arguments.push((chosen as u32).to_string());
        }
        None if encoding.codec == SoundCodec::Opus && channels > 2 => {
            arguments.push(format!("-filter:a:{number}"));
            arguments.push(format!("aformat=channel_layouts={OPUS_LAYOUTS}"));
        }
        None => {}
    }
    arguments
}
