//! The parts marked for the new video, whether they stay or leave, the other
//! changes to it, and every step back from them. No GTK.

use big_media_convert::{Cover, Cut, between};
use big_player_ui::cut_list::Cut as Part;
use big_video_converter::{Edits, OnTop, Title};

use super::parts::{Edge, MIN_PART, Parts, PartsMode, kept_ranges};

/// What one step back brings again.
#[derive(Clone, Debug)]
struct Marked {
    parts: Parts,
    mode: PartsMode,
    /// The changes that are no marks. The cutting screen makes none: the player
    /// shows its own.
    edits: Edits,
}

impl Marked {
    /// Choosing a part changes nothing a person would want back.
    fn is_same_work(&self, other: &Self) -> bool {
        self.mode == other.mode
            && self.edits == other.edits
            && self.parts.pending() == other.parts.pending()
            && self.parts.ranges() == other.parts.ranges()
    }
}

/// What the last step moved: moved on, it is still the same step.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Moving {
    Edge(u64, Edge),
    Level(&'static str),
}

/// The marks of one video with the steps that led to them.
#[derive(Debug)]
pub(in crate::video::ui) struct Marks {
    now: Marked,
    before: Vec<Marked>,
    undone: Vec<Marked>,
    moving: Option<Moving>,
    /// The end last asked for was too near the start to make a part.
    is_too_short: bool,
}

impl Default for Marks {
    fn default() -> Self {
        Self {
            now: Marked {
                parts: Parts::default(),
                mode: PartsMode::Keep,
                edits: Edits::NONE,
            },
            before: Vec::new(),
            undone: Vec::new(),
            moving: None,
            is_too_short: false,
        }
    }
}

impl Marks {
    /// The marks that make `edits` of a video of `duration` seconds, with no
    /// step to go back. Parts that stay are told by what leaves between them
    /// when that takes fewer marks.
    pub(in crate::video::ui) fn of(mut edits: Edits, duration: f64) -> Self {
        let kept: Vec<(f64, f64)> = std::mem::take(&mut edits.cuts)
            .iter()
            .map(|part| (part.start, part.stop))
            .collect();
        let mut marks = Self::default();
        marks.set_duration(duration);
        marks.now.edits = edits;
        if !kept.is_empty() {
            let leaving = kept_ranges(PartsMode::Remove, &kept, duration);
            let (mode, parts) = if leaving.len() < kept.len() {
                (PartsMode::Remove, leaving)
            } else {
                (PartsMode::Keep, kept)
            };
            marks.now.mode = mode;
            marks.now.parts.replace_all(&parts);
        }
        marks
    }

    /// The changes, with the parts to keep.
    pub(in crate::video::ui) fn edits(&self) -> Edits {
        let kept = self.kept().into_iter();
        Edits {
            cuts: kept.map(|(start, stop)| Cut { start, stop }).collect(),
            ..self.now.edits.clone()
        }
    }

    pub(in crate::video::ui) fn titles(&self) -> &[Title] {
        &self.now.edits.titles
    }

    pub(in crate::video::ui) fn covers(&self) -> &[Cover] {
        &self.now.edits.covers
    }

    pub(in crate::video::ui) fn on_top(&self) -> &[OnTop] {
        &self.now.edits.on_top
    }

    /// Change what is no mark. `level` names the one thing moved, so that
    /// moving it on stays one step.
    pub(in crate::video::ui) fn edit(
        &mut self,
        level: Option<&'static str>,
        change: impl FnOnce(&mut Edits),
    ) {
        let moving = level.map(Moving::Level);
        if moving.is_some() && self.moving == moving {
            change(&mut self.now.edits);
        } else {
            self.step(|now| change(&mut now.edits));
        }
        self.moving = moving;
    }

    /// Back to the video as it came, as one step.
    pub(in crate::video::ui) fn clear(&mut self) {
        self.step(|now| {
            now.parts.replace_all(&[]);
            now.parts.give_up();
            now.mode = PartsMode::Keep;
            now.edits = Edits::NONE;
        });
    }

