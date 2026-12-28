//! Running a whole job: its files side by side, each one's result apart.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use big_media_data::i18n::i18n;
use big_media_data::staging::StagedFile;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::encoding::{Encoding, finest, is_bare, keeps_chapters, takes_cover};
use crate::error::{Error, Result};
use crate::filters::Chain;
use crate::job::{Channels, CutUse, Effects, Entry, Format, Job, Originals};
use crate::media::{Cut, Identity, Kind, Media, Stream, ffprobe, placed, rest};
use crate::news::{News, Step};
use crate::originals::{Read, remove_originals};
use crate::output::{publish, wanted_name, wanted_path, with_addition};
use crate::process::Cancel;
use crate::render::{Own, Piece, Render, State};

/// More files at once would wait for the disk, not for a core.
const MOST_AT_ONCE: usize = 8;
/// An encoder pads or trims less than this. A file shorter than its source by
/// more misses what could not be read.
const LENGTH_TOLERANCE: f64 = 1.0;

/// What became of one entry.
pub type Outcome = std::result::Result<Converted, Error>;

/// An entry that was converted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Converted {
    /// The files made from it. The first entry of a joined job has the file.
    #[serde(with = "crate::paths::list")]
    pub outputs: Vec<PathBuf>,
    /// What may not sound right.
    pub warnings: Vec<String>,
    /// What the format could not keep, and the file an entry was joined into.
    pub notes: Vec<String>,
    /// What became of the source, when the job asked to remove it.
    pub original: Option<Original>,
}

/// What became of a source after its conversion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Original {
    /// It is still there.
    pub is_kept: bool,
    /// Where it went, or why it stayed.
    pub message: String,
}

/// Convert every entry of `job` and give each one's outcome, in order. A
/// failure stops only its own entry. `report` is called from several threads;
/// `remove` takes a source to where [`Job::originals`] says.
pub fn run(
    job: &Job,
    cancel: &Cancel,
    report: &(dyn Fn(News<Converted>) + Sync),
    remove: &dyn Fn(&Path) -> io::Result<()>,
) -> Vec<Outcome> {
    let made = match chain(job) {
        Ok(chain) => Batch {
            job,
            cancel,
            chain,
            cores: physical_cores(),
            report,
        }
        .run(),
        Err(error) => job.entries.iter().map(|_| Err(error.clone())).collect(),
    };
    let (mut outcomes, reads): (Vec<_>, Vec<_>) = made
        .into_iter()
        .map(|made| match made {
            Ok((converted, read)) => (Ok(converted), Some(read)),
            Err(error) => (Err(error), None),
        })
        .unzip();
    if job.originals != Originals::Keep && !cancel.is_cancelled() {
        let permanently = job.originals == Originals::Delete;
        let sources: Vec<_> = job.entries.iter().map(|entry| &*entry.path).collect();
        let originals = remove_originals(&sources, &reads, permanently, remove);
        for (outcome, original) in outcomes.iter_mut().zip(originals) {
            if let Ok(converted) = outcome {
                converted.original = original;
            }
        }
    }
    outcomes
}

/// The filters of `job`, refused where its format cannot take a change.
fn chain(job: &Job) -> Result<Chain> {
    let output = &job.output;
    if output.format == Format::Original {
        if job.effects != Effects::NONE || output.channels.is_some() || output.sample_rate.is_some()
        {
            return Err(Error::new(i18n(
                "Keeping the original format cannot apply effects, change channels or resample. Select an audio format.",
            )));
        }
        if job.join {
            return Err(Error::new(i18n(
                "Keeping the original format cannot join files. Select an audio format.",
            )));
        }
    }
    Chain::new(&job.effects)
}

struct Batch<'a> {
    job: &'a Job,
    cancel: &'a Cancel,
    chain: Chain,
    cores: usize,
    report: &'a (dyn Fn(News<Converted>) + Sync),
}

/// A source as it was found.
struct Opened<'a> {
    entry: &'a Entry,
    identity: Identity,
    media: Media,
    stream: Stream,
    /// The parts to take; empty for all of it.
    cuts: Vec<Cut>,
}

/// Files made and checked, without their names.
struct Finished<'a> {
    opened: Vec<Opened<'a>>,
    encoding: Encoding,
    /// Each with the name it wants.
    staged: Vec<(StagedFile, PathBuf)>,
    /// All of the sound asked for was read.
    is_complete: bool,
    /// Tags of the first source that no file has.
    lost_tags: BTreeSet<&'static str>,
}

