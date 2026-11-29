//! The parts of the video marked in edit mode, which one the start and end
//! fields edit, and what the marked parts mean when the video is saved.
//! No GTK: [`CutList`] keeps the parts sorted and merged, this adds the
//! selection and the I/O marking around it.

use big_player_ui::cut_list::{Cut, CutList, MIN_CUT_MILLISECONDS};

/// The shortest part, in seconds. A part marked up to its neighbor stops
/// this short of it, as touching parts merge into one.
const MIN_PART: f64 = MIN_CUT_MILLISECONDS / 1000.0;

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
#[derive(Debug, Default)]
pub(super) struct Parts {
    cuts: CutList,
    duration: f64,
    selected: Option<u64>,
}

impl Parts {
    /// The video's length in seconds; marks stay inside it.
    pub(super) fn set_duration(&mut self, duration: f64) {
        self.duration = duration.max(0.0);
        self.cuts.set_duration(self.duration);
    }

    pub(super) fn duration(&self) -> f64 {
        self.duration
    }

    pub(super) fn list(&self) -> &[Cut] {
        self.cuts.cuts()
    }

    /// The marked parts as `(start, end)`, sorted and disjoint.
    pub(super) fn ranges(&self) -> Vec<(f64, f64)> {
        self.cuts.ranges()
    }

    pub(super) fn selected(&self) -> Option<Cut> {
        let id = self.selected?;
        self.list().iter().copied().find(|cut| cut.id == id)
    }

    /// The selected part's place, from 1, and how many parts there are.
    pub(super) fn selected_place(&self) -> Option<(usize, usize)> {
        let id = self.selected?;
        let index = self.list().iter().position(|cut| cut.id == id)?;
        Some((index + 1, self.list().len()))
    }

    pub(super) fn select(&mut self, id: u64) {
        if self.list().iter().any(|cut| cut.id == id) {
            self.selected = Some(id);
        }
    }

    pub(super) fn clear(&mut self) {
        self.cuts.clear();
        self.selected = None;
    }

    /// I: move the selected part's start to `time`, or start a part there
    /// that runs up to the next part or to the end of the video.
    pub(super) fn mark_start(&mut self, time: f64) {
        let time = self.clamp(time);
        if let Some(part) = self.selected()
            && time < part.end - MIN_PART
        {
            self.set_times(part.id, time, part.end);
        } else if let Some(part) = self.part_at(time) {
            self.set_times(part.id, time, part.end);
        } else {
            let end = self
                .list()
                .iter()
                .map(|cut| cut.start)
                .find(|start| *start > time)
                .map_or(self.duration, |start| start - MIN_PART);
            self.add(time, end);
        }
    }

    /// O: move the selected part's end to `time`, or end a part there that
    /// starts just after the previous part or at the start of the video.
    pub(super) fn mark_end(&mut self, time: f64) {
        let time = self.clamp(time);
        if let Some(part) = self.selected()
            && time > part.start + MIN_PART
        {
            self.set_times(part.id, part.start, time);
        } else if let Some(part) = self
            .list()
            .iter()
            .copied()
            .find(|cut| cut.start < time && time <= cut.end)
        {
            self.set_times(part.id, part.start, time);
        } else {
            let start = self
                .list()
                .iter()
                .rev()
                .map(|cut| cut.end)
                .find(|end| *end < time)
                .map_or(0.0, |end| end + MIN_PART);
            self.add(start, time);
        }
    }

    /// "Mark another part": a new part from `time` up to the next part or to
    /// the end of the video, or the part already there.
    pub(super) fn add_at(&mut self, time: f64) {
        self.selected = None;
        self.mark_start(time);
    }

