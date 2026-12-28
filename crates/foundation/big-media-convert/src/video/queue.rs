//! The videos of a job, one after another: an encoder uses every core.

use std::borrow::{Borrow, Cow};
use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use big_media_data::i18n::i18n;
use serde::{Deserialize, Serialize};

use super::card::Card;
use super::command::{Making, Written};
use super::limit::Way;
use super::overlay;
use super::parts::{Shown, placed};
use super::picture::{becomes_deep, is_tone_mapped};
use super::source::VideoSource;
use super::streams::Streams;
use super::subtitles::{extract, place, subtitle_ends};
use super::{
    Clip, Encoder, Loss, Music, Picture, PictureCodec, PictureEncoding, Subtitles, VideoEntry,
    VideoJob, VideoOutput,
};
use crate::batch::{Original, side_by_side};
use crate::error::{Error, Result};
use crate::filters::invalid;
use crate::job::{CutUse, Originals};
use crate::media::Identity;
use crate::news::{News, Step};
use crate::originals::{Read, remove_original, remove_originals, sources};
use crate::output::{Placed, name_beside, with_addition};
use crate::process::{Cancel, Tell, beside};
use crate::video_cut::VideoCut;

/// Clips looked into at a time, which waits more than it works.
const OPENED_AT_ONCE: usize = 8;

/// A video that was converted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConvertedVideo {
    /// The video, unless only its subtitles were wanted, then the subtitles
    /// beside it; for parts that are files of their own, one after the other.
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
    /// What became of the source, when it was to be removed.
    pub original: Option<Original>,
    source: Identity,
    /// Why the outputs cannot take the place of the source.
    missing: Option<String>,
}

impl ConvertedVideo {
    /// The new videos, each with its size.
    pub fn videos(&self) -> impl Iterator<Item = (&Path, u64)> {
        let files = self.outputs.iter().zip(&self.sizes);
        files
            .filter(|(path, _)| path.extension() != Some(OsStr::new("srt")))
            .map(|(path, size)| (path.as_path(), *size))
    }

    /// Whether the outputs hold all of the source, but for what was accepted.
    #[must_use]
    pub fn replaces_source(&self) -> bool {
        self.missing.is_none()
    }