/// Entries that want one name.
#[derive(Default)]
struct Turns<'a> {
    /// Not published yet, in the order of the queue.
    left: VecDeque<usize>,
    rendered: BTreeMap<usize, Result<Finished<'a>>>,
}

impl<'a> Turns<'a> {
    /// Take the entry whose turn it is, once it is rendered. It keeps its turn.
    fn next(&mut self) -> Option<(usize, Result<Finished<'a>>)> {
        let index = *self.left.front()?;
        Some((index, self.rendered.remove(&index)?))
    }
}

type Made = Result<(Converted, Read)>;

impl Batch<'_> {
    fn run(&self) -> Vec<Made> {
        let entries = &self.job.entries;
        if self.job.join && entries.len() > 1 {
            let made = self.render(0, entries, self.cores);
            return match made.and_then(|rendered| self.publish(0, rendered)) {
                Ok(made) => made.into_iter().map(Ok).collect(),
                Err(error) => entries.iter().map(|_| Err(error.clone())).collect(),
            };
        }
        // Entries that want one name get theirs in the order of the queue.
        let mut turns = BTreeMap::<_, Turns<'_>>::new();
        let turn_of: Vec<_> = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let name = wanted_name(entry, &self.job.output);
                turns.entry(name.clone()).or_default().left.push_back(index);
                name
            })
            .collect();
        let turns: BTreeMap<_, _> = turns
            .into_iter()
            .map(|(name, turns)| (name, Mutex::new(turns)))
            .collect();
        let at_once = self.cores.min(entries.len()).max(1);
        let made = side_by_side(at_once, entries.len(), |index| {
            let entry = &entries[index..=index];
            let rendered = self.render(index, entry, self.cores / at_once);
            let turns = &turns[&turn_of[index]];
            let lock = || turns.lock().unwrap_or_else(PoisonError::into_inner);
            lock().rendered.insert(index, rendered);
            let mut made = Vec::new();
            loop {
                // Taken out first: whoever holds the turn publishes alone.
                let Some((index, rendered)) = lock().next() else {
                    return made;
                };
                let one = rendered
                    .and_then(|rendered| self.publish(index, rendered))
                    .and_then(|mut made| made.pop().ok_or_else(|| Error::new(String::new())));
                let told = one.as_ref().map(|(converted, _)| converted.clone());
                (self.report)(News::Finished(index, told.map_err(Error::clone)));
                made.push((index, one));
                lock().left.pop_front();
            }
        });
        let mut made: Vec<_> = made.into_iter().flatten().collect();
        made.sort_unstable_by_key(|&(index, _)| index);
        made.into_iter().map(|(_, made)| made).collect()
    }

    /// Make the files of `entries`: of one, or one file of several, on about
    /// `cores` cores. `first` is the place of the first in the queue.
    fn render<'e>(&self, first: usize, entries: &'e [Entry], cores: usize) -> Result<Finished<'e>> {
        let opened = entries
            .iter()
            .map(|entry| self.open(entry))
            .collect::<Result<Vec<_>>>()?;
        let source = opened
            .first()
            .ok_or_else(|| Error::new(i18n("Select a valid local media file.")))?;
        let output = &self.job.output;
        let is_joined = opened.len() > 1;
        let channels = match output.channels {
            None if is_joined => Some(common_channels(&opened)?),
            chosen => chosen,
        };
        let joined = finest(opened.iter().map(|one| &one.stream))
            .filter(|_| is_joined && output.format != Format::Original);
        let stream = joined.as_ref().unwrap_or(&source.stream);
        let encoding = Encoding::new(output, channels, stream, !source.cuts.is_empty())?;
        let wanted = wanted_path(source.entry, output, encoding.extension, is_joined)?;

        let is_split = !is_joined && self.job.cuts.used_for == CutUse::Separate;
        let files: Vec<(Vec<Piece<'_>>, PathBuf)> = if is_split && source.cuts.len() > 1 {
            let part = |(number, cut)| {
                let wanted = with_addition(&wanted, &format!("_segment{}", number + 1));
                (vec![source.piece(std::slice::from_ref(cut))], wanted)
            };
            source.cuts.iter().enumerate().map(part).collect()
        } else {
            let pieces = opened.iter().map(|one| one.piece(&one.cuts));
            vec![(pieces.collect(), wanted)]
        };

        let at_once = cores.min(files.len()).max(1);
        let done = Mutex::new(vec![0.0; files.len()]);
        let rendered = side_by_side(at_once, files.len(), |number| {
            let (pieces, wanted) = &files[number];
            let staged = StagedFile::new(wanted)?;
            let rendered = Render {
                cancel: self.cancel,
                pieces,
                chain: &self.chain,
                speed: self.job.effects.speed,
                standard_volume: self.job.effects.standard_volume,
                added: None,
                encoding: &encoding,
                is_joined,
                // Alone, the denoiser picks the fastest cores itself.
                denoiser_threads: (cores / at_once < self.cores)
                    .then_some((cores / at_once).max(1)),
                output: staged.path(),
                tell: &|mut step| {
                    if let Step::Reached { fraction, .. } = &mut step {
                        let mut done = done.lock().unwrap_or_else(PoisonError::into_inner);
                        done[number] = *fraction;
                        *fraction = done.iter().sum::<f64>() / done.len() as f64;
                    }
                    (self.report)(step.news(first));
                },
                state: State::default(),
            }
            .run()?;
            Ok((staged, wanted.clone(), rendered))
        })
        .into_iter()
        .collect::<Result<Vec<_>>>()?;

        let pieces = || files.iter().flat_map(|(pieces, _)| pieces);
        let expected: f64 = pieces().map(Piece::seconds).sum();
        let written: f64 = rendered.iter().map(|(_, _, made)| made.seconds).sum();
        let is_complete = pieces().all(|piece| piece.seconds() > 0.0)
            && written * self.job.effects.speed + LENGTH_TOLERANCE >= expected
            && !rendered.iter().any(|(_, _, made)| made.has_errors);
        let kept = rendered.iter().map(|(_, _, made)| &made.tags);
        let kept = kept.fold(BTreeSet::new(), |all, tags| &all | tags);
        let tags = source.media.tags.keys().copied();
        let mut lost_tags: BTreeSet<_> = tags.filter(|tag| !kept.contains(tag)).collect();
        if is_joined {
            // They named the first file alone.
            lost_tags.retain(|tag| !names_one_file(tag));
        }
        let staged = rendered
            .into_iter()
            .map(|(staged, wanted, _)| (staged, wanted))
            .collect();
        drop(files);
        Ok(Finished {
            opened,
            encoding,
            staged,
            is_complete,
            lost_tags,
        })
    }

    /// Give the files of `finished` their names.
    fn publish(&self, first: usize, finished: Finished<'_>) -> Result<Vec<(Converted, Read)>> {
        let Finished {
            opened,
            staged,
            is_complete,
            ..
        } = &finished;
        for one in opened {
            if Identity::of(&one.entry.path).ok() != Some(one.identity) {
                return Err(Error::new(i18n(
                    "The source changed during conversion. No output was published; add the file again.",
                )));
            }
        }
        let (outputs, is_durable) = publish(staged, self.cancel)?;
        (self.report)(Step::at(1.0).news(first));
        let loss = if !*is_complete {
            Some(i18n(
                "Part of the original may not have been read, so the original was kept.",
            ))
        } else if !is_durable {
            Some(i18n(
                "The converted file could not be verified, so the original was kept.",
            ))
        } else {
            None
        };
        Ok(self.tell(&finished, &outputs, loss.as_ref()))
    }

    /// What each of `opened` is told, and what it took from its source.
    fn tell(
        &self,
        finished: &Finished<'_>,
        outputs: &[PathBuf],
        loss: Option<&String>,
    ) -> Vec<(Converted, Read)> {
        let Finished {
            opened,
            encoding,
            lost_tags,
            ..
        } = finished;
        let into = outputs
            .first()
            .and_then(|output| output.file_name())
            .unwrap_or_default()
            .to_string_lossy();
        let tell = |(number, one): (usize, &Opened<'_>)| {
            let mut converted = if number == 0 {
                Converted {
                    outputs: outputs.to_vec(),
                    notes: self.notes(one, finished),
                    ..Converted::default()
                }
            } else {
                Converted {
                    notes: vec![i18n("Joined into {name}").replace("{name}", &into)],
                    ..Converted::default()
                }
            };
            let effects = &self.job.effects;
            if number == 0 && effects.volume > 1.0 && !effects.standard_volume {
                converted.warnings.push(i18n(
                    "Raising the volume may distort. Turn on Standard Volume or lower the volume.",
                ));
            }
            let streams = &one.media.streams;
            let is_part = !one.cuts.is_empty() || one.media.has_other_streams();
            let loss = if is_part {
                Some(i18n(
                    "The converted file holds only part of the original, so the original was kept.",
                ))
            } else if self.loses_chapters(one, opened, encoding) {
                Some(i18n(
                    "The converted file does not have the chapters of the original, so the original was kept.",
                ))
            } else if loses_artwork(one, encoding)
                || !lost_tags.is_empty()
                || (number > 0 && self.says_more(one, &opened[0]))
            {
                Some(i18n(
                    "The converted file does not have all tags and artwork of the original, so the original was kept.",
                ))
            } else {
                loss.cloned()
            };
            let tracks = streams.iter().filter(|stream| stream.kind == Kind::Audio);
            let read = Read {
                identity: one.identity,
                stream: one.stream.index,
                tracks: tracks
                    .count()
                    .max(one.entry.track.as_ref().map_or(1, |track| track.of)),
                loss,
                outputs: outputs.to_vec(),
            };
            (converted, read)
        };
        opened.iter().enumerate().map(tell).collect()
    }

    /// Whether `one` has tags or artwork that `first`, whose own a joined file
    /// has, does not. In doubt it has.
    fn says_more(&self, one: &Opened<'_>, first: &Opened<'_>) -> bool {
        if self.job.originals == Originals::Keep {
            return false;
        }
        let mut tags = one.media.tags.iter();
        if tags.any(|(tag, value)| !names_one_file(tag) && first.media.tags.get(tag) != Some(value))
        {
            return true;
        }
        let artwork = |of: &Opened<'_>| {
            let sums = artwork(&of.entry.path, self.cancel).ok();
            sums.filter(|sums| !sums.is_empty())
        };
        one.media.images().next().is_some()
            && artwork(one).is_none_or(|own| artwork(first) != Some(own))
    }

    /// What the output does not keep from `source`.
    fn notes(&self, source: &Opened<'_>, finished: &Finished<'_>) -> Vec<String> {
        let Finished {
            opened,
            encoding,
            lost_tags,
            ..
        } = finished;
        let mut notes = Vec::new();
        let format = self.job.output.format;
        if encoding.is_copy {
            notes.push(i18n(
                "The original format keeps the encoded audio, so cuts are approximate and effects are not applied.",
            ));
        }
        if format == Format::Flac && source.stream.is_float_pcm() {
            notes.push(i18n(
                "Floating-point audio was explicitly converted to 24-bit integer PCM for FLAC; this is not a bit-exact copy.",
            ));
        }
        let rate = source.stream.rate;
        if format == Format::Opus && rate != 48_000 {
            notes.push(i18n(
                "Opus uses a 48 kHz playback sample clock. The source sample rate cannot be represented unchanged in the output container.",
            ));
        }
        if let Some(final_rate) = encoding.rate.filter(|&final_rate| final_rate != rate) {
            notes.push(
                i18n("The output codec requires resampling from {rate} Hz to {final_rate} Hz.")
                    .replace("{rate}", &rate.to_string())
                    .replace("{final_rate}", &final_rate.to_string()),
            );
        }
        if is_bare(encoding.extension) {
            notes.push(i18n(
                "This raw audio format cannot preserve all tags or artwork.",
            ));
        } else {
            if loses_artwork(source, encoding) {
                notes.push(i18n("Artwork is not preserved by this output profile."));
            }
            if !lost_tags.is_empty() {
                let names: Vec<_> = lost_tags.iter().copied().collect();
                notes.push(
                    i18n("These tags are not in the converted file: {tags}.")
                        .replace("{tags}", &names.join(", ")),
                );
            }
        }
        if self.loses_chapters(source, opened, encoding) {
            notes.push(i18n("The chapters are not in the converted file."));
        }
        notes
    }

    /// Whether `one` of `opened` has chapters the output does not.
    fn loses_chapters(&self, one: &Opened<'_>, opened: &[Opened<'_>], encoding: &Encoding) -> bool {
        let pieces: Vec<_> = opened.iter().map(|one| one.piece(&one.cuts)).collect();
        one.media.chapters > 0 && !keeps_chapters(encoding, &pieces, self.job.effects.speed)
    }

    fn open<'e>(&self, entry: &'e Entry) -> Result<Opened<'e>> {
        let identity =
            Identity::of(&entry.path).map_err(|error| Error::reading(&entry.path, error))?;
        let media = Media::probe(&entry.path, self.cancel)?;
        let stream = media
            .audio(entry.track.as_ref().map(|track| track.stream))?
            .clone();
        let cuts = self.job.cuts;
        let is_removal = cuts.used_for == CutUse::Remove;
        let in_marked_order = cuts.in_marked_order && !is_removal;
        let mut parts = placed(&entry.cuts, &media, &stream, in_marked_order)?;
        if is_removal && !parts.is_empty() {
            parts = rest(&parts, &media, &stream)?;
        }
        Ok(Opened {
            entry,
            identity,
            media,
            stream,
            cuts: parts,
        })
    }
}

