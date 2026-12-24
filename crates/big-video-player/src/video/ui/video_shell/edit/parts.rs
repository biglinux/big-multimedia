//! The parts of the video marked in edit mode (the cuts), the selected one,
//! the cut being marked, and what the cuts mean when the video is saved.
//! No GTK: [`CutList`] keeps the parts sorted and merged, this adds the
//! selection and the marking flow around it.

use big_player_ui::cut_list::{Cut, CutList, MIN_CUT_MILLISECONDS};

/// The shortest part, in seconds. A part marked up to its neighbor stops
/// this short of it, as touching parts merge into one.
pub(in super::super) const MIN_PART: f64 = MIN_CUT_MILLISECONDS / 1000.0;

/// A piece left between removed parts shorter than this is the gap a part
/// marked up to its neighbor leaves, or a slip of the mark, not video to keep.
const MIN_KEPT_PIECE: f64 = MIN_PART * 1.5;

/// The narrowest stretch of video the thumbnail strip shows, in seconds.
const MIN_STRIP_SPAN: f64 = 30.0;

/// What saving does with the marked parts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartsMode {
    Keep,
    Remove,
}

/// One end of a part.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Edge {
    #[default]
    Start,
    End,
}

/// The marked parts of the open video and the selected one.
#[derive(Clone, Debug, Default)]
pub(in super::super) struct Parts {
    cuts: CutList,
    duration: f64,
    selected: Option<u64>,
}

impl Parts {
    /// The video's length in seconds; marks stay inside it.
    pub(in super::super) fn set_duration(&mut self, duration: f64) {
        self.duration = duration.max(0.0);
        self.cuts.set_duration(self.duration);
    }

    pub(in super::super) fn duration(&self) -> f64 {
        self.duration
    }

    pub(in super::super) fn list(&self) -> &[Cut] {
        self.cuts.cuts()
    }

    /// The marked parts as `(start, end)`, sorted and disjoint.
    pub(in super::super) fn ranges(&self) -> Vec<(f64, f64)> {
        self.cuts.ranges()
    }

    pub(in super::super) fn selected(&self) -> Option<Cut> {
        let id = self.selected?;
        self.list().iter().copied().find(|cut| cut.id == id)
    }

    pub(in super::super) fn select(&mut self, id: u64) {
        if self.list().iter().any(|cut| cut.id == id) {
            self.selected = Some(id);
        }
    }

    fn clear(&mut self) {
        self.cuts.clear();
        self.selected = None;
    }

    /// Where the cut being marked starts, while its end is not marked yet.
    pub(in super::super) fn pending(&self) -> Option<f64> {
        self.cuts.pending()
    }

    /// New Cut: a cut starts at `time`, replacing a start not ended yet.
    pub(in super::super) fn begin(&mut self, time: f64) {
        self.cuts.cancel_pending();
        self.cuts.mark(self.clamp(time));
        self.selected = None;
    }

    /// End the cut begun with [`Self::begin`] at `time`, before or after its
    /// start, and select it. Closer than the shortest part to the start, the
    /// start keeps waiting.
    pub(in super::super) fn finish(&mut self, time: f64) {
        let Some(start) = self.pending() else {
            return;
        };
        let time = self.clamp(time);
        if self.cuts.mark(time) {
            self.select_containing(f64::midpoint(start, time));
        }
    }

    /// Give up the cut begun and not ended.
    pub(in super::super) fn give_up(&mut self) {
        self.cuts.cancel_pending();
    }

    /// Replace every part with `ranges`, as a silence search found them.
    pub(super) fn replace_all(&mut self, ranges: &[(f64, f64)]) {
        self.clear();
        for &(start, end) in ranges {
            self.add(start, end);
        }
        self.selected = None;
    }

    /// Move one edge of part `id` to `time`, short of the other edge.
    pub(in super::super) fn move_edge(&mut self, id: u64, edge: Edge, time: f64) {
        let Some(part) = self.list().iter().copied().find(|cut| cut.id == id) else {
            return;
        };
        let time = self.clamp(time);
        match edge {
            Edge::Start => self.set_times(id, time.min(part.end - MIN_PART), part.end),
            Edge::End => self.set_times(id, part.start, time.max(part.start + MIN_PART)),
        }
    }

    /// Replace part `id`, merged with any part it now overlaps.
    fn set_times(&mut self, id: u64, start: f64, end: f64) {
        if self.cuts.set_cut_times(id, start, end) {
            self.select_containing(f64::midpoint(start, end));
        }
    }