    fn read(&self) -> Read {
        Read {
            identity: self.source,
            stream: 0,
            tracks: 1,
            loss: self.missing.clone(),
            outputs: self.outputs.clone(),
        }
    }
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
/// failure stops only its own video. `opened` is the source of the first one,
/// where it was looked into before. `remove` takes a source to where
/// [`VideoJob::originals`] says, as soon as all made from it is ready.
pub fn convert_videos(
    job: &VideoJob,
    mut opened: Option<VideoSource>,
    cancel: &Cancel,
    report: &(dyn Fn(News<ConvertedVideo>) + Sync),
    remove: &dyn Fn(&Path) -> io::Result<()>,
) -> Vec<std::result::Result<ConvertedVideo, Error>> {
    let paths: Vec<_> = job.entries.iter().map(|entry| &*entry.clip.path).collect();
    let mut sources = sources(&paths);
    let films = job.entries.iter().filter(|entry| entry.film.is_some());
    let songs = job.entries.iter().filter_map(|entry| entry.music.as_ref());
    // No film holds all of what it is made from, nor a video all of what was
    // added to it, which others may need.
    let clips = films.flat_map(VideoEntry::clips).map(|clip| &clip.path);
    let overlays = job.entries.iter().flat_map(VideoEntry::clips);
    let overlays = overlays.flat_map(|clip| &clip.overlays);
    let added = songs.map(|song| &song.path);
    let added = added.chain(overlays.map(|overlay| &overlay.path));
    for path in clips.chain(added) {
        sources.remove(&path.canonicalize().unwrap_or_else(|_| path.clone()));
    }
    let needed: BTreeSet<_> = (job.needed.iter())
        .map(|path| path.canonicalize().unwrap_or_else(|_| path.clone()))
        .collect();
    let mut cards = Cards::default();
    let mut outcomes = Vec::with_capacity(paths.len());
    let mut reads = Vec::with_capacity(paths.len());
    for (number, entry) in job.entries.iter().enumerate() {
        cancel.begin(number);
        let tell = |step: Step<'_>| report(step.news(number));
        if !cancel.is_cancelled() {
            tell(Step::at(0.0));
        }
        let next = job.entries.get(number + 1);
        let (next, made) = beside(
            // Begins at once then. One that cannot be read says so in its turn.
            || next.and_then(|next| VideoSource::open(&next.clip.path, cancel).ok()),
            || {
                let opened = opened.take();
                convert(entry, opened, job.originals, &mut cards, cancel, &tell)
            },
        );
        opened = next;
        reads.push(made.as_ref().ok().map(ConvertedVideo::read));
        outcomes.push(made);
        let is_last = |places: &Vec<usize>| places.last() == Some(&number);
        if job.originals != Originals::Keep
            && !cancel.is_cancelled()
            && let Some((path, places)) = sources.iter().find(|(_, places)| is_last(places))
        {
            let permanently = job.originals == Originals::Delete;
            let original = if needed.contains(path) {
                Original {
                    is_kept: true,
                    message: i18n(
                        "Another video you are editing needs this original, so it was kept.",
                    ),
                }
            } else {
                remove_original((path, places), &paths, &reads, permanently, remove)
            };
            for &place in places {
                if let Ok(converted) = &mut outcomes[place] {
                    converted.original = Some(original.clone());
                }
            }
        }
        report(News::Finished(number, outcomes[number].clone()));
    }
    outcomes
}

/// Take the sources of `videos`, converted before, out with `remove`, as a
/// person asks who knows what the outputs lack. One that changed since then, or
/// whose outputs did, is kept.
pub fn remove_sources(
    videos: &[(PathBuf, ConvertedVideo)],
    permanently: bool,
    remove: &dyn Fn(&Path) -> io::Result<()>,
) -> Vec<Original> {
    let (paths, reads): (Vec<_>, Vec<_>) = videos
        .iter()
        .map(|(path, converted)| {
            let mut outputs = converted.outputs.iter().zip(&converted.sizes);
            let is_as_made = outputs
                .all(|(path, size)| std::fs::metadata(path).is_ok_and(|file| file.len() == *size));
            let read = Read {
                loss: (!is_as_made).then(unverified),
                ..converted.read()
            };
            (path, Some(read))
        })
        .unzip();
    let originals = remove_originals(&paths, &reads, permanently, remove);
    originals.into_iter().flatten().collect()
}

/// The card for each codec asked for so far, in 10 bits or not.
#[derive(Default)]
pub(super) struct Cards(Vec<(Encoder, PictureCodec, bool, Option<Card>)>);

impl Cards {
    /// The ways to encode `source` as `entry` asks on a card, the best first.
    /// None when only the processor can, or nothing is encoded.
    pub(super) fn ways(
        &mut self,
        entry: &VideoEntry,
        source: &VideoSource,
        originals: Originals,
        cancel: &Cancel,
    ) -> Result<Vec<Card>> {
        let codec = source.ways(entry).into_iter().find_map(|way| {
            let Picture::Encoded(PictureEncoding { codec, .. }) = source.picture_on(way, entry)
            else {
                return None;
            };
            Some(codec)
        });
        let Some(codec) = codec else {
            return Ok(Vec::new());
        };
        let is_deep = becomes_deep(source.picture.is_deep() && entry.film.is_none(), codec);
        let Some(card) = self.best(&entry.output.encoder, codec, is_deep, cancel)? else {
            return Ok(Vec::new());
        };
        if entry.film.is_some() {
            // Each clip has a way of its own to the size and colors of all.
            return Ok(vec![card]);
        }
        let range = source.picture.range(entry.clip.brightness);
        let needs_tone_map = is_tone_mapped(range, codec, false);
        // Else the original could leave for a file that lost part of it.
        let tells_damage = originals != Originals::Keep || entry.output.is_decoded_apart;
        // Made before the picture, and again after a way that failed.
        let makes_sound =
            entry.output.limit.is_some() || entry.changes_sound() || !entry.clip.cuts.is_empty();
        card.ways(source, needs_tone_map, tells_damage, makes_sound, cancel)
    }