/// Whether `tag` tells of one file and not of what it is a part of.
fn names_one_file(tag: &str) -> bool {
    matches!(tag, "title" | "track")
}

/// A checksum of each image in the file at `path`, in order.
fn artwork(path: &Path, cancel: &Cancel) -> Result<Vec<String>> {
    let packets = ["-show_packets", "-show_data_hash", "SHA256"];
    let arguments = [&["-select_streams", "v"][..], &packets].concat();
    let report = ffprobe(path, &arguments, cancel)?;
    let packets = report.get("packets").and_then(Value::as_array);
    let sums = packets.into_iter().flatten();
    let sums = sums.filter_map(|packet| packet.get("data_hash")?.as_str());
    Ok(sums.map(str::to_owned).collect())
}

fn loses_artwork(one: &Opened<'_>, encoding: &Encoding) -> bool {
    let is_kept = |image: &Stream| takes_cover(encoding.extension) && image.is_common_image();
    one.media.images().any(|image| !is_kept(image))
}

impl Opened<'_> {
    fn piece<'a>(&'a self, cuts: &'a [Cut]) -> Piece<'a> {
        Piece {
            path: &self.entry.path,
            media: &self.media,
            stream: &self.stream,
            cuts,
            is_filled: false,
            delay: 0.0,
            own: Own::default(),
        }
    }
}

