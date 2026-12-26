//! The videos of a job, one after another: an encoder uses every core.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use big_media_data::i18n::i18n;
use big_media_data::staging::StagedFile;
use big_media_engines::media_files::extension;

use super::command::Making;
use super::source::{SubtitleTrack, VideoSource};
use super::{Loss, VideoEntry, VideoJob, VideoOutput};
use crate::batch::{Original, Progress};
use crate::error::{Error, Result};
use crate::job::Originals;
use crate::media::Identity;
use crate::originals::{Read, remove_originals};
use crate::output::{name_beside, publish_with};
use crate::process::Cancel;

/// A video that was converted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvertedVideo {
    /// The video, then the subtitles beside it.
    pub outputs: Vec<PathBuf>,
    /// What the video does not have of its source.
    pub losses: BTreeSet<Loss>,
    /// All of the source was read.
    pub is_complete: bool,
    /// What became of the source, when the job asked to remove it.
    pub original: Option<Original>,
}

/// Convert every video of `job` and give each one's outcome, in order. A
/// failure stops only its own video. `remove` takes a source to where
/// [`VideoJob::originals`] says.
pub fn convert_videos(
    job: &VideoJob,
    cancel: &Cancel,
    report: &dyn Fn(Progress),
    remove: &dyn Fn(&Path) -> io::Result<()>,
) -> Vec<std::result::Result<ConvertedVideo, Error>> {
    let (mut outcomes, reads): (Vec<_>, Vec<_>) = job
        .entries
        .iter()
        .enumerate()
        .map(|(number, entry)| {
            let report = |fraction| {
                report(Progress {
                    entry: number,
                    fraction,
                });
            };
            match convert(job, entry, cancel, &report) {
                Ok((converted, read)) => (Ok(converted), Some(read)),
                Err(error) => (Err(error), None),
            }
        })
        .unzip();
    if job.originals != Originals::Keep && !cancel.is_cancelled() {
        let sources: Vec<_> = job.entries.iter().map(|entry| &*entry.path).collect();
        let permanently = job.originals == Originals::Delete;
        let originals = remove_originals(&sources, &reads, permanently, remove);
        for (outcome, original) in outcomes.iter_mut().zip(originals) {
            if let Ok(converted) = outcome {
                converted.original = original;
            }
        }
    }
    outcomes
}

fn convert(
    job: &VideoJob,
    entry: &VideoEntry,
    cancel: &Cancel,
    report: &dyn Fn(f64),
) -> Result<(ConvertedVideo, Read)> {
    let source = VideoSource::open(&entry.path, cancel)?;
    let streams = source.streams(entry, &job.output)?;
    let wanted = wanted_path(entry, &job.output)?;
    let staged = StagedFile::new(&wanted)?;
    let subtitles = streams
        .beside
        .iter()
        .map(|_| StagedFile::new(&wanted.with_extension("srt")))
        .collect::<io::Result<Vec<_>>>()?;
    let is_complete = Making {
        source: &source,
        entry,
        output: &job.output,
        streams: &streams,
        path: staged.path(),
        beside: &subtitles.iter().map(StagedFile::path).collect::<Vec<_>>(),
        cancel,
        report,
    }
    .run()?;
    if Identity::of(&entry.path).ok() != Some(source.identity) {
        return Err(Error::new(i18n(
            "The source changed during conversion. No output was published; add the file again.",
        )));
    }
    let ends = subtitle_ends(&streams.beside);
    // A track can hold no line at all.
    let beside: Vec<_> = subtitles
        .into_iter()
        .zip(ends)
        .filter(|(file, _)| std::fs::metadata(file.path()).is_ok_and(|file| file.len() > 0))
        .collect();
    let (outputs, is_durable) = publish_with(&staged, &wanted, &beside, cancel)?;
    report(1.0);
    let reason = if !is_complete {
        Some(i18n(
            "Part of the original may not have been read, so the original was kept.",
        ))
    } else if !streams.losses.is_subset(&job.accepted) {
        Some(i18n(
            "The converted file holds only part of the original, so the original was kept.",
        ))
    } else if !is_durable {
        Some(i18n(
            "The converted file could not be verified, so the original was kept.",
        ))
    } else {
        None
    };
    let read = Read {
        identity: source.identity,
        stream: source.picture.index,
        tracks: 1,
        loss: reason,
        outputs: outputs.clone(),
    };
    let converted = ConvertedVideo {
        outputs,
        losses: streams.losses,
        is_complete,
        original: None,
    };
    Ok((converted, read))
}

/// Where the file made from `entry` is wanted.
fn wanted_path(entry: &VideoEntry, output: &VideoOutput) -> io::Result<PathBuf> {
    let made = output.format.extension();
    let mark = if extension(&entry.path).as_deref() == Some(made) {
        "-converted"
    } else {
        ""
    };
    let stem = entry.path.file_stem().unwrap_or_default();
    let mut name = name_beside(&entry.path, output.folder.as_deref(), stem).into_os_string();
    name.push(format!("{mark}.{made}"));
    std::path::absolute(name)
}

/// What follows the name of the video in the name of each of `tracks`, as
/// players look for it: `.por.srt`, `.por2.srt` and `.por.forced.srt`.
fn subtitle_ends(tracks: &[&SubtitleTrack]) -> Vec<OsString> {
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