    fn best(
        &mut self,
        encoder: &Encoder,
        codec: PictureCodec,
        is_deep: bool,
        cancel: &Cancel,
    ) -> Result<Option<Card>> {
        let known = |(one, other, deep, _): &&(Encoder, PictureCodec, bool, _)| {
            one == encoder && (*other, *deep) == (codec, is_deep)
        };
        if let Some((.., card)) = self.0.iter().find(known) {
            return Ok(card.clone());
        }
        let card = match Card::choose(encoder, codec, is_deep, cancel) {
            // Says nothing of the card, which the next video may take.
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            chosen => chosen.unwrap_or_default(),
        };
        self.0.push((encoder.clone(), codec, is_deep, card.clone()));
        Ok(card)
    }
}

fn convert(
    entry: &VideoEntry,
    opened: Option<VideoSource>,
    originals: Originals,
    cards: &mut Cards,
    cancel: &Cancel,
    tell: Tell<'_>,
) -> Result<ConvertedVideo> {
    let asked = entry;
    let mut sources = open(asked, opened, cancel)?;
    let entry = sources[0].settled(asked)?;
    if entry.output.subtitles == Subtitles::Alone {
        return only_subtitles(&entry, &sources, cancel, tell);
    }
    if entry.output.limit.is_some() || entry.film.is_some() {
        for source in &mut sources {
            source.measure(cancel)?;
        }
    }
    let furthest = Mutex::new(0.0);
    let tell = |mut step: Step<'_>| {
        if let Step::Reached { fraction, .. } = &mut step {
            // What was made for nothing does not take it back.
            let mut furthest = furthest.lock().unwrap_or_else(PoisonError::into_inner);
            *fraction = fraction.max(*furthest);
            *furthest = *fraction;
        }
        tell(step);
    };
    let (mut entry, cut) = sources[0].cut_kept(entry, cancel)?;
    let mut make = |entry: &VideoEntry, cut: Option<&VideoCut>| {
        make_at_best(entry, &sources, cut, originals, cards, cancel, &tell)
    };
    let made = match &cut {
        Some(cut) => match make(&entry, Some(cut)) {
            Err(error) if !is_lasting(&error) => {
                log::warn!("the parts of the picture cannot be joined: {error:?}");
                entry = Cow::Owned(entry.into_owned().encoded_again());
                make(&entry, None)
            }
            made => made,
        },
        None => make(&entry, None),
    };
    let (made, encoded_by) = made?;
    let Made {
        written,
        losses,
        is_encoded,
    } = made;
    let losses = asked.all_lost(is_encoded, losses);
    sources.iter().try_for_each(check_unchanged)?;
    let (outputs, is_durable) = publish(&written, &entry.clip.path, cancel)?;
    tell(Step::at(1.0));
    let is_complete = written.iter().all(|(one, _)| one.is_complete);
    let missing = if !is_complete {
        Some(i18n(
            "Part of the original may not have been read, so the original was kept.",
        ))
    } else if !entry.clip.cuts.is_empty() || !losses.is_subset(&entry.accepted) {
        Some(only_part())
    } else if entry.clip.crop.is_some() && !entry.clip.is_borderless {
        Some(i18n(
            "The new video has only a part of the picture, so the original was kept.",
        ))
    } else if entry.clip.sound_delay != 0.0 {
        Some(i18n(
            "The sound of the new video was moved, which cuts one of its ends, so the original was kept.",
        ))
    } else if entry.output.may_leave_out() {
        Some(i18n(
            "The additional options may leave something out, so the original was kept.",
        ))
    } else if entry.music.is_some() {
        Some(i18n(
            "The new video has a song over the sound, so the original was kept.",
        ))
    } else if !entry.clip.covers.is_empty() {
        Some(i18n(
            "The new video hides a part of the picture, so the original was kept.",
        ))
    } else if !entry.clip.overlays.is_empty() {
        Some(i18n(
            "The new video has something over the picture, so the original was kept.",
        ))
    } else if !is_durable {
        Some(unverified())
    } else {
        None
    };
    Ok(ConvertedVideo {
        sizes: sizes(&outputs)?,
        outputs,
        losses,
        is_complete,
        encoded_by: is_encoded.then_some(encoded_by),
        original: None,
        source: sources[0].identity,
        missing,
    })
}

/// Look into every clip of `entry`. `opened` is the first, where that was done
/// before.
pub(super) fn open(
    entry: &VideoEntry,
    opened: Option<VideoSource>,
    cancel: &Cancel,
) -> Result<Vec<VideoSource>> {
    let clips: Vec<_> = entry.clips().collect();
    let is_heard = |clip: &&Clip| (-10.0..=10.0).contains(&clip.sound_delay);
    let has_wrong_volume = |music: &Music| !(0.0..=2.0).contains(&music.volume);
    if !clips.iter().all(is_heard)
        || entry.film.as_ref().is_some_and(|film| !film.is_valid())
        || entry.music.as_ref().is_some_and(has_wrong_volume)
    {
        return Err(invalid());
    }
    let opened =
        opened.filter(|opened| opened.path == entry.clip.path && check_unchanged(opened).is_ok());
    let known = usize::from(opened.is_some());
    let others = side_by_side(OPENED_AT_ONCE, clips.len() - known, |number| {
        VideoSource::open(&clips[number + known].path, cancel)
    });
    opened.map(Ok).into_iter().chain(others).collect()
}

