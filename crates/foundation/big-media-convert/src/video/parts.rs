//! The marked parts of a video, and the time everything gets in the new file.

use std::fmt::Write as _;

use big_media_data::i18n::i18n;

use super::Clip;
use super::source::{Chapter, PictureTrack, VideoSource};
use crate::error::{Error, Result};
use crate::job::{CutUse, Cuts};
use crate::media::{AudioTrack, Cut, END_TOLERANCE, between};
use crate::process::Cancel;

/// Removed seconds that cost as much to decode as opening the video once more,
/// which starts at the key frame before.
const SECONDS_PER_OPENING: f64 = 10.0;
/// Seconds read around the parts, for times the file rounded.
const MARGIN: f64 = 0.1;
/// Packets are decoded up to this many seconds before they are shown.
const LONGEST_DELAY: f64 = 2.0;
/// Times this near are one, rounded differently by two files.
const SAME: f64 = 0.002;

/// The parts of `source` to keep, in the order of the new file. None for all
/// of it.
pub(super) fn placed(source: &VideoSource, marked: &[Cut], cuts: Cuts) -> Result<Vec<Cut>> {
    if marked.is_empty() {
        return Ok(Vec::new());
    }
    // Those of a photo only say how long it is shown.
    let is_removal = cuts.used_for == CutUse::Remove && !source.is_photo();
    let end = source.seconds();
    let mut parts = Vec::with_capacity(marked.len());
    for cut in marked {
        if !cut.is_valid() {
            return Err(Error::new(i18n(
                "Every segment must have a finite end time after its start.",
            )));
        }
        if end.is_some_and(|end| cut.start >= end || cut.stop > end + END_TOLERANCE) {
            return Err(Error::new(i18n(
                "A segment extends beyond the end of the video. Adjust its end time.",
            )));
        }
        parts.push(Cut {
            stop: end.map_or(cut.stop, |end| cut.stop.min(end)),
            ..*cut
        });
    }
    if is_removal || !cuts.in_marked_order {
        parts.sort_by(|one, other| one.start.total_cmp(&other.start));
    }
    if is_removal {
        let end = end.ok_or_else(|| {
            Error::new(i18n(
                "The length of this file is unknown, so marked segments cannot be removed. Keep them instead.",
            ))
        })?;
        parts = between(&parts, end);
    }
    let grid = source.picture.grid().filter(|_| !source.is_photo());
    let mut parts: Vec<_> = parts
        .into_iter()
        .map(|cut| match grid {
            Some((first, frame)) => cut.on_grid(first, frame),
            None => cut,
        })
        .filter(|cut| cut.stop > cut.start)
        .collect();
    if parts.is_empty() {
        return Err(Error::new(if is_removal {
            i18n("The whole file is marked for removal.")
        } else {
            i18n("A segment must contain at least one picture.")
        }));
    }
    if cuts.used_for != CutUse::Separate {
        // Parts that touch are one: nothing is encoded for a seam between them.
        parts.dedup_by(|next, one| {
            let touch = (next.start - one.stop).abs() < SAME;
            if touch {
                one.stop = next.stop;
            }
            touch
        });
    }
    Ok(parts)
}

impl Cut {
    /// With both ends where frames of `frame` seconds meet, counted from
    /// `first`. Sound and picture then last the same.
    fn on_grid(self, first: f64, frame: f64) -> Self {
        let near = |time: f64| {
            ((time - first) / frame)
                .round()
                .mul_add(frame, first)
                .max(0.0)
        };
        Self {
            start: near(self.start),
            stop: near(self.stop),
        }
    }
}

/// Whether nothing of `parts` comes before or twice.
pub(super) fn is_in_order(parts: &[Cut]) -> bool {
    parts.is_sorted_by(|one, next| one.stop <= next.start)
}

pub(super) fn seconds(parts: &[Cut]) -> f64 {
    parts.iter().map(|part| part.seconds()).sum()
}