    /// Whether the marks leave no video.
    pub(in crate::video::ui) fn leave_nothing(&self) -> bool {
        !self.now.parts.list().is_empty() && self.outcome().is_none()
    }

    /// The video's length in seconds; marks stay inside it.
    pub(in crate::video::ui) fn set_duration(&mut self, duration: f64) {
        self.now.parts.set_duration(duration);
    }

    pub(in crate::video::ui) fn duration(&self) -> f64 {
        self.now.parts.duration()
    }

    pub(super) fn parts(&self) -> &Parts {
        &self.now.parts
    }

    pub(super) fn mode(&self) -> PartsMode {
        self.now.mode
    }

    /// Nothing was done here that is worth keeping for this video.
    pub(super) fn is_untouched(&self) -> bool {
        self.before.is_empty() && self.undone.is_empty()
    }

    pub(in crate::video::ui) fn can_undo(&self) -> bool {
        !self.before.is_empty()
    }

    pub(in crate::video::ui) fn can_redo(&self) -> bool {
        !self.undone.is_empty()
    }

    /// How many steps there are to go back.
    pub(in crate::video::ui) fn steps(&self) -> usize {
        self.before.len()
    }

    /// Have what is moved next be a step of its own.
    pub(in crate::video::ui) fn end_step(&mut self) {
        self.moving = None;
    }

    pub(in crate::video::ui) fn undo(&mut self) {
        if let Some(earlier) = self.before.pop() {
            let left = self.replace(earlier);
            self.undone.push(left);
        }
    }

    pub(in crate::video::ui) fn redo(&mut self) {
        if let Some(later) = self.undone.pop() {
            let left = self.replace(later);
            self.before.push(left);
        }
    }

    fn replace(&mut self, marked: Marked) -> Marked {
        self.moving = None;
        self.is_too_short = false;
        let duration = self.now.parts.duration();
        let left = std::mem::replace(&mut self.now, marked);
        self.now.parts.set_duration(duration);
        left
    }

    fn step(&mut self, change: impl FnOnce(&mut Marked)) {
        let earlier = self.now.clone();
        change(&mut self.now);
        self.moving = None;
        self.is_too_short = false;
        if !self.now.is_same_work(&earlier) {
            self.before.push(earlier);
            self.undone.clear();
        }
    }

    pub(super) fn set_mode(&mut self, mode: PartsMode) {
        self.step(|now| now.mode = mode);
    }

    /// Have `leave` leave the video, and `stay` stay in it again, as one step.
    /// Returns what of `leave` was staying.
    pub(in crate::video::ui) fn take_out(&mut self, leave: &[Cut], stay: &[Cut]) -> Vec<Cut> {
        if leave.is_empty() && stay.is_empty() {
            return Vec::new();
        }
        let duration = self.now.parts.duration();
        let marked = self.leaving().into_iter();
        let leaving = marked.map(|(start, stop)| Cut { start, stop }).collect();
        let kept = [rest(leaving, duration), stay.to_vec()].concat();
        let leaving = rest(kept, duration);
        let others = [rest(leave.to_vec(), duration), leaving.clone()].concat();
        let taken = rest(others, duration);
        let parts: Vec<_> = leaving
            .iter()
            .chain(leave)
            .map(|cut| (cut.start, cut.stop))
            .collect();
        self.step(|now| {
            let begun = now
                .parts
                .pending()
                .filter(|_| now.mode == PartsMode::Remove);
            now.mode = if parts.is_empty() {
                PartsMode::Keep
            } else {
                PartsMode::Remove
            };
            now.parts.replace_all(&parts);
            if let Some(start) = begun {
                now.parts.begin(start);
            }
        });
        taken
    }

    pub(super) fn begin(&mut self, time: f64) {
        self.step(|now| now.parts.begin(time));
    }

    pub(super) fn finish(&mut self, time: f64) {
        self.step(|now| now.parts.finish(time));
        self.is_too_short = self.now.parts.pending().is_some();
    }