/// What `entry` shows of `sources`, its clips, with the files `over` them where
/// it is drawn or heard.
pub(super) fn shown<'a, Source: Borrow<VideoSource>>(
    entry: &'a VideoEntry,
    sources: &'a [Source],
    over: &'a [overlay::Files],
) -> Result<Vec<Shown<'a>>> {
    let shown = entry.clips().zip(sources).enumerate();
    let shown = shown.map(|(number, (clip, source))| {
        let source = source.borrow();
        let parts = placed(source, &clip.cuts, entry.output.marked)?;
        Ok(Shown {
            clip,
            source,
            over: over.get(number).map_or(&[], Vec::as_slice),
            parts: match &entry.film {
                Some(film) => film.parts(source, parts),
                None => parts,
            },
        })
    });
    shown.collect()
}

/// Do `work` on the first of `cards` that can, or on the processor. Also tells
/// which did it.
pub(super) fn on_the_best<Made>(
    cards: Vec<Card>,
    work: impl Fn(Option<&Card>) -> Result<Made>,
) -> Result<(Made, EncodedBy)> {
    let mut encoded_by = EncodedBy::Processor;
    for card in cards {
        match work(Some(&card)) {
            Err(error) if !is_lasting(&error) => {
                log::warn!("the video card failed: {error:?}");
                encoded_by = EncodedBy::ProcessorInstead(error);
            }
            made => return Ok((made?, EncodedBy::Card)),
        }
    }
    Ok((work(None)?, encoded_by))
}

/// Take the subtitles of `source` out as text files, and leave the rest.
fn only_subtitles(
    entry: &VideoEntry,
    sources: &[VideoSource],
    cancel: &Cancel,
    tell: Tell<'_>,
) -> Result<ConvertedVideo> {
    if entry.film.is_some() {
        return Err(invalid());
    }
    let clips = shown(entry, sources, &[])?;
    let Shown { source, parts, .. } = &clips[0];
    let mut losses = BTreeSet::new();
    let kept = source.subtitles_kept(entry, parts, &mut losses);
    let tracks: Vec<_> = kept.into_iter().map(|(track, _)| track).collect();
    if tracks.is_empty() {
        return Err(Error::new(i18n(
            "This video has no subtitles that can become text.",
        )));
    }
    let ends = subtitle_ends(&tracks);
    let files = files_of(entry, &clips, wanted_path(entry, &entry.output)?);
    let share = 1.0 / files.len() as f64;
    let mut written = Vec::with_capacity(files.len());
    let mut is_complete = true;
    for (number, (clips, wanted)) in files.into_iter().enumerate() {
        let begin = number as f64 * share;
        let tell = |step: Step<'_>| tell(step.within(&(begin..begin + share)));
        let (files, is_whole) = extract(source, &tracks, &clips[0].parts, &wanted, cancel, &tell)?;
        is_complete &= is_whole;
        written.push((files, wanted));
    }
    check_unchanged(source)?;
    let mut placed = Placed::default();
    for (files, wanted) in &written {
        place(&mut placed, files, &ends, wanted, cancel)?;
    }
    let (outputs, _) = placed.keep(cancel)?;
    if outputs.is_empty() {
        return Err(Error::new(i18n("The subtitles of this video are empty.")));
    }
    Ok(ConvertedVideo {
        sizes: sizes(&outputs)?,
        outputs,
        losses,
        is_complete,
        encoded_by: None,
        original: None,
        source: source.identity,
        missing: Some(only_part()),
    })
}

fn check_unchanged(source: &VideoSource) -> Result<()> {
    if Identity::of(&source.path).ok() == Some(source.identity) {
        return Ok(());
    }
    Err(Error::new(i18n(
        "The source changed during conversion. No output was published; add the file again.",
    )))
}

fn sizes(outputs: &[PathBuf]) -> Result<Vec<u64>> {
    let sizes = outputs.iter().map(|output| Ok(output.metadata()?.len()));
    sizes.collect()
}

fn only_part() -> String {
    i18n("The converted file holds only part of the original, so the original was kept.")
}

fn unverified() -> String {
    i18n("The converted file could not be verified, so the original was kept.")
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
    match error {
        Error::Cancelled => true,
        Error::Failed {
            details,
            lacks_room,
            ..
        } => *lacks_room || details.to_lowercase().contains("input/output error"),
    }
}