/// Channels that fit every one of `opened`; mono files stay mono.
fn common_channels(opened: &[Opened<'_>]) -> Result<Channels> {
    match opened.iter().map(|one| one.stream.channels).max() {
        Some(1) => Ok(Channels::Mono),
        Some(2) => Ok(Channels::Stereo),
        _ => Err(Error::new(i18n(
            "Files with more than two channels can only be joined as mono or stereo. Choose Mono or Stereo under Channels.",
        ))),
    }
}

/// `work` for each number below `count`, on at most `at_once` threads. The
/// results are in order.
pub(crate) fn side_by_side<T: Send>(
    at_once: usize,
    count: usize,
    work: impl Fn(usize) -> T + Sync,
) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let results = Mutex::new((0..count).map(|_| None).collect::<Vec<_>>());
    std::thread::scope(|scope| {
        for _ in 0..at_once.min(count) {
            scope.spawn(|| {
                loop {
                    let number = next.fetch_add(1, Ordering::Relaxed);
                    if number >= count {
                        break;
                    }
                    let result = work(number);
                    results.lock().unwrap_or_else(PoisonError::into_inner)[number] = Some(result);
                }
            });
        }
    });
    let results = results.into_inner().unwrap_or_else(PoisonError::into_inner);
    results.into_iter().flatten().collect()
}

/// Files to work on at once: one a core. The second thread of a core adds
/// little to an encoder and takes much from whoever uses the computer.
fn physical_cores() -> usize {
    let usable = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    let cores: BTreeSet<String> = (0..usable)
        .filter_map(|cpu| {
            let list = format!("/sys/devices/system/cpu/cpu{cpu}/topology/core_cpus_list");
            std::fs::read_to_string(list).ok()
        })
        .collect();
    let cores = if cores.is_empty() {
        usable
    } else {
        cores.len()
    };
    cores.min(MOST_AT_ONCE)
}