    /// Whether a part was too short to end, until `time` is far enough to end it.
    pub(super) fn was_too_short(&mut self, time: f64) -> bool {
        let far = |start: f64| (time - start).abs() >= MIN_PART;
        self.is_too_short && {
            self.is_too_short = !self.parts().pending().is_some_and(far);
            !self.is_too_short
        }
    }

    pub(super) fn is_too_short(&self) -> bool {
        self.is_too_short
    }

    pub(super) fn give_up(&mut self) {
        self.step(|now| now.parts.give_up());
    }

    pub(super) fn unmark(&mut self, id: u64) {
        self.step(|now| now.parts.remove(id));
    }

    pub(super) fn choose(&mut self, id: u64) {
        self.now.parts.select(id);
    }

    /// Choose the part at `time`, or the nearest one within `reach` seconds.
    pub(super) fn choose_near(&mut self, time: f64, reach: f64) {
        let away = |part: &Part| (part.start - time).max(time - part.end).max(0.0);
        let parts = self.parts().list().iter();
        let nearest = parts.min_by(|one, other| away(one).total_cmp(&away(other)));
        let near = nearest.filter(|part| away(part) <= reach);
        if let Some(id) = near.map(|part| part.id) {
            self.choose(id);
        }
    }

    /// Choose the part that begins after `position`, or before, or the neighbor
    /// of the chosen part there. Returns where it begins.
    pub(super) fn choose_beside(&mut self, position: f64, forward: bool) -> Option<f64> {
        // A seek to a part may land a frame before it.
        let is_here =
            |part: &Part| (part.start - MIN_PART..=part.end + MIN_PART).contains(&position);
        let chosen = self.parts().selected().filter(is_here);
        let from = chosen.map_or(position, |part| part.start);
        let parts = self.parts().list();
        let part = if forward {
            parts.iter().find(|part| part.start > from)
        } else {
            parts.iter().rfind(|part| part.start < from)
        };
        let (id, start) = part.map(|part| (part.id, part.start))?;
        self.choose(id);
        Some(start)
    }

    /// Move an end of part `id` to `time`, or as near as the part's other end
    /// and its neighbors let it. Returns where it is.
    pub(super) fn move_edge(&mut self, id: u64, edge: Edge, time: f64) -> Option<f64> {
        let parts = self.now.parts.list();
        let index = parts.iter().position(|part| part.id == id)?;
        let least = index
            .checked_sub(1)
            .map_or(0.0, |before| parts[before].end + MIN_PART);
        let most = parts
            .get(index + 1)
            .map_or(self.now.parts.duration(), |after| after.start - MIN_PART);
        let time = time.max(least).min(most);
        let moving = Some(Moving::Edge(id, edge));
        if self.moving == moving {
            self.now.parts.move_edge(id, edge, time);
        } else {
            self.step(|now| now.parts.move_edge(id, edge, time));
        }
        self.moving = moving;
        self.edge(id, edge)
    }

    /// Where an end of part `id` is.
    pub(super) fn edge(&self, id: u64, edge: Edge) -> Option<f64> {
        let part = self.now.parts.list().iter().find(|part| part.id == id)?;
        Some(match edge {
            Edge::Start => part.start,
            Edge::End => part.end,
        })
    }

    /// What the new video takes, in the order of this one.
    pub(super) fn kept(&self) -> Vec<(f64, f64)> {
        if self.now.parts.list().is_empty() {
            return Vec::new();
        }
        kept_ranges(
            self.now.mode,
            &self.now.parts.ranges(),
            self.now.parts.duration(),
        )
    }

    /// What the new video is without, in the order of this one.
    pub(in crate::video::ui) fn leaving(&self) -> Vec<(f64, f64)> {
        let parts = self.now.parts.ranges();
        match self.now.mode {
            PartsMode::Remove => parts,
            PartsMode::Keep if parts.is_empty() => Vec::new(),
            PartsMode::Keep => kept_ranges(PartsMode::Remove, &parts, self.now.parts.duration()),
        }
    }