/// Where in the video `share` of the length of `parts` has passed.
pub(super) fn place(parts: &[Cut], share: f64) -> f64 {
    let mut left = seconds(parts) * share;
    for part in parts {
        if left < part.seconds() {
            return part.start + left;
        }
        left -= part.seconds();
    }
    parts.last().map_or(0.0, |part| part.start)
}

/// A clip that was opened.
#[derive(Debug, Clone)]
pub(super) struct Shown<'a> {
    pub(super) clip: &'a Clip,
    pub(super) source: &'a VideoSource,
    /// The files of its overlays, where they are not drawn ones.
    pub(super) over: &'a [Option<VideoSource>],
    /// What to keep of it, in order. Empty for all of it.
    pub(super) parts: Vec<Cut>,
}

impl<'a> Shown<'a> {
    /// How long it is shown, 0 when unknown.
    pub(super) fn seconds(&self) -> f64 {
        if self.parts.is_empty() {
            self.source.seconds().unwrap_or(0.0)
        } else {
            seconds(&self.parts)
        }
    }

    /// The first sound of it that was not left out, the one a film has.
    pub(super) fn sound(&self) -> Option<AudioTrack> {
        self.source.first_sound(&self.clip.left_out)
    }

    /// The same clip with nothing but `parts` of it.
    pub(super) fn only(&self, parts: Vec<Cut>) -> Shown<'a> {
        Shown { parts, ..*self }
    }

    /// What one encoding of its picture makes at a time.
    pub(super) fn shots(&self) -> Vec<Shot<'_>> {
        let shot = |run| Shot { shown: self, run };
        if self.parts.is_empty() {
            return vec![shot(None)];
        }
        let runs = runs(&self.parts, self.clip.look.is_steady);
        runs.into_iter().map(|run| shot(Some(run))).collect()
    }
}

/// What one encoding of a picture makes.
#[derive(Debug, Clone, Copy)]
pub(super) struct Shot<'a> {
    pub(super) shown: &'a Shown<'a>,
    /// `None` is all of it.
    pub(super) run: Option<Run<'a>>,
}

impl<'a> Shot<'a> {
    pub(super) fn seconds(self) -> f64 {
        self.run.map_or_else(|| self.shown.seconds(), Run::seconds)
    }

    /// When the first frame of each part comes on, for [`Self::led`].
    pub(super) fn shown_from(self, cancel: &Cancel) -> Result<Vec<f64>> {
        self.picked().map_or(Ok(Vec::new()), |run| {
            self.shown.source.shown_from(run.parts, cancel)
        })
    }

    /// The same, whose parts begin with the frames that came on at `shown_from`,
    /// read from where the first can be decoded.
    pub(super) fn led<'b>(self, shown_from: &'b [f64], cancel: &Cancel) -> Result<Shot<'b>>
    where
        'a: 'b,
    {
        let Some(run) = self.picked() else {
            return Ok(self);
        };
        let mut run = Run { shown_from, ..run };
        if run.start() > 0.0 {
            run.key = self.shown.source.key_frame_before(run.start(), cancel)?;
        }
        Ok(Shot {
            run: Some(run),
            ..self
        })
    }

    /// What it shows of the clip, in order. Empty for all of it.
    pub(super) fn parts(self) -> &'a [Cut] {
        self.run.map_or_default(|run| run.parts)
    }

    /// The parts to pick from the frames of the source, of which a photo has
    /// one alone.
    pub(super) fn picked(self) -> Option<Run<'a>> {
        self.run.filter(|_| !self.shown.source.is_photo())
    }
}

/// What a video made of `clips` shows during `stretches`, in order.
pub(super) fn shown_during<'a>(clips: &[Shown<'a>], stretches: &[Cut]) -> Vec<Shown<'a>> {
    let mut before = 0.0;
    let mut shown = Vec::new();
    for clip in clips {
        let own = stretches.iter().map(|stretch| Cut {
            start: stretch.start - before,
            stop: stretch.stop - before,
        });
        let parts: Vec<_> = if clip.parts.is_empty() {
            own.collect()
        } else {
            own.flat_map(|stretch| during(&clip.parts, stretch))
                .collect()
        };
        before += clip.seconds();
        if !parts.is_empty() {
            shown.push(clip.only(parts));
        }
    }
    shown
}