/// Make the files that `entry` becomes, on the best card for it or on the
/// processor. `cut` is its picture, where that is copied in parts.
fn make_at_best(
    entry: &VideoEntry,
    sources: &[VideoSource],
    cut: Option<&VideoCut>,
    originals: Originals,
    cards: &mut Cards,
    cancel: &Cancel,
    tell: Tell<'_>,
) -> Result<(Made, EncodedBy)> {
    let over = overlay::open(entry, cancel)?;
    let mut clips = shown(entry, sources, &over)?;
    if let Some(cut) = cut {
        // Sound and all else follow its frames.
        clips[0].parts = cut.parts();
    }
    let ways = cards.ways(entry, &sources[0], originals, cancel)?;
    on_the_best(ways, |card| make(entry, &clips, cut, card, cancel, tell))
}

/// Make the files that `clips` become, encoded on `card` or else on the
/// processor.
fn make(
    entry: &VideoEntry,
    clips: &[Shown<'_>],
    cut: Option<&VideoCut>,
    card: Option<&Card>,
    cancel: &Cancel,
    tell: Tell<'_>,
) -> Result<Made> {
    let mut made = Made {
        written: Vec::new(),
        losses: BTreeSet::new(),
        is_encoded: false,
    };
    let files = for_each_file(entry, clips, cut, card, cancel, tell, |making, way| {
        let written = making.run(way)?;
        Ok(written.map(|written| {
            let streams = making.streams;
            let ends = subtitle_ends(&streams.beside);
            let is_encoded = streams.picture != Picture::Kept;
            (written, ends, streams.losses.clone(), is_encoded)
        }))
    })?;
    for (written, ends, losses, is_encoded) in files {
        let written = written.into_iter().map(|file| (file, ends.clone()));
        made.written.extend(written);
        made.losses.extend(losses);
        made.is_encoded |= is_encoded;
    }
    Ok(made)
}

/// Do `work` for each file that `clips` become, one way after the other until it
/// gives something. `cut` is their picture, where it is copied in parts.
pub(super) fn for_each_file<Done>(
    entry: &VideoEntry,
    clips: &[Shown<'_>],
    cut: Option<&VideoCut>,
    card: Option<&Card>,
    cancel: &Cancel,
    tell: Tell<'_>,
    work: impl Fn(&Making<'_>, Way) -> Result<Option<Done>>,
) -> Result<Vec<Done>> {
    let chain = entry.output.chain()?;
    let files = files_of(entry, clips, wanted_path(entry, &entry.output)?);
    let mut all = Vec::with_capacity(files.len());
    let count = files.len();
    let share = 1.0 / count as f64;
    for (number, (clips, wanted)) in files.into_iter().enumerate() {
        let begin = number as f64 * share;
        let cut = cut.map(|cut| match count {
            1 => Cow::Borrowed(cut),
            _ => Cow::Owned(cut.only(number)),
        });
        let mut done = None;
        for way in clips[0].source.ways(entry) {
            let streams = Streams::of(entry, &clips, way)?;
            let making = Making {
                entry,
                clips: &clips,
                cut: cut.as_deref(),
                piece: None,
                chain: &chain,
                streams: &streams,
                wanted: &wanted,
                card,
                cancel,
                tell: &|step| tell(step.within(&(begin..begin + share))),
            };
            done = work(&making, way)?;
            if done.is_some() {
                break;
            }
        }
        all.push(done.ok_or_else(|| {
            Error::new(i18n(
                "This video does not fit in the size chosen. Choose a larger size, or let it become several files.",
            ))
        })?);
    }
    Ok(all)
}

/// The files that `clips` of `entry` become, each with what it shows and the
/// name wanted for it, which is `whole` for one with all of them.
fn files_of<'a>(
    entry: &VideoEntry,
    clips: &[Shown<'a>],
    whole: PathBuf,
) -> Vec<(Vec<Shown<'a>>, PathBuf)> {
    let first = &clips[0];
    let count = first.parts.len();
    let are_apart = entry.output.marked.used_for == CutUse::Separate && entry.film.is_none();
    if !are_apart || count < 2 {
        return vec![(clips.to_vec(), whole)];
    }
    let file = |(place, &part)| {
        let wanted = part_path(&whole, place, count);
        (vec![first.only(vec![part])], wanted)
    };
    first.parts.iter().enumerate().map(file).collect()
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
        place(&mut placed, &one.beside, ends, &video, cancel)?;
    }
    placed.keep(cancel)
}

/// Where the file made from `entry` is wanted, which may be where `entry` is.
fn wanted_path(entry: &VideoEntry, output: &VideoOutput) -> io::Result<PathBuf> {
    let of_source = || entry.clip.path.file_stem().unwrap_or_default();
    let stem = output
        .name
        .as_deref()
        .map_or_else(of_source, Path::as_os_str);
    let mut name = name_beside(&entry.clip.path, output.folder.as_deref(), stem).into_os_string();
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