    /// The new video, when marking left one.
    pub(in crate::video::ui) fn outcome(&self) -> Option<Outcome> {
        Outcome::of(self.kept())
    }

    /// What is left of this video, all of it without marks; `None` where that
    /// is nothing or the length is not known.
    pub(in crate::video::ui) fn left(&self) -> Option<Outcome> {
        let duration = self.duration();
        let is_whole = self.now.parts.list().is_empty() && duration > 0.0;
        if is_whole {
            Outcome::of(vec![(0.0, duration)])
        } else {
            self.outcome()
        }
    }
}

/// What `parts`, in any order, do not cover of `duration` seconds.
fn rest(mut parts: Vec<Cut>, duration: f64) -> Vec<Cut> {
    parts.sort_by(|one, other| one.start.total_cmp(&other.start));
    between(&parts, duration)
}

/// The new video as this one's pieces, one after the other.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::video::ui) struct Outcome {
    kept: Vec<(f64, f64)>,
}

/// How far from a piece's end the playhead still counts as at it: seeks land
/// some milliseconds off.
const AT_END: f64 = 0.02;
/// Seconds of the new video shown before a joint a person asks to see.
const BEFORE_JOINT: f64 = 3.0;

impl Outcome {
    /// The pieces between these seconds, in this order; `None` without one.
    pub(in crate::video::ui) fn of(kept: Vec<(f64, f64)>) -> Option<Self> {
        (!kept.is_empty()).then_some(Self { kept })
    }

    /// Where its pieces start and end in this video, in their order.
    pub(in crate::video::ui) fn pieces(&self) -> &[(f64, f64)] {
        &self.kept
    }

    pub(in crate::video::ui) fn seconds(&self) -> f64 {
        self.kept.iter().map(|(start, end)| end - start).sum()
    }

    pub(super) fn joints(&self) -> usize {
        self.kept.len() - 1
    }

    /// How much of the new video is over when this one is at `position`.
    pub(in crate::video::ui) fn elapsed(&self, position: f64) -> f64 {
        self.kept
            .iter()
            .map(|(start, end)| (position.min(*end) - start).max(0.0))
            .sum()
    }

    /// Where this video shows the second `elapsed` of the new one.
    pub(in crate::video::ui) fn position(&self, mut elapsed: f64) -> f64 {
        for &(start, end) in &self.kept {
            if elapsed < end - start {
                return start + elapsed;
            }
            elapsed -= end - start;
        }
        self.kept.last().map_or(0.0, |&(_, end)| end)
    }

    /// Where the new video has its joints, in its own seconds.
    fn joint_times(&self) -> impl Iterator<Item = f64> {
        self.kept[..self.joints()]
            .iter()
            .scan(0.0, |all, (start, end)| {
                *all += end - start;
                Some(*all)
            })
    }

    /// The number of the joint coming up at `position`, from 1, and in how
    /// many seconds.
    pub(super) fn next_joint(&self, position: f64) -> Option<(usize, f64)> {
        let elapsed = self.elapsed(position);
        self.joint_times()
            .enumerate()
            .find(|(_, at)| *at > elapsed)
            .map(|(index, at)| (index + 1, at - elapsed))
    }

    /// Where to go from `position` to see the next joint, or the one before.
    /// The joint already about to come counts as seen.
    pub(super) fn beside_joint(&self, position: f64, forward: bool) -> Option<f64> {
        let (coming, seconds) = self
            .next_joint(position)
            .unwrap_or((self.joints() + 1, f64::INFINITY));
        let number = match forward {
            true if seconds > BEFORE_JOINT + AT_END => coming,
            true => coming + 1,
            false => coming - 1,
        };
        let at = self.joint_times().nth(number.checked_sub(1)?)?;
        Some(self.position((at - BEFORE_JOINT).max(0.0)))
    }