/// What a video made of `parts` shows during `stretch`, as parts of its source.
fn during(parts: &[Cut], stretch: Cut) -> Vec<Cut> {
    let mut during = Vec::new();
    let mut before = 0.0;
    for part in parts {
        let shown = Cut {
            start: part.start + (stretch.start - before).max(0.0),
            stop: part.start + (stretch.stop - before).min(part.seconds()),
        };
        if shown.stop > shown.start {
            during.push(shown);
        }
        before += part.seconds();
    }
    during
}

/// A stretch of the new video that becomes a file of its own, by copying what
/// other files hold.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Piece {
    /// In seconds of the new video.
    pub(super) stretch: Cut,
    /// The picture after it is taken too: the file keeps it before some that
    /// are shown earlier.
    pub(super) takes_next: bool,
}

impl Piece {
    /// Its packets in a file that begins `later` than the new video.
    pub(super) fn of(self, later: f64) -> Copied {
        let start = self.stretch.start - later;
        // A key frame at the very second sought can be taken as before it.
        let from = (start - MARGIN).max(0.0);
        Copied {
            from,
            moved: from - start,
            lasts: self.stretch.seconds(),
        }
    }
}

/// What a [`Piece`] copies of a file.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Copied {
    /// Where FFmpeg starts reading.
    pub(super) from: f64,
    /// When what is there comes in the piece.
    moved: f64,
    lasts: f64,
}

impl Copied {
    /// What `piece` copies of the source, read from the second `from`.
    pub(super) fn read_from(from: f64, piece: Piece) -> Self {
        Self {
            from,
            moved: from - piece.stretch.start,
            lasts: piece.stretch.seconds(),
        }
    }

    /// Where FFmpeg starts reading the file, and for how long.
    pub(super) fn input(self) -> Vec<String> {
        let length = self.lasts - self.moved + LONGEST_DELAY;
        let mut options = vec!["-t".to_owned(), format!("{length:.6}")];
        if self.from > 0.0 {
            // Sought at 0, MP4 leaves out the sound before the first picture.
            options.extend(["-ss".to_owned(), format!("{:.6}", self.from)]);
        }
        options
    }

    /// FFmpeg's packet filters that keep what is shown in the piece, and with
    /// `takes_next` the picture at its end.
    pub(super) fn filters(self, takes_next: bool) -> String {
        let Self { moved, lasts, .. } = self;
        let end = if takes_next {
            lasts + SAME
        } else {
            lasts - SAME
        };
        let last = end - moved;
        let earlier = if moved < 0.0 {
            format!("lt(pts*tb,{:.6})+", -SAME - moved)
        } else {
            // AAC begins with a packet before the first picture.
            String::new()
        };
        format!(
            "noise=drop='{earlier}gte(pts*tb,{last:.6})',\
             setts=pts='PTS+round({moved:.6}/TB)':dts='DTS+round({moved:.6}/TB)'"
        )
    }
}

/// `parts` in groups that one decoder reads through, or each alone.
fn runs(parts: &[Cut], are_apart: bool) -> Vec<Run<'_>> {
    let are_near = |one: &Cut, next: &Cut| {
        !are_apart && one.stop <= next.start && next.start - one.stop <= SECONDS_PER_OPENING
    };
    let run = |parts| Run {
        parts,
        shown_from: &[],
        key: None,
    };
    parts.chunk_by(are_near).map(run).collect()
}

/// Parts near each other, in the order of the source.
#[derive(Debug, Clone, Copy)]
pub(super) struct Run<'a> {
    parts: &'a [Cut],
    /// The second at which the first frame of each part comes on, before the part
    /// where it stays for long. Empty for the start of each.
    shown_from: &'a [f64],
    /// The second of the key frame they are read from, where FFmpeg does not
    /// find it by itself.
    key: Option<f64>,
}

