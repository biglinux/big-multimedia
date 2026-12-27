//! About what new videos will take, found by encoding a little of each.

use std::path::Path;

use big_media_data::i18n::i18n;
use serde::{Deserialize, Serialize};

use super::command::Making;
use super::limit::{CLOSE, Squeezed, Way};
use super::overlay;
use super::queue::{Cards, for_each_file, on_the_best, open, shown};
use super::{Picture, Subtitles, VideoEntry, VideoJob};
use crate::error::{Error, Result};
use crate::job::Originals;
use crate::news::{News, Step};
use crate::process::{Cancel, Tell};

/// Counting for a bitrate costs this part of an encoding more.
const COUNTED: f64 = 1.4;

/// About what the conversion of a video gives and takes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Estimate {
    /// Bytes of all its files.
    pub bytes: u64,
    /// How many files a size limit makes of it.
    pub files: u64,
    /// Seconds that encoding its picture takes; 0 where it is copied.
    pub takes: f64,
    /// Width and height of the picture as it is shown, where a size limit makes
    /// it smaller than was asked for.
    pub smaller: Option<(u32, u32)>,
    /// How many files of the same limit would hold it with the detail that was
    /// asked for, where it loses one that is missed.
    pub files_with_detail: Option<u64>,
}

/// Tell about what each video of `job` will take, in order, by encoding a tenth
/// of it and no more than a few seconds. Nothing is written beside the videos.
/// Whether a copied picture has key frames enough for its files is not looked at.
pub fn estimate_videos(
    job: &VideoJob,
    cancel: &Cancel,
    report: &(dyn Fn(News<Estimate>) + Sync),
) -> Vec<std::result::Result<Estimate, Error>> {
    let mut cards = Cards::default();
    let mut estimates = Vec::with_capacity(job.entries.len());
    for (number, entry) in job.entries.iter().enumerate() {
        cancel.begin(number);
        let tell = |step: Step<'_>| report(step.news(number));
        let estimate = estimate(entry, job.originals, &mut cards, cancel, &tell);
        report(News::Finished(number, estimate.clone()));
        estimates.push(estimate);
    }
    estimates
}

fn estimate(
    entry: &VideoEntry,
    originals: Originals,
    cards: &mut Cards,
    cancel: &Cancel,
    tell: Tell<'_>,
) -> Result<Estimate> {
    cancel.check()?;
    let mut sources = open(entry, None, cancel)?;
    let entry = &*sources[0].settled(entry)?;
    if entry.output.subtitles == Subtitles::Alone {
        return Err(Error::new(i18n("Only the subtitles are extracted")));
    }
    for source in &mut sources {
        source.measure(cancel)?;
    }
    let over = overlay::open(entry, cancel)?;
    let clips = shown(entry, &sources, &over)?;
    let folder = tempfile::tempdir()?;
    let ways = cards.ways(entry, &sources[0], originals, cancel)?;
    let (files, _) = on_the_best(ways, |card| {
        for_each_file(entry, &clips, None, card, cancel, tell, |making, way| {
            making.estimate(way, folder.path())
        })
    })?;
    let with_detail = |file: &Estimate| file.files_with_detail.unwrap_or(file.files);
    let is_poor = files.iter().any(|file| file.files_with_detail.is_some());
    Ok(Estimate {
        bytes: files.iter().map(|file| file.bytes).sum(),
        files: files.iter().map(|file| file.files).sum(),
        takes: files.iter().map(|file| file.takes).sum(),
        smaller: files.iter().find_map(|file| file.smaller),
        files_with_detail: is_poor.then(|| files.iter().map(with_detail).sum()),
    })
}

impl Making<'_> {
    /// About what one file takes on `way`, or `None` when it cannot be so.
    fn estimate(&self, way: Way, folder: &Path) -> Result<Option<Estimate>> {
        let limit = self.entry.output.limit;
        let in_files = |bytes: f64| {
            limit.map_or(1, |limit| {
                (bytes / (limit.bytes as f64 * CLOSE)).ceil().max(1.0) as u64
            })
        };
        let whole = |bytes: f64, takes, smaller| Estimate {
            bytes: bytes as u64,
            files: in_files(bytes),
            takes,
            smaller,
            files_with_detail: None,
        };
        let Picture::Encoded(asked) = self.streams.picture else {
            let bytes = self.source().copied_bytes(self.streams, self.seconds());
            let bytes = bytes.unwrap_or(0);
            return Ok(Some(whole(bytes as f64, 0.0, None)));
        };
        let size = |encoding| self.source().new_picture(self.entry, encoding);
        let size_asked = size(&asked)?.size;
        let smaller = |encoding| -> Result<_> {
            let size = size(encoding)?.size;
            Ok((size != size_asked).then_some(size))
        };
        let attempt = match limit {
            Some(limit) if way == Way::Several => self.for_several(limit, asked)?,
            _ => self.attempt(asked),
        };
        let mut span = 0.0..1.0;
        let sampled = self.sampled(&attempt, folder, &mut span)?;
        let besides = self.besides(&[])?;
        let bytes = sampled.bytes + besides;
        let Some(limit) = limit.filter(|limit| way == Way::One && bytes > limit.bytes as f64)
        else {
            let smaller = smaller(&attempt.encoding)?;
            return Ok(Some(whole(bytes, sampled.takes, smaller)));
        };
        let room = limit.bytes as f64 - besides;
        let squeezed = self.squeezed(asked, room, limit.fitting, folder, &mut span)?;
        let Some(Squeezed { attempt, is_poor }) = squeezed else {
            return Ok(None);
        };
        let smaller = smaller(&attempt.encoding)?;
        let side = |size: (u32, u32)| f64::from(size.0);
        let shrunk = smaller.map_or(1.0, |smaller| side(smaller) / side(size_asked));
        let bytes_with_detail = if self.source().can_stay(self.entry) {
            self.source().bytes() as f64
        } else {
            bytes
        };
        Ok(Some(Estimate {
            bytes: (limit.bytes as f64 * CLOSE) as u64,
            files: 1,
            takes: sampled.takes * shrunk.powi(2) * COUNTED,
            smaller,
            files_with_detail: is_poor.then(|| in_files(bytes_with_detail)),
        }))
    }
}