    /// What playing the new video does at `position` of this one.
    pub(in crate::video::ui) fn go_on(&self, position: f64) -> GoOn {
        for &(start, end) in &self.kept {
            if position < start - AT_END {
                return GoOn::Skip(start);
            }
            if position < end - AT_END {
                return GoOn::Play;
            }
        }
        GoOn::End
    }

    /// Where the piece playing at `position` ends.
    pub(in crate::video::ui) fn piece_end(&self, position: f64) -> Option<f64> {
        let ends = self.kept.iter().map(|(_, end)| *end);
        ends.into_iter().find(|end| position < *end)
    }

    pub(super) fn start(&self) -> f64 {
        self.position(0.0)
    }
}

/// The next move while the new video is shown from this one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::video::ui) enum GoOn {
    Play,
    /// Go to this second: what lies between leaves.
    Skip(f64),
    End,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marked(spans: &[(f64, f64)]) -> Marks {
        let mut marks = Marks::default();
        marks.set_duration(100.0);
        for &(start, end) in spans {
            marks.begin(start);
            marks.finish(end);
        }
        marks
    }

    #[test]
    fn every_step_goes_back_and_forth() {
        let mut marks = marked(&[(10.0, 20.0)]);
        marks.set_mode(PartsMode::Remove);
        let id = marks.parts().list()[0].id;
        marks.unmark(id);
        assert_eq!(marks.parts().ranges(), []);

        marks.undo();
        assert_eq!(marks.parts().ranges(), [(10.0, 20.0)]);
        assert_eq!(marks.mode(), PartsMode::Remove);
        marks.undo();
        assert_eq!(marks.mode(), PartsMode::Keep);
        marks.undo();
        assert_eq!(marks.parts().pending(), Some(10.0));
        marks.undo();
        assert_eq!(marks.parts().pending(), None);
        assert!(!marks.can_undo());

        for _ in 0..4 {
            assert!(marks.can_redo());
            marks.redo();
        }
        assert_eq!(marks.parts().ranges(), []);
        assert!(!marks.can_redo());
        marks.undo();
        marks.begin(50.0);
        assert!(!marks.can_redo(), "a new step ends what was undone");
    }

    #[test]
    fn an_end_too_near_the_start_is_told_until_there_is_room() {
        let mut marks = marked(&[]);
        marks.begin(10.0);
        assert!(!marks.is_too_short());
        marks.finish(10.0 + MIN_PART / 2.0);
        assert!(marks.is_too_short());
        assert_eq!(marks.parts().pending(), Some(10.0));
        assert!(!marks.was_too_short(10.0 + MIN_PART / 4.0));
        assert!(marks.is_too_short());
        assert!(marks.was_too_short(12.0));
        assert!(!marks.is_too_short());
        marks.finish(12.0);
        assert_eq!(marks.parts().ranges(), [(10.0, 12.0)]);
    }

    #[test]
    fn a_level_moved_on_is_one_step() {
        let mut marks = marked(&[(10.0, 20.0)]);
        for hue in [1, 2, 3] {
            marks.edit(Some("hue"), |edits| edits.look.hue = hue);
        }
        marks.edit(None, |edits| edits.is_mirrored = true);
        marks.edit(None, |edits| edits.is_mirrored = true);
        marks.undo();
        assert!(!marks.edits().is_mirrored);
        assert_eq!(marks.edits().look.hue, 3);
        marks.undo();
        assert_eq!(marks.edits().look.hue, 0);
        assert_eq!(marks.parts().ranges(), [(10.0, 20.0)]);
        marks.redo();
        marks.edit(Some("hue"), |edits| edits.look.hue = 9);
        marks.undo();
        assert_eq!(marks.edits().look.hue, 3, "a step after going forth");
    }

    #[test]
    fn a_video_opens_with_the_parts_it_was_left_with() {
        let kept = |spans: &[(f64, f64)]| {
            let cut = |&(start, stop): &(f64, f64)| Cut { start, stop };
            Edits {
                cuts: spans.iter().map(cut).collect(),
                sound_delay: 0.5,
                ..Edits::NONE
            }
        };
        for (spans, mode, parts) in [
            (&[][..], PartsMode::Keep, 0),
            (&[(5.0, 20.0)], PartsMode::Keep, 1),
            (&[(0.0, 5.0), (20.0, 100.0)], PartsMode::Remove, 1),
            (&[(1.0, 5.0), (20.0, 90.0)], PartsMode::Keep, 2),
        ] {
            let marks = Marks::of(kept(spans), 100.0);
            assert_eq!(marks.edits(), kept(spans));
            assert_eq!((marks.mode(), marks.parts().list().len()), (mode, parts));
            assert!(marks.is_untouched() && marks.parts().selected().is_none());
        }
    }

    #[test]
    fn pauses_leave_beside_what_was_marked() {
        let cuts = |spans: &[(f64, f64)]| -> Vec<Cut> {
            let cut = |&(start, stop): &(f64, f64)| Cut { start, stop };
            spans.iter().map(cut).collect()
        };
        // The part that stays goes by what leaves around it.
        let mut marks = marked(&[(10.0, 90.0)]);
        let taken = marks.take_out(&cuts(&[(5.0, 12.0), (40.0, 50.0), (60.0, 61.0)]), &[]);
        assert_eq!(taken, cuts(&[(10.0, 12.0), (40.0, 50.0), (60.0, 61.0)]));
        assert_eq!(marks.mode(), PartsMode::Remove);
        assert_eq!(
            marks.leaving(),
            [(0.0, 12.0), (40.0, 50.0), (60.0, 61.0), (90.0, 100.0)]
        );
        // Only the longer one of them, in place of them all.
        let taken = marks.take_out(&cuts(&[(40.0, 50.0)]), &taken);
        assert_eq!(taken, cuts(&[(40.0, 50.0)]));
        assert_eq!(marks.kept(), [(10.0, 40.0), (50.0, 90.0)]);
        assert_eq!(marks.take_out(&taken, &[]), [], "it left already");
        marks.take_out(&[], &taken);
        assert_eq!(marks.kept(), [(10.0, 90.0)]);
        for _ in 0..3 {
            marks.undo();
        }
        assert_eq!(marks.mode(), PartsMode::Keep);
        assert_eq!(marks.parts().ranges(), [(10.0, 90.0)]);
    }

    #[test]
    fn choosing_a_part_is_no_step() {
        let mut marks = marked(&[(10.0, 20.0), (30.0, 40.0)]);
        let steps = marks.before.len();
        marks.choose(marks.parts().list()[0].id);
        marks.set_mode(PartsMode::Keep);
        assert_eq!(marks.before.len(), steps);
    }

    #[test]
    fn a_press_beside_a_part_chooses_the_nearest() {
        let mut marks = marked(&[(10.0, 11.0), (13.0, 14.0)]);
        let mut chosen = |time| {
            marks.choose_near(time, 1.5);
            marks.parts().selected().map(|part| part.start)
        };
        for (time, start) in [(10.5, 10.0), (12.2, 13.0), (11.8, 10.0), (15.0, 13.0)] {
            assert_eq!(chosen(time), Some(start), "at {time}");
        }
        assert_eq!(chosen(5.0), Some(13.0), "too far from any");
    }

    #[test]
    fn next_goes_from_where_the_person_is() {
        let mut marks = marked(&[(10.0, 11.0), (30.0, 40.0), (60.0, 70.0)]);
        assert_eq!(marks.choose_beside(0.0, true), Some(10.0));
        // A frame before the part, where the seek landed.
        assert_eq!(marks.choose_beside(9.97, true), Some(30.0));
        assert_eq!(marks.choose_beside(35.0, false), Some(10.0));
        assert_eq!(marks.choose_beside(50.0, true), Some(60.0));
        assert_eq!(marks.choose_beside(65.0, true), None);
        assert_eq!(marks.choose_beside(100.0, false), Some(60.0));
    }

    #[test]
    fn a_dragged_edge_is_one_step() {
        let mut marks = marked(&[(10.0, 20.0)]);
        let id = marks.parts().list()[0].id;
        for time in [11.0, 12.0, 13.0] {
            assert_eq!(marks.move_edge(id, Edge::Start, time), Some(time));
        }
        marks.move_edge(id, Edge::End, 25.0);
        marks.undo();
        assert_eq!(marks.parts().ranges(), [(13.0, 20.0)]);
        marks.undo();
        assert_eq!(marks.parts().ranges(), [(10.0, 20.0)]);
    }

    #[test]
    fn an_edge_stops_before_its_neighbors() {
        let mut marks = marked(&[(10.0, 20.0), (30.0, 40.0), (50.0, 60.0)]);
        let id = marks.parts().list()[1].id;
        assert_eq!(marks.move_edge(id, Edge::Start, 5.0), Some(20.0 + MIN_PART));
        assert_eq!(marks.move_edge(id, Edge::End, 55.0), Some(50.0 - MIN_PART));
        assert_eq!(marks.parts().list().len(), 3);
        assert_eq!(marks.move_edge(99, Edge::End, 55.0), None);
    }

    #[test]
    fn what_is_not_kept_leaves() {
        let mut marks = marked(&[(10.0, 20.0), (30.0, 40.0)]);
        let (parts, rest) = (
            [(10.0, 20.0), (30.0, 40.0)],
            [(0.0, 10.0), (20.0, 30.0), (40.0, 100.0)],
        );
        assert_eq!(marks.kept(), parts);
        assert_eq!(marks.leaving(), rest);
        marks.set_mode(PartsMode::Remove);
        assert_eq!(marks.kept(), rest);
        assert_eq!(marks.leaving(), parts);
        assert_eq!(marked(&[]).leaving(), []);
    }

    #[test]
    fn nothing_marked_makes_no_video() {
        let mut marks = marked(&[]);
        assert_eq!(marks.outcome(), None);
        marks.set_mode(PartsMode::Remove);
        assert_eq!(marks.outcome(), None);
        marks.begin(0.0);
        marks.finish(100.0);
        assert_eq!(marks.outcome(), None, "everything leaves");
    }

    /// Pieces of 10, 5 and 20 seconds, by hand: joints at 10 and 15.
    #[test]
    fn the_new_video_is_shown_from_this_one() {
        let outcome = marked(&[(10.0, 20.0), (40.0, 45.0), (60.0, 80.0)])
            .outcome()
            .unwrap();
        assert_eq!(outcome.seconds(), 35.0);
        assert_eq!(outcome.start(), 10.0);
        assert_eq!(outcome.elapsed(5.0), 0.0);
        assert_eq!(outcome.elapsed(42.0), 12.0);
        assert_eq!(outcome.elapsed(50.0), 15.0);
        assert_eq!(outcome.next_joint(17.0), Some((1, 3.0)));
        assert_eq!(outcome.next_joint(40.0), Some((2, 5.0)));
        assert_eq!(outcome.next_joint(70.0), None);
        assert_eq!(outcome.beside_joint(12.0, true), Some(17.0));
        assert_eq!(outcome.beside_joint(17.0, true), Some(42.0));
        assert_eq!(outcome.beside_joint(12.0, false), None);
        assert_eq!(outcome.beside_joint(41.0, false), Some(17.0));
        assert_eq!(outcome.beside_joint(70.0, false), Some(42.0));
        assert_eq!(outcome.beside_joint(70.0, true), None);

        for (position, wanted) in [
            (3.0, GoOn::Skip(10.0)),
            (10.0, GoOn::Play),
            (19.9, GoOn::Play),
            (20.0, GoOn::Skip(40.0)),
            (30.0, GoOn::Skip(40.0)),
            (39.99, GoOn::Play),
            (79.99, GoOn::End),
        ] {
            assert_eq!(outcome.go_on(position), wanted, "{position}");
        }
    }
}