    /// Delete part `id`; when it was the selected one, its neighbor before,
    /// else after, is selected next.
    pub(in super::super) fn remove(&mut self, id: u64) {
        let index = self.list().iter().position(|cut| cut.id == id);
        if !self.cuts.delete(id) || self.selected != Some(id) {
            return;
        }
        self.selected = index
            .and_then(|index| self.list().get(index.saturating_sub(1)))
            .map(|cut| cut.id);
    }

    fn add(&mut self, start: f64, end: f64) {
        if end - start < MIN_PART {
            return;
        }
        // Both inside the video and a whole part apart: the second mark
        // commits, so no first mark is left waiting.
        self.cuts.mark(start);
        self.cuts.mark(end);
        self.select_containing(f64::midpoint(start, end));
    }

    fn select_containing(&mut self, time: f64) {
        self.selected = self
            .list()
            .iter()
            .find(|cut| cut.start <= time && time <= cut.end)
            .map(|cut| cut.id);
    }

    fn clamp(&self, time: f64) -> f64 {
        time.clamp(0.0, self.duration)
    }
}

/// What the converter keeps of a video of `duration` seconds: the parts in
/// keep mode, what lies between them in remove mode, without the pieces
/// shorter than [`MIN_KEPT_PIECE`].
pub(in super::super) fn kept_ranges(
    mode: PartsMode,
    parts: &[(f64, f64)],
    duration: f64,
) -> Vec<(f64, f64)> {
    match mode {
        PartsMode::Keep => parts.to_vec(),
        PartsMode::Remove => {
            let mut kept = Vec::with_capacity(parts.len() + 1);
            let mut from = 0.0;
            for &(start, end) in parts {
                if start - from >= MIN_KEPT_PIECE {
                    kept.push((from, start));
                }
                from = end;
            }
            if duration - from >= MIN_KEPT_PIECE {
                kept.push((from, duration));
            }
            kept
        }
    }
}

