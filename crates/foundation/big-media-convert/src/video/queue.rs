//! The videos of a job, one after another: an encoder uses every core.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use big_media_data::i18n::i18n;
use serde::{Deserialize, Serialize};

use super::card::Card;
use super::command::{Making, Written};
use super::parts::placed;
use super::picture::is_tone_mapped;
use super::source::{SubtitleTrack, VideoSource};
use super::streams::Streams;
use super::{
    Encoder, Loss, Picture, PictureCodec, PictureEncoding, VideoEntry, VideoJob, VideoOutput,
};
use crate::batch::Original;
use crate::error::{Error, Result};
use crate::filters::invalid;
use crate::job::{CutUse, Originals};
use crate::media::{Cut, Identity};
use crate::news::{News, Step};
use crate::originals::{Read, remove_originals};
use crate::output::{Placed, name_beside, with_addition};
use crate::process::{Cancel, Tell};

/// A video that was converted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConvertedVideo {
    /// The video, then the subtitles beside it; for parts that are files of
    /// their own, one after the other.
    #[serde(with = "crate::paths::list")]
    pub outputs: Vec<PathBuf>,
    /// In bytes, of each of [`Self::outputs`].
    pub sizes: Vec<u64>,
    /// What the video does not have of its source.
    pub losses: BTreeSet<Loss>,
    /// All of the source was read.
    pub is_complete: bool,
    /// What encoded the picture; `None` where it was copied.
    pub encoded_by: Option<EncodedBy>,
    /// What became of the source, when the job asked to remove it.
    pub original: Option<Original>,
}

/// What encoded a picture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EncodedBy {
    /// The video card.
    Card,
    /// The processor, as asked or because no card can.
    Processor,
    /// The processor, after the video card failed so.
    ProcessorInstead(Error),
}

