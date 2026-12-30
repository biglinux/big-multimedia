//! The subtitles of a video, as files beside the new one or in place of it.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

use big_media_data::media_probe::LOCAL_INPUT_PROTOCOLS;
use big_media_data::staging::StagedFile;

use super::command::read_option;
use super::parts::{is_in_order, seconds, subtitle_filters};
use super::source::{SubtitleTrack, VideoSource};
use super::{Loss, Subtitles, VideoEntry};
use crate::error::Result;
use crate::media::Cut;
use crate::news::Step;
use crate::output::{Placed, with_addition, with_ending};
use crate::process::{Cancel, Tell, run_in_background};
use crate::render::{PROGRESS, advanced, ffmpeg};

/// FFmpeg's name of the codec of text files.
const TEXT: &str = "subrip";

impl VideoSource {
    /// The subtitles that `entry` keeps in `parts`, each with FFmpeg's name of
    /// the codec it goes in, `copy` for its own. `losses` gets the others.
    pub(super) fn subtitles_kept(
        &self,
        entry: &VideoEntry,
        parts: &[Cut],
        losses: &mut BTreeSet<Loss>,
    ) -> Vec<(&SubtitleTrack, &'static str)> {
        let is_cut = !parts.is_empty();
        let can_follow = is_in_order(parts);
        let mut kept = Vec::new();
        for track in &self.subtitles {
            let codec = match entry.output.subtitles {
                _ if entry.clip.left_out.contains(&track.stream) => None,
                // Pictures do not say how long they are shown.
                _ if is_cut && !(can_follow && track.is_text()) => None,
                Subtitles::Inside => entry.output.format.subtitles(track),
                Subtitles::Beside | Subtitles::Alone => track.is_text().then_some(TEXT),
                Subtitles::None => None,
            };
            let Some(codec) = codec else {
                losses.insert(Loss::Subtitles(track.stream));
                continue;
            };
            if track.has_style() && codec != "copy" {
                losses.insert(Loss::SubtitleStyle(track.stream));
            }
            kept.push((track, codec));
        }
        kept
    }
}

/// FFmpeg's options that write `track` of the input `from` as a text file.
pub(super) fn as_text(from: u32, track: &SubtitleTrack) -> [String; 6] {
    let track = format!("{from}:{}", track.stream);
    ["-map", &track, "-c:s", TEXT, "-f", "srt"].map(str::to_owned)
}

/// Keep, of the subtitles `number` of an output of `command`, those shown in
/// `parts`. The source is read from the second `from`.
pub(super) fn cut_subtitle(
    command: &mut Command,
    number: usize,
    parts: &[Cut],
    from: f64,
    folder: &Path,
) -> Result<()> {
    let path = folder.join("subtitle.filters");
    let filters = subtitle_filters(parts, from);
    read_option(command, &format!("bsf:s:{number}"), &path, &filters)
}

/// Write `tracks` of `source`, or what `parts` have of them, each to a file of
/// its own that goes beside `wanted`. Also tells whether all of it was read.
pub(super) fn extract(
    source: &VideoSource,
    tracks: &[&SubtitleTrack],
    parts: &[Cut],
    wanted: &Path,
    cancel: &Cancel,
    tell: Tell<'_>,
) -> Result<(Vec<StagedFile>, bool)> {
    let folder = tempfile::tempdir()?;
    let mut command = ffmpeg()?;
    command
        .args(LOCAL_INPUT_PROTOCOLS)
        .arg("-i")
        .arg(&source.path)
        .args(PROGRESS);
    let mut files = Vec::with_capacity(tracks.len());
    for track in tracks {
        let file = StagedFile::new(&with_addition(&wanted.with_extension("srt"), ""))?;
        command.args(as_text(0, track));
        if !parts.is_empty() {
            cut_subtitle(&mut command, 0, parts, 0.0, folder.path())?;
        }
        command.arg("-y").arg(file.path());
        files.push(file);
    }
    let lasts = if parts.is_empty() {
        source.seconds().unwrap_or(0.0)
    } else {
        seconds(parts)
    };
    let told = advanced(|reached, frames_per_second| {
        if lasts > 0.0 {
            tell(Step::Reached {
                fraction: (reached / lasts).clamp(0.0, 1.0),
                frames_per_second,
            });
        }
    });
    let printed = run_in_background(cancel, vec![command], tell, told)?;
    Ok((files, !printed.has_errors))
}

/// Give `files`, whose names end in `ends`, names that go with that of `video`.
pub(super) fn place(
    placed: &mut Placed,
    files: &[StagedFile],
    ends: &[OsString],
    video: &Path,
    cancel: &Cancel,
) -> Result<()> {
    for (file, end) in files.iter().zip(ends) {
        if std::fs::metadata(file.path())?.len() == 0 {
            // A track can hold no line at all.
            continue;
        }
        let name = with_ending(video.file_stem().unwrap_or_default(), end);
        placed.add(file, &video.with_file_name(name), cancel)?;
    }
    Ok(())
}

/// What follows the name of the video in the name of each of `tracks`, as
/// players look for it: `.por.srt`, `.por2.srt` and `.por.forced.srt`.
pub(super) fn subtitle_ends(tracks: &[&SubtitleTrack]) -> Vec<OsString> {
    let mark = |track: &SubtitleTrack| {
        let is_code = (2..=3).contains(&track.language.len())
            && track
                .language
                .bytes()
                .all(|byte| byte.is_ascii_alphabetic());
        let language = if is_code { &track.language } else { "und" };
        (language.to_owned(), track.is_forced)
    };
    let marks: Vec<_> = tracks.iter().map(|track| mark(track)).collect();
    marks
        .iter()
        .enumerate()
        .map(|(place, (language, is_forced))| {
            let before = marks[..place]
                .iter()
                .filter(|other| **other == (language.clone(), *is_forced))
                .count();
            let number = if before > 0 {
                (before + 1).to_string()
            } else {
                String::new()
            };
            let forced = if *is_forced { ".forced" } else { "" };
            format!(".{language}{number}{forced}.srt").into()
        })
        .collect()
}