/// The stretch of a video of `duration` seconds the thumbnail strip shows to
/// put `focus` in view: a little wider than it, never narrower than
/// [`MIN_STRIP_SPAN`], and inside the video.
pub(super) fn strip_window(duration: f64, focus: (f64, f64)) -> (f64, f64) {
    let span = ((focus.1 - focus.0) * 1.25)
        .max(MIN_STRIP_SPAN)
        .min(duration);
    let center = f64::midpoint(focus.0, focus.1);
    let start = (center - span / 2.0).clamp(0.0, (duration - span).max(0.0));
    (start, start + span)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(duration: f64) -> Parts {
        let mut parts = Parts::default();
        parts.set_duration(duration);
        parts
    }

    fn spans(parts: &Parts) -> Vec<(f64, f64)> {
        parts.ranges()
    }

    fn selected_span(parts: &Parts) -> Option<(f64, f64)> {
        parts.selected().map(|cut| (cut.start, cut.end))
    }

    fn cut(parts: &mut Parts, start: f64, end: f64) {
        parts.begin(start);
        parts.finish(end);
    }

    #[test]
    fn begin_then_finish_makes_cut() {
        let mut parts = parts(100.0);
        parts.begin(10.0);
        assert_eq!(parts.pending(), Some(10.0));
        assert_eq!(spans(&parts), Vec::<(f64, f64)>::new());
        parts.finish(25.0);
        assert_eq!(parts.pending(), None);
        assert_eq!(spans(&parts), [(10.0, 25.0)]);
        assert_eq!(selected_span(&parts), Some((10.0, 25.0)));
        // Ended before its start: the cut runs between the two.
        cut(&mut parts, 60.0, 40.0);
        assert_eq!(spans(&parts), [(10.0, 25.0), (40.0, 60.0)]);
        assert_eq!(selected_span(&parts), Some((40.0, 60.0)));
    }

    #[test]
    fn short_finish_keeps_start() {
        let mut parts = parts(100.0);
        parts.begin(10.0);
        parts.finish(10.05);
        assert_eq!(spans(&parts), Vec::<(f64, f64)>::new());
        assert_eq!(parts.pending(), Some(10.0));
        parts.finish(10.1);
        assert_eq!(spans(&parts), [(10.0, 10.1)]);
    }

    #[test]
    fn begin_again_moves_start() {
        let mut parts = parts(100.0);
        cut(&mut parts, 10.0, 20.0);
        parts.begin(50.0);
        assert_eq!(parts.selected(), None);
        parts.begin(55.0);
        parts.finish(70.0);
        assert_eq!(spans(&parts), [(10.0, 20.0), (55.0, 70.0)]);
        parts.begin(80.0);
        parts.give_up();
        assert_eq!(parts.pending(), None);
        parts.finish(90.0);
        assert_eq!(spans(&parts), [(10.0, 20.0), (55.0, 70.0)]);
    }

    #[test]
    fn overlapping_cut_merges() {
        let mut parts = parts(100.0);
        cut(&mut parts, 10.0, 20.0);
        cut(&mut parts, 30.0, 40.0);
        cut(&mut parts, 15.0, 35.0);
        assert_eq!(spans(&parts), [(10.0, 40.0)]);
        assert_eq!(selected_span(&parts), Some((10.0, 40.0)));
    }

    #[test]
    fn cuts_clamp_to_video() {
        let mut parts = parts(50.0);
        cut(&mut parts, -4.0, 80.0);
        assert_eq!(spans(&parts), [(0.0, 50.0)]);
    }

    #[test]
    fn edges_stop_short_of_each_other() {
        let mut parts = parts(100.0);
        cut(&mut parts, 10.0, 20.0);
        let id = parts.selected().unwrap().id;
        parts.move_edge(id, Edge::Start, 25.0);
        assert_eq!(spans(&parts), [(19.9, 20.0)]);
        parts.move_edge(id, Edge::End, 5.0);
        assert_eq!(spans(&parts), [(19.9, 20.0)]);
        parts.move_edge(id, Edge::End, 130.0);
        assert_eq!(spans(&parts), [(19.9, 100.0)]);
        parts.move_edge(id, Edge::Start, -1.0);
        assert_eq!(spans(&parts), [(0.0, 100.0)]);
    }

    #[test]
    fn remove_selects_neighbor() {
        let mut parts = parts(100.0);
        for (start, end) in [(10.0, 20.0), (30.0, 40.0), (50.0, 60.0)] {
            cut(&mut parts, start, end);
        }
        let ids: Vec<u64> = parts.list().iter().map(|cut| cut.id).collect();
        parts.select(ids[1]);
        parts.remove(ids[1]);
        assert_eq!(spans(&parts), [(10.0, 20.0), (50.0, 60.0)]);
        assert_eq!(selected_span(&parts), Some((10.0, 20.0)));
        // Deleting a part that is not selected leaves the selection.
        parts.remove(ids[2]);
        assert_eq!(selected_span(&parts), Some((10.0, 20.0)));
        parts.remove(ids[0]);
        assert_eq!(parts.selected(), None);
        assert_eq!(parts.list(), []);
    }

    #[test]
    fn found_ranges_replace_parts() {
        let mut parts = parts(100.0);
        cut(&mut parts, 10.0, 20.0);
        parts.begin(70.0);
        parts.replace_all(&[(0.4, 41.2), (43.0, 80.6)]);
        assert_eq!(spans(&parts), [(0.4, 41.2), (43.0, 80.6)]);
        assert_eq!(parts.pending(), None);
        assert_eq!(parts.selected(), None);
    }

    /// Oracle: hand-computed complements of the parts within the length.
    #[test]
    fn remove_keeps_what_lies_between() {
        let marked = [(0.0, 10.0), (20.0, 30.0), (30.1, 40.0)];
        assert_eq!(kept_ranges(PartsMode::Keep, &marked, 60.0), marked);
        assert_eq!(
            kept_ranges(PartsMode::Remove, &marked, 60.0),
            [(10.0, 20.0), (40.0, 60.0)]
        );
        assert_eq!(
            kept_ranges(PartsMode::Remove, &[(5.0, 60.0)], 60.0),
            [(0.0, 5.0)]
        );
        assert_eq!(
            kept_ranges(PartsMode::Remove, &[(0.0, 60.0)], 60.0),
            Vec::<(f64, f64)>::new()
        );
        assert_eq!(kept_ranges(PartsMode::Remove, &[], 60.0), [(0.0, 60.0)]);
    }

    #[test]
    fn strip_window_frames_focus_inside_video() {
        assert_eq!(strip_window(600.0, (100.0, 100.0)), (85.0, 115.0));
        assert_eq!(strip_window(600.0, (100.0, 180.0)), (90.0, 190.0));
        assert_eq!(strip_window(600.0, (2.0, 4.0)), (0.0, 30.0));
        assert_eq!(strip_window(600.0, (590.0, 600.0)), (570.0, 600.0));
        assert_eq!(strip_window(20.0, (5.0, 6.0)), (0.0, 20.0));
    }
}