    /// Move one edge of part `id` to `time`, short of the other edge.
    pub(super) fn move_edge(&mut self, id: u64, edge: Edge, time: f64) {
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

    /// Unmark the selected part; its neighbor before, else after, is
    /// selected next.
    pub(super) fn remove_selected(&mut self) {
        let Some(id) = self.selected else {
            return;
        };
        let index = self.list().iter().position(|cut| cut.id == id);
        self.cuts.delete(id);
        self.selected = index
            .and_then(|index| self.list().get(index.saturating_sub(1)))
            .map(|cut| cut.id);
    }

    fn part_at(&self, time: f64) -> Option<Cut> {
        self.list()
            .iter()
            .copied()
            .find(|cut| cut.start <= time && time < cut.end)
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
pub(super) fn kept_ranges(mode: PartsMode, parts: &[(f64, f64)], duration: f64) -> Vec<(f64, f64)> {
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

    #[test]
    fn first_marks_open_to_ends() {
        let mut start_first = parts(100.0);
        start_first.mark_start(10.0);
        assert_eq!(spans(&start_first), [(10.0, 100.0)]);
        start_first.mark_end(25.0);
        assert_eq!(spans(&start_first), [(10.0, 25.0)]);
        assert_eq!(selected_span(&start_first), Some((10.0, 25.0)));

        let mut end_first = parts(100.0);
        end_first.mark_end(40.0);
        assert_eq!(spans(&end_first), [(0.0, 40.0)]);
        end_first.mark_start(12.5);
        assert_eq!(spans(&end_first), [(12.5, 40.0)]);
    }

    #[test]
    fn start_past_end_adds_part() {
        let mut parts = parts(100.0);
        parts.mark_start(10.0);
        parts.mark_end(20.0);
        parts.mark_start(50.0);
        assert_eq!(spans(&parts), [(10.0, 20.0), (50.0, 100.0)]);
        assert_eq!(parts.selected_place(), Some((2, 2)));
        parts.mark_end(60.0);
        assert_eq!(spans(&parts), [(10.0, 20.0), (50.0, 60.0)]);
    }

    /// An end before the selected part's start ends a new part instead of
    /// stretching the selected one over the video.
    #[test]
    fn end_before_start_adds_part() {
        let mut parts = parts(30.0);
        parts.mark_start(15.0);
        parts.mark_end(25.0);
        parts.mark_end(5.0);
        assert_eq!(spans(&parts), [(0.0, 5.0), (15.0, 25.0)]);
        assert_eq!(selected_span(&parts), Some((0.0, 5.0)));
    }

    /// A new part reaches only to its neighbor: it never swallows one.
    #[test]
    fn new_part_stops_at_neighbor() {
        let mut parts = parts(100.0);
        parts.mark_start(50.0);
        parts.mark_end(60.0);
        parts.add_at(10.0);
        assert_eq!(spans(&parts), [(10.0, 49.9), (50.0, 60.0)]);
        assert_eq!(selected_span(&parts), Some((10.0, 49.9)));
        parts.mark_end(20.0);
        assert_eq!(spans(&parts), [(10.0, 20.0), (50.0, 60.0)]);

        let mut ends = self::parts(100.0);
        ends.mark_start(10.0);
        ends.mark_end(20.0);
        ends.add_at(70.0);
        ends.mark_end(80.0);
        ends.selected = None;
        ends.mark_end(40.0);
        assert_eq!(spans(&ends), [(10.0, 20.0), (20.1, 40.0), (70.0, 80.0)]);
    }

    #[test]
    fn mark_inside_part_moves_its_edge() {
        let mut parts = parts(100.0);
        parts.mark_start(10.0);
        parts.mark_end(30.0);
        parts.add_at(60.0);
        parts.mark_end(80.0);
        parts.selected = None;
        parts.mark_start(15.0);
        assert_eq!(spans(&parts), [(15.0, 30.0), (60.0, 80.0)]);
        assert_eq!(selected_span(&parts), Some((15.0, 30.0)));
        parts.selected = None;
        parts.mark_end(70.0);
        assert_eq!(spans(&parts), [(15.0, 30.0), (60.0, 70.0)]);
    }

    #[test]
    fn extending_merges_and_keeps_selection() {
        let mut parts = parts(100.0);
        parts.mark_start(10.0);
        parts.mark_end(20.0);
        parts.add_at(30.0);
        parts.mark_end(40.0);
        parts.mark_start(15.0);
        assert_eq!(spans(&parts), [(10.0, 40.0)]);
        assert_eq!(selected_span(&parts), Some((10.0, 40.0)));
    }

    #[test]
    fn marks_clamp_and_refuse_slivers() {
        let mut parts = parts(50.0);
        parts.mark_start(-4.0);
        parts.mark_end(80.0);
        assert_eq!(spans(&parts), [(0.0, 50.0)]);
        let mut at_end = self::parts(50.0);
        at_end.mark_start(50.0);
        assert_eq!(spans(&at_end), Vec::<(f64, f64)>::new());
        at_end.mark_end(0.05);
        assert_eq!(spans(&at_end), Vec::<(f64, f64)>::new());
        at_end.mark_end(0.1);
        assert_eq!(spans(&at_end), [(0.0, 0.1)]);
    }

    #[test]
    fn edges_stop_short_of_each_other() {
        let mut parts = parts(100.0);
        parts.mark_start(10.0);
        parts.mark_end(20.0);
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
    fn unmark_selects_neighbor() {
        let mut parts = parts(100.0);
        for (start, end) in [(10.0, 20.0), (30.0, 40.0), (50.0, 60.0)] {
            parts.add_at(start);
            parts.mark_end(end);
        }
        parts.select(parts.list()[1].id);
        parts.remove_selected();
        assert_eq!(spans(&parts), [(10.0, 20.0), (50.0, 60.0)]);
        assert_eq!(selected_span(&parts), Some((10.0, 20.0)));
        parts.remove_selected();
        assert_eq!(selected_span(&parts), Some((50.0, 60.0)));
        parts.remove_selected();
        assert_eq!(parts.selected(), None);
        assert_eq!(parts.list(), []);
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