/// Convert every video of `job` and give each one's outcome, in order. A
/// failure stops only its own video. `remove` takes a source to where
/// [`VideoJob::originals`] says.
pub fn convert_videos(
    job: &VideoJob,
    cancel: &Cancel,
    report: &dyn Fn(News<ConvertedVideo>),
    remove: &dyn Fn(&Path) -> io::Result<()>,
) -> Vec<std::result::Result<ConvertedVideo, Error>> {
    let mut cards = Cards::default();
    let (mut outcomes, reads): (Vec<_>, Vec<_>) = job
        .entries
        .iter()
        .enumerate()
        .map(|(number, entry)| {
            let tell = |step: Step<'_>| report(step.news(number));
            let (made, read) = match convert(entry, job.originals, &mut cards, cancel, &tell) {
                Ok((converted, read)) => (Ok(converted), Some(read)),
                Err(error) => (Err(error), None),
            };
            report(News::Finished(number, made.clone()));
            (made, read)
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

/// The card for each codec asked for so far.
#[derive(Default)]
struct Cards(Vec<(Encoder, PictureCodec, Option<Card>)>);

impl Cards {
    fn best(&mut self, encoder: &Encoder, codec: PictureCodec, cancel: &Cancel) -> Option<Card> {
        let known =
            |(one, other, _): &&(Encoder, PictureCodec, _)| one == encoder && *other == codec;
        if let Some((.., card)) = self.0.iter().find(known) {
            return card.clone();
        }
        // Once cancelled, no video begins.
        let card = Card::choose(encoder, codec, cancel).unwrap_or_default();
        self.0.push((encoder.clone(), codec, card.clone()));
        card
    }
}

fn convert(
    entry: &VideoEntry,
    originals: Originals,
    cards: &mut Cards,
    cancel: &Cancel,
    tell: Tell<'_>,
) -> Result<(ConvertedVideo, Read)> {
    if !(-10.0..=10.0).contains(&entry.sound_delay) {
        return Err(invalid());
    }
    let mut source = VideoSource::open(&entry.path, cancel)?;
    if entry.output.limit.is_some() {
        source.measure(cancel)?;
    }
    let parts = placed(&source, &entry.cuts, entry.output.marked)?;
    let furthest = Cell::new(0.0);
    let tell = |mut step: Step<'_>| {
        if let Step::Reached { fraction, .. } = &mut step {
            // What was made for nothing does not take it back.
            *fraction = fraction.max(furthest.get());
            furthest.set(*fraction);
        }
        tell(step);
    };
    let encoding = source.ways(entry).into_iter().find_map(|way| {
        let Picture::Encoded(encoding) = source.picture_on(way, entry) else {
            return None;
        };
        Some(encoding)
    });
    let ways = match encoding {
        Some(PictureEncoding { codec, .. })
            if let Some(card) = cards.best(&entry.output.encoder, codec, cancel) =>
        {
            let needs_tone_map = is_tone_mapped(source.picture.range(entry.brightness), codec);
            // Else the original could leave for a file that lost part of it.
            let tells_damage = originals != Originals::Keep || entry.output.is_decoded_apart;
            card.ways(&source, needs_tone_map, tells_damage, cancel)?
        }
        _ => Vec::new(),
    };
    let mut ways = ways.into_iter();
    let mut encoded_by = EncodedBy::Processor;
    let made = loop {
        let card = ways.next();
        match make(entry, &source, &parts, card.as_ref(), cancel, &tell) {
            Err(error) if card.is_some() && !is_lasting(&error) => {
                log::warn!("the video card failed: {error:?}");
                encoded_by = EncodedBy::ProcessorInstead(error);
            }
            made => {
                if card.is_some() {
                    encoded_by = EncodedBy::Card;
                }
                break made?;
            }
        }
    };
    let Made {
        written,
        losses,
        is_encoded,
    } = made;
    if Identity::of(&entry.path).ok() != Some(source.identity) {
        return Err(Error::new(i18n(
            "The source changed during conversion. No output was published; add the file again.",
        )));
    }
    let (outputs, is_durable) = publish(&written, &entry.path, cancel)?;
    tell(Step::at(1.0));
    let is_complete = written.iter().all(|(one, _)| one.is_complete);
    let reason = if !is_complete {
        Some(i18n(
            "Part of the original may not have been read, so the original was kept.",
        ))
    } else if !parts.is_empty() || !losses.is_subset(&entry.accepted) {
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
    let sizes = outputs.iter().map(|output| Ok(output.metadata()?.len()));
    let converted = ConvertedVideo {
        sizes: sizes.collect::<Result<_>>()?,
        outputs,
        losses,
        is_complete,
        encoded_by: is_encoded.then_some(encoded_by),
        original: None,
    };
    Ok((converted, read))
}

/// The files made of a video, before they have their names.
struct Made {
    /// Each with the ends of the names of its subtitles.
    written: Vec<(Written, Vec<OsString>)>,
    losses: BTreeSet<Loss>,
    is_encoded: bool,
}

/// Whether `error` would be the same without the card.
fn is_lasting(error: &Error) -> bool {
    let Error::Failed { details, .. } = error else {
        return true;
    };
    let details = details.to_lowercase();
    ["no space left", "disk quota", "input/output error"]
        .iter()
        .any(|reason| details.contains(reason))
}

/// Make the files `parts` of `source` become, encoded on `card` or else on the
/// processor.
fn make(
    entry: &VideoEntry,
    source: &VideoSource,
    parts: &[Cut],
    card: Option<&Card>,
    cancel: &Cancel,
    tell: Tell<'_>,
) -> Result<Made> {
    let chain = entry.output.chain()?;
    let wanted = wanted_path(entry, &entry.output)?;
    let files: Vec<(&[Cut], PathBuf)> =
        if entry.output.marked.used_for == CutUse::Separate && parts.len() > 1 {
            let file = |(place, part)| {
                let wanted = part_path(&wanted, place, parts.len());
                (std::slice::from_ref(part), wanted)
            };
            parts.iter().enumerate().map(file).collect()
        } else {
            vec![(parts, wanted)]
        };
    let mut written = Vec::with_capacity(files.len());
    let mut losses = BTreeSet::new();
    let mut is_encoded = false;
    let share = 1.0 / files.len() as f64;
    for (number, (parts, wanted)) in files.into_iter().enumerate() {
        let begin = number as f64 * share;
        let making = |streams: &Streams<'_>, way| {
            Making {
                source,
                entry,
                parts,
                piece: None,
                chain: &chain,
                streams,
                wanted: &wanted,
                card,
                cancel,
                tell: &|step| tell(step.within(&(begin..begin + share))),
            }
            .run(way)
        };
        let mut is_made = false;
        for way in source.ways(entry) {
            let streams = source.streams(entry, parts, way)?;
            let Some(files) = making(&streams, way)? else {
                continue;
            };
            let ends = subtitle_ends(&streams.beside);
            written.extend(files.into_iter().map(|file| (file, ends.clone())));
            losses.extend(streams.losses);
            is_encoded |= streams.picture != Picture::Kept;
            is_made = true;
            break;
        }
        if !is_made {
            return Err(Error::new(i18n(
                "This video does not fit in the size chosen. Choose a larger size, or let it become several files.",
            )));
        }
    }
    Ok(Made {
        written,
        losses,
        is_encoded,
    })
}

/// Give the files of `written`, made of `source`, their names, all or none. With each go the ends
/// of the names of its subtitles. Also tells whether all would outlive a power
/// cut.
fn publish(
    written: &[(Written, Vec<OsString>)],
    source: &Path,
    cancel: &Cancel,
) -> Result<(Vec<PathBuf>, bool)> {
    let mut placed = Placed::default();
    for (one, ends) in written {
        let wanted = told_apart(&one.wanted, source)?;
        let video = placed.add(&one.file, &wanted, cancel)?;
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

/// Where the file made from `entry` is wanted, which may be where `entry` is.
fn wanted_path(entry: &VideoEntry, output: &VideoOutput) -> io::Result<PathBuf> {
    let stem = entry.path.file_stem().unwrap_or_default();
    let mut name = name_beside(&entry.path, output.folder.as_deref(), stem).into_os_string();
    name.push(format!(".{}", output.format.extension()));
    std::path::absolute(name)
}

/// The path of the file at `place` of `count` that would be at `whole` as one.
pub(super) fn part_path(whole: &Path, place: usize, count: usize) -> PathBuf {
    let told = i18n("part {number} of {count}")
        .replace("{number}", &(place + 1).to_string())
        .replace("{count}", &count.to_string());
    with_addition(whole, &format!(", {told}"))
}

/// `wanted`, unless the source at `path` has that name.
fn told_apart(wanted: &Path, path: &Path) -> io::Result<PathBuf> {
    let source = std::path::absolute(path)?;
    Ok(if wanted.as_os_str().eq_ignore_ascii_case(source) {
        with_addition(wanted, &format!(" ({})", i18n("converted")))
    } else {
        wanted.to_owned()
    })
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
