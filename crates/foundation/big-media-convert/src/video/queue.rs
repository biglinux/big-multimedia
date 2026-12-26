//! The videos of a job, one after another: an encoder uses every core.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use big_media_data::i18n::i18n;
use big_media_engines::media_files::extension;

use super::command::{Making, Written};
use super::parts::placed;
use super::source::{SubtitleTrack, VideoSource};
use super::streams::Streams;
use super::{Loss, VideoEntry, VideoJob, VideoOutput};
use crate::batch::{Original, Progress};
use crate::error::{Error, Result};
use crate::filters::invalid;
use crate::job::{CutUse, Originals};
use crate::media::{Cut, Identity};
use crate::originals::{Read, remove_originals};
use crate::output::{Placed, name_beside, with_addition};
use crate::process::Cancel;

/// A video that was converted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvertedVideo {
    /// The video, then the subtitles beside it; for parts that are files of
    /// their own, one after the other.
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
    if !(-10.0..=10.0).contains(&entry.sound_delay) {
        return Err(invalid());
    }
    let mut source = VideoSource::open(&entry.path, cancel)?;
    if job.output.limit.is_some() {
        source.measure(cancel)?;
    }
    let chain = job.chain()?;
    let parts = placed(&source, &entry.cuts, job.cuts)?;
    let wanted = wanted_path(entry, &job.output)?;
    let files: Vec<(&[Cut], PathBuf)> = if job.cuts.used_for == CutUse::Separate && parts.len() > 1
    {
        let file = |(number, part)| {
            let wanted = with_addition(&wanted, &format!("_segment{}", number + 1));
            (std::slice::from_ref(part), wanted)
        };
        parts.iter().enumerate().map(file).collect()
    } else {
        vec![(&parts, wanted)]
    };
    let mut written = Vec::with_capacity(files.len());
    let mut losses = BTreeSet::new();
    let count = files.len() as f64;
    for (number, (parts, wanted)) in files.into_iter().enumerate() {
        let furthest = Cell::new(0.0);
        let making = |streams: &Streams<'_>, way| {
            Making {
                source: &source,
                entry,
                job,
                parts,
                piece: None,
                chain: &chain,
                streams,
                wanted: &wanted,
                cancel,
                report: &|fraction| {
                    // What was made for nothing does not take it back.
                    furthest.set(fraction.max(furthest.get()));
                    report((number as f64 + furthest.get()) / count);
                },
            }
            .run(way)
        };
        let mut is_made = false;
        for way in source.ways(entry, job) {
            let streams = source.streams(entry, job, parts, way)?;
            let Some(files) = making(&streams, way)? else {
                continue;
            };
            let ends = subtitle_ends(&streams.beside);
            written.extend(files.into_iter().map(|file| (file, ends.clone())));
            losses.extend(streams.losses);
            is_made = true;
            break;
        }
        if !is_made {
            return Err(Error::new(i18n(
                "This video does not fit in the size chosen. Choose a larger size, or let it become several files.",
            )));
        }
    }
    if Identity::of(&entry.path).ok() != Some(source.identity) {
        return Err(Error::new(i18n(
            "The source changed during conversion. No output was published; add the file again.",
        )));
    }
    let (outputs, is_durable) = publish(&written, cancel)?;
    report(1.0);
    let is_complete = written.iter().all(|(one, _)| one.is_complete);
    let reason = if !is_complete {
        Some(i18n(
            "Part of the original may not have been read, so the original was kept.",
        ))
    } else if !parts.is_empty() || !losses.is_subset(&job.accepted) {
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
        losses,
        is_complete,
        original: None,
    };
    Ok((converted, read))
}

/// Give the files of `written` their names, all or none. With each go the ends
/// of the names of its subtitles. Also tells whether all would outlive a power
/// cut.
fn publish(written: &[(Written, Vec<OsString>)], cancel: &Cancel) -> Result<(Vec<PathBuf>, bool)> {
    let mut placed = Placed::default();
    for (one, ends) in written {
        let video = placed.add(&one.file, &one.wanted, cancel)?;
        for (file, end) in one.beside.iter().zip(ends) {
            if std::fs::metadata(file.path())?.len() == 0 {
                // A track can hold no line at all.
                continue;
            }
            let mut name = video.file_stem().unwrap_or_default().to_owned();
            name.push(end);
            placed.add(file, &video.with_file_name(name), cancel)?;
        }
    }
    placed.keep(cancel)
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