impl Run<'_> {
    pub(super) fn seconds(self) -> f64 {
        seconds(self.parts)
    }

    fn start(self) -> f64 {
        let part = self.parts.first().map(|part| part.start);
        self.shown_from.first().copied().or(part).unwrap_or(0.0)
    }

    /// The second of the source FFmpeg starts reading at.
    pub(super) fn from(self) -> f64 {
        (self.key.unwrap_or(self.start()) - MARGIN).max(0.0)
    }

    /// Where FFmpeg starts reading the source, and for how long.
    pub(super) fn input(self) -> Vec<String> {
        let stop = self.parts.last().map_or(0.0, |part| part.stop);
        let length = stop + MARGIN - self.from();
        let written = |seconds: f64| format!("{seconds:.6}");
        let mut options = vec!["-ss".into(), written(self.from())];
        options.extend(["-t".into(), written(length)]);
        if self.key.is_some() {
            // The decoder leaves out frames for longer than they are incomplete,
            // and those that are come before the parts.
            options.extend(["-flags:v".into(), "+output_corrupt".into()]);
        }
        options
    }

    /// The filters that keep the frames of these parts of `track`, one part
    /// after the other.
    pub(super) fn filters(self, track: &PictureTrack) -> String {
        // The time of a frame can be written a little before the parts meet.
        let early = track.grid().map_or(0.0, |(_, frame)| frame / 2.0);
        let mut shown = self.parts.to_vec();
        for (part, &from) in shown.iter_mut().zip(self.shown_from) {
            part.start = from;
        }
        let picked = by_part(&counted(&shown, self.from() + early), "t", &|part, _| {
            format!("gte(t,{:.6})*lt(t,{:.6})", part.start, part.stop)
        });
        let times = kept_before(self.parts, self.from(), "T");
        // Where nothing is shown yet when the first part begins, the first frame is.
        format!("select='{picked}',setpts='if(eq(N,0),0,round(({times})/TB))'")
    }
}

/// FFmpeg's expression for the seconds of `parts` that lie before `time`, which
/// it counts from the second `from`: the time in the new file of what is shown
/// then. `parts` are in the order of the source.
fn kept_before(parts: &[Cut], from: f64, time: &str) -> String {
    by_part(&counted(parts, from), time, &|part, before| {
        let (start, length) = (part.start, part.seconds());
        format!("({before:.6}+clip({time}-({start:.6}),0,{length:.6}))")
    })
}

/// `parts` with their ends counted from the second `from`, each with the
/// seconds of those before it.
fn counted(parts: &[Cut], from: f64) -> Vec<(Cut, f64)> {
    let mut counted = Vec::with_capacity(parts.len());
    let mut before = 0.0;
    for part in parts {
        let moved = Cut {
            start: part.start - from,
            stop: part.stop - from,
        };
        counted.push((moved, before));
        before += part.seconds();
    }
    counted
}

/// FFmpeg's expression that is `one` of the last of `parts` to begin before
/// `time`. It halves them at each step: FFmpeg refuses a sum of a hundred, and
/// evaluates this for each frame.
fn by_part(parts: &[(Cut, f64)], time: &str, one: &dyn Fn(Cut, f64) -> String) -> String {
    match parts {
        [] => "0".to_owned(),
        [(part, before)] => one(*part, *before),
        _ => {
            let (early, late) = parts.split_at(parts.len() / 2);
            format!(
                "if(lt({time},{:.6}),{},{})",
                late[0].0.start,
                by_part(early, time, one),
                by_part(late, time, one)
            )
        }
    }
}

/// FFmpeg's packet filters that keep the subtitles shown within `parts`, which
/// are in the order of the source, and only as long as those last. The source
/// is read from the second `from`.
pub(super) fn subtitle_filters(parts: &[Cut], from: f64) -> String {
    // One names them in small letters and the other in capitals.
    let kept = |time: &str| kept_before(parts, from, time);
    let (begins, ends) = (kept("pts*tb"), kept("(pts+duration)*tb"));
    let (begins_at, ends_at) = (kept("PTS*TB"), kept("(PTS+DURATION)*TB"));
    format!(
        "noise=drop='lte({ends}-({begins}),0)',\
         setts=ts='round(({begins_at})/TB)':duration='round(({ends_at}-({begins_at}))/TB)'"
    )
}

