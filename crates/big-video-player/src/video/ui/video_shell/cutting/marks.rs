//! The parts marked for the new video, whether they stay or leave, and every
//! step back from them. No GTK.

use super::super::edit::parts::{Edge, MIN_PART, Parts, PartsMode, kept_ranges};

/// What one step back brings again.
#[derive(Clone, Debug)]
struct Marked {
    parts: Parts,
    mode: PartsMode,
}

impl Marked {
    /// Choosing a part changes nothing a person would want back.
    fn is_same_work(&self, other: &Self) -> bool {
        self.mode == other.mode
            && self.parts.pending() == other.parts.pending()
            && self.parts.ranges() == other.parts.ranges()
    }
}

/// The marks of one video with the steps that led to them.
#[derive(Debug)]
pub(in crate::video::ui) struct Marks {
    now: Marked,
    before: Vec<Marked>,
    undone: Vec<Marked>,
    /// The edge the last step moved: moved on, it is still the same step.
    moving: Option<(u64, Edge)>,
    /// The end last asked for was too near the start to make a part.
    is_too_short: bool,
}

impl Default for Marks {
    fn default() -> Self {
        Self {
            now: Marked {
                parts: Parts::default(),
                mode: PartsMode::Keep,
            },
            before: Vec::new(),
            undone: Vec::new(),
            moving: None,
            is_too_short: false,
        }
    }
}

impl Marks {
    /// The video's length in seconds; marks stay inside it.
    pub(super) fn set_duration(&mut self, duration: f64) {
        self.now.parts.set_duration(duration);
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

    pub(super) fn can_undo(&self) -> bool {
        !self.before.is_empty()
    }

    pub(super) fn can_redo(&self) -> bool {
        !self.undone.is_empty()
    }

    pub(super) fn undo(&mut self) {
        if let Some(earlier) = self.before.pop() {
            let left = self.replace(earlier);
            self.undone.push(left);
        }
    }

    pub(super) fn redo(&mut self) {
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

    pub(super) fn begin(&mut self, time: f64) {
        self.step(|now| now.parts.begin(time));
    }

    pub(super) fn finish(&mut self, time: f64) {
        self.step(|now| now.parts.finish(time));
        self.is_too_short = self.now.parts.pending().is_some();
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
        if self.moving == Some((id, edge)) {
            self.now.parts.move_edge(id, edge, time);
        } else {
            self.step(|now| now.parts.move_edge(id, edge, time));
        }
        self.moving = Some((id, edge));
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
    pub(super) fn leaving(&self) -> Vec<(f64, f64)> {
        let parts = self.now.parts.ranges();
        match self.now.mode {
            PartsMode::Remove => parts,
            PartsMode::Keep if parts.is_empty() => Vec::new(),
            PartsMode::Keep => kept_ranges(PartsMode::Remove, &parts, self.now.parts.duration()),
        }
    }

    /// The new video, when marking left one.
    pub(super) fn outcome(&self) -> Option<Outcome> {
        let kept = self.kept();
        (!kept.is_empty()).then_some(Outcome { kept })
    }
}

/// The new video as this one's pieces, one after the other.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Outcome {
    kept: Vec<(f64, f64)>,
}

/// How far from a piece's end the playhead still counts as at it: seeks land
/// some milliseconds off.
const AT_END: f64 = 0.02;
/// Seconds of the new video shown before a joint a person asks to see.
const BEFORE_JOINT: f64 = 3.0;

impl Outcome {
    pub(super) fn seconds(&self) -> f64 {
        self.kept.iter().map(|(start, end)| end - start).sum()
    }

    pub(super) fn joints(&self) -> usize {
        self.kept.len() - 1
    }

    /// How much of the new video is over when this one is at `position`.
    pub(super) fn elapsed(&self, position: f64) -> f64 {
        self.kept
            .iter()
            .map(|(start, end)| (position.min(*end) - start).max(0.0))
            .sum()
    }

    /// Where this video shows the second `elapsed` of the new one.
    fn position(&self, mut elapsed: f64) -> f64 {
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
    pub(super) fn go_on(&self, position: f64) -> GoOn {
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
    pub(super) fn piece_end(&self, position: f64) -> Option<f64> {
        let ends = self.kept.iter().map(|(_, end)| *end);
        ends.into_iter().find(|end| position < *end)
    }

    pub(super) fn start(&self) -> f64 {
        self.position(0.0)
    }
}

/// The next move while the new video is shown from this one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum GoOn {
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
    fn an_end_too_near_the_start_is_told_until_the_next_step() {
        let mut marks = marked(&[]);
        marks.begin(10.0);
        assert!(!marks.is_too_short());
        marks.finish(10.0 + MIN_PART / 2.0);
        assert!(marks.is_too_short());
        assert_eq!(marks.parts().pending(), Some(10.0));
        marks.finish(12.0);
        assert!(!marks.is_too_short());
        assert_eq!(marks.parts().ranges(), [(10.0, 12.0)]);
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