/// The chapters of `parts` as FFmpeg reads them from a file.
pub(super) fn chapters(parts: &[Cut], chapters: &[Chapter]) -> String {
    let mut placed: Vec<(usize, f64, f64)> = Vec::new();
    let mut before = 0.0;
    for part in parts {
        for (number, chapter) in chapters.iter().enumerate() {
            let start = before + chapter.start.max(part.start) - part.start;
            let stop = before + chapter.stop.min(part.stop) - part.start;
            if stop <= start {
                continue;
            }
            match placed.last_mut() {
                // The same one goes on after what was cut out of it.
                Some((last, _, end)) if *last == number => *end = stop,
                _ => placed.push((number, start, stop)),
            }
        }
        before += part.seconds();
    }
    let mut text = ";FFMETADATA1\n".to_owned();
    for (number, start, stop) in placed {
        let at = |time: f64| (time * 1000.0).round();
        let _ = write!(
            text,
            "[CHAPTER]\nTIMEBASE=1/1000\nSTART={}\nEND={}\ntitle=",
            at(start),
            at(stop)
        );
        for character in chapters[number].title.chars() {
            if matches!(character, '=' | ';' | '#' | '\\' | '\n') {
                text.push('\\');
            }
            text.push(character);
        }
        text.push('\n');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cuts(ends: &[(f64, f64)]) -> Vec<Cut> {
        let cut = |&(start, stop)| Cut { start, stop };
        ends.iter().map(cut).collect()
    }

    #[test]
    fn a_far_or_earlier_part_opens_the_video_again() {
        let parts = cuts(&[
            (0.0, 1.0),
            (10.0, 12.0),
            (23.0, 24.0),
            (3.0, 4.0),
            (3.5, 5.0),
        ]);
        let lengths: Vec<_> = runs(&parts, false)
            .iter()
            .map(|run| run.parts.len())
            .collect();
        assert_eq!(lengths, [2, 1, 1, 1]);
        assert_eq!(runs(&parts, true).len(), parts.len());
        assert!(is_in_order(&parts[..3]) && !is_in_order(&parts[3..]));
    }

    #[test]
    fn a_stretch_shows_what_its_parts_do() {
        let parts = cuts(&[(10.0, 12.0), (3.0, 6.0)]);
        for (stretch, shown) in [
            ((0.0, 1.0), &[(10.0, 11.0)][..]),
            ((1.0, 4.0), &[(11.0, 12.0), (3.0, 5.0)]),
            ((2.0, 5.0), &[(3.0, 6.0)]),
        ] {
            let stretch = cuts(&[stretch])[0];
            assert_eq!(during(&parts, stretch), cuts(shown), "{stretch:?}");
        }
    }

    #[test]
    fn parts_end_where_frames_meet() {
        let frame = 1001.0 / 30_000.0;
        let cut = Cut {
            start: 1.0,
            stop: 2.0,
        };
        let placed = cut.on_grid(0.02, frame);
        for (time, frames) in [(placed.start, 29.0), (placed.stop, 59.0)] {
            assert!((time - (0.02 + frames * frame)).abs() < 1e-9, "{time}");
        }
    }

    #[test]
    fn a_chapter_follows_every_part_it_is_in() {
        let chapter = |start, stop, title: &str| Chapter {
            start,
            stop,
            title: title.to_owned(),
        };
        let all = [chapter(0.0, 5.0, "One=1"), chapter(5.0, 9.0, "Two")];
        let parts = cuts(&[(6.0, 7.0), (3.0, 3.5), (4.0, 4.5), (4.5, 6.0)]);
        let text = chapters(&parts, &all);
        let chapters: Vec<_> = text.split("[CHAPTER]\nTIMEBASE=1/1000\n").collect();
        assert_eq!(
            chapters,
            [
                ";FFMETADATA1\n",
                "START=0\nEND=1000\ntitle=Two\n",
                "START=1000\nEND=2500\ntitle=One\\=1\n",
                "START=2500\nEND=3500\ntitle=Two\n",
            ]
        );
    }
}
