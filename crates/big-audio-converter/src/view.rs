//! What a waveform shows of a sound, and how a pointer marks parts on it.

use big_media_convert::Cut;

/// How far in a person can look.
pub const MOST_ZOOM: f64 = 1000.0;
/// Pixels around an edge that take hold of it.
const EDGE_REACH: f64 = 5.0;
/// Seconds the shortest part made with the pointer has.
const LEAST_SECONDS: f64 = 0.1;
/// Seconds between a part and the one it is pushed against.
const GAP: f64 = 0.01;
/// Pixels before the end of the view at which it moves on with the playhead.
const FOLLOW_MARGIN: f64 = 50.0;

/// The stretch of a sound on screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    /// Length of the sound.
    pub seconds: f64,
    /// 1 shows all of it.
    zoom: f64,
    /// The first second shown.
    start: f64,
}

impl View {
    /// All of a sound of `seconds`.
    #[must_use]
    pub fn of(seconds: f64) -> Self {
        Self {
            seconds,
            zoom: 1.0,
            start: 0.0,
        }
    }

    /// From 1 to [`MOST_ZOOM`].
    #[must_use]
    pub fn zoom(&self) -> f64 {
        self.zoom
    }

    /// The first second shown.
    #[must_use]
    pub fn start(&self) -> f64 {
        self.start
    }

    /// Seconds shown.
    #[must_use]
    pub fn shown(&self) -> f64 {
        self.seconds / self.zoom
    }

    /// The last second shown.
    #[must_use]
    pub fn end(&self) -> f64 {
        self.start + self.shown()
    }

    /// The second at `x` of `width`, within the sound.
    #[must_use]
    pub fn time_at(&self, x: f64, width: f64) -> f64 {
        let time = self.start + x / width * self.shown();
        // No finer than a millisecond, which is what the editor shows.
        ((time * 1000.0).round() / 1000.0).clamp(0.0, self.seconds)
    }

    /// Where the second `time` is, of `width`; outside of it when not shown.
    #[must_use]
    pub fn x_of(&self, time: f64, width: f64) -> f64 {
        (time - self.start) / self.shown() * width
    }

    /// Show from the second `start` on, as far as there is sound.
    pub fn show_from(&mut self, start: f64) {
        self.start = start.clamp(0.0, (self.seconds - self.shown()).max(0.0));
    }

    /// Zoom, keeping what is at the fraction `anchor` of the width in place.
    pub fn zoom_to(&mut self, zoom: f64, anchor: f64) {
        let time = self.start + anchor * self.shown();
        self.zoom = zoom.clamp(1.0, MOST_ZOOM);
        self.show_from(time - anchor * self.shown());
    }

    /// The fraction of the width where `time` is, or the middle when it is not
    /// shown.
    #[must_use]
    pub fn anchor_of(&self, time: f64) -> f64 {
        let fraction = self.x_of(time, 1.0);
        if (0.0..=1.0).contains(&fraction) {
            fraction
        } else {
            0.5
        }
    }

    /// Move so that the playhead at `time` shows, on `width` pixels.
    pub fn follow(&mut self, time: f64, width: f64, is_playing: bool) {
        if self.zoom <= 1.0 {
            return;
        }
        let x = self.x_of(time, width);
        let place = if is_playing && x > width - FOLLOW_MARGIN && self.end() < self.seconds {
            0.3
        } else if !(0.0..=width).contains(&x) {
            0.5
        } else {
            return;
        };
        self.show_from(time - self.shown() * place);
    }
}

/// What the pointer is on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Place {
    /// The start of the part with this index.
    Start(usize),
    /// Its end.
    Stop(usize),
    /// Between them.
    Inside(usize),
    /// No part.
    Free,
}

impl Place {
    /// What is at `x` of `width` when `view` shows `cuts`.
    #[must_use]
    pub fn at(x: f64, width: f64, view: &View, cuts: &[Cut]) -> Self {
        let edge = cuts.iter().enumerate().find_map(|(index, cut)| {
            let is_at = |time| (view.x_of(time, width) - x).abs() <= EDGE_REACH;
            // Of a part too narrow for both, the nearer edge.
            let (start, stop) = (view.x_of(cut.start, width), view.x_of(cut.stop, width));
            match (is_at(cut.start), is_at(cut.stop)) {
                (true, true) if (x - start).abs() > (x - stop).abs() => Some(Self::Stop(index)),
                (true, _) => Some(Self::Start(index)),
                (false, true) => Some(Self::Stop(index)),
                (false, false) => None,
            }
        });
        edge.unwrap_or_else(|| {
            let time = view.start + x / width * view.shown();
            cuts.iter()
                .position(|cut| (cut.start..=cut.stop).contains(&time))
                .map_or(Self::Free, Self::Inside)
        })
    }

    /// The part it is on.
    #[must_use]
    pub fn part(self) -> Option<usize> {
        match self {
            Self::Start(index) | Self::Stop(index) | Self::Inside(index) => Some(index),
            Self::Free => None,
        }
    }
}

/// The part between two clicks, at the seconds `one` and `other` in either
/// order; none where they are too near for both to be meant.
#[must_use]
pub fn between_clicks(one: f64, other: f64, width: f64, view: &View) -> Option<Cut> {
    let cut = Cut {
        start: one.min(other),
        stop: one.max(other),
    };
    let seconds = cut.stop - cut.start;
    let pixels = seconds / view.shown() * width;
    (seconds >= LEAST_SECONDS && pixels > EDGE_REACH).then_some(cut)
}

/// A change to the marked parts that goes on while the button is held.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Marking {
    place: Place,
    index: usize,
    /// The part before it, or an empty one where a new one begins.
    before: Cut,
    /// The second pressed on.
    pressed: f64,
}

impl Marking {
    /// Begin at `place`, pressed at the second `pressed`: a new part is added
    /// to `cuts` where there is none.
    #[must_use]
    pub fn begin(place: Place, pressed: f64, cuts: &mut Vec<Cut>) -> Self {
        let index = place.part().unwrap_or_else(|| {
            cuts.push(Cut {
                start: pressed,
                stop: pressed,
            });
            cuts.len() - 1
        });
        Self {
            place,
            index,
            before: cuts[index],
            pressed,
        }
    }

    /// Bring the part to the pointer, now at the second `time` of a sound of
    /// `seconds`. Gives the second to look at.
    pub fn drag(&self, time: f64, seconds: f64, cuts: &mut [Cut]) -> f64 {
        let Cut { start, stop } = self.before;
        let changed = match self.place {
            Place::Start(_) => Cut {
                start: time.min(stop - LEAST_SECONDS).max(0.0),
                stop,
            },
            Place::Stop(_) => Cut {
                start,
                stop: time.max(start + LEAST_SECONDS).min(seconds),
            },
            Place::Inside(_) => self.moved(start + time - self.pressed, seconds, cuts),
            Place::Free => Cut {
                start: time.min(self.pressed),
                stop: time.max(self.pressed),
            },
        };
        cuts[self.index] = changed;
        match self.place {
            Place::Stop(_) => changed.stop,
            Place::Free => time,
            Place::Start(_) | Place::Inside(_) => changed.start,
        }
    }

    /// The whole part from `start` on, beside those it would cover.
    fn moved(&self, start: f64, seconds: f64, cuts: &[Cut]) -> Cut {
        let length = self.before.stop - self.before.start;
        let within = |start: f64| start.min(seconds - length).max(0.0);
        let mut start = within(start);
        for (index, other) in cuts.iter().enumerate() {
            if index != self.index && start < other.stop && start + length > other.start {
                start = if start + length / 2.0 >= f64::midpoint(other.start, other.stop) {
                    other.stop + GAP
                } else {
                    other.start - GAP - length
                };
            }
        }
        let start = within(start);
        Cut {
            start,
            stop: start + length,
        }
    }

    /// End: a new part too short to be meant goes.
    pub fn end(self, cuts: &mut Vec<Cut>) {
        let cut = cuts[self.index];
        if self.place == Place::Free && cut.stop - cut.start < LEAST_SECONDS {
            cuts.remove(self.index);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(start: f64, stop: f64) -> Cut {
        Cut { start, stop }
    }

    #[test]
    fn zooming_keeps_what_is_under_the_pointer() {
        let mut view = View::of(100.0);
        view.zoom_to(4.0, 0.5);
        assert_eq!((view.start(), view.end()), (37.5, 62.5));
        assert_eq!(view.time_at(500.0, 1000.0), 50.0);
        view.zoom_to(0.1, 0.0);
        assert_eq!(view, View::of(100.0));
        view.zoom_to(5000.0, 1.0);
        assert_eq!(view.zoom(), MOST_ZOOM);
        assert!((view.end() - 100.0).abs() < 1e-9);
    }

    #[test]
    fn the_view_goes_with_the_playhead() {
        let mut view = View::of(100.0);
        view.zoom_to(10.0, 0.0);
        view.follow(9.0, 1000.0, true);
        assert_eq!(view.start(), 0.0);
        view.follow(9.6, 1000.0, true);
        assert!((view.start() - 6.6).abs() < 1e-9);
        view.follow(50.0, 1000.0, false);
        assert_eq!(view.start(), 45.0);
        view.follow(99.9, 1000.0, true);
        assert_eq!(view.start(), 90.0);
    }

    #[test]
    fn a_drag_on_nothing_marks_a_part_either_way() {
        let mut cuts = Vec::new();
        let marking = Marking::begin(Place::Free, 5.0, &mut cuts);
        assert_eq!(marking.drag(3.0, 10.0, &mut cuts), 3.0);
        assert_eq!(cuts, [cut(3.0, 5.0)]);
        marking.drag(5.05, 10.0, &mut cuts);
        marking.end(&mut cuts);
        assert!(cuts.is_empty());
    }

    #[test]
    fn two_clicks_mark_a_part_either_way_but_a_double_click_none() {
        let view = View::of(100.0);
        assert_eq!(between_clicks(7.0, 2.0, 1000.0, &view), Some(cut(2.0, 7.0)));
        assert_eq!(between_clicks(2.0, 2.4, 1000.0, &view), None);
        assert_eq!(between_clicks(0.0, 0.05, 1000.0, &View::of(1.0)), None);
    }

    #[test]
    fn an_edge_stops_before_the_other() {
        let mut cuts = vec![cut(2.0, 4.0)];
        let view = View::of(10.0);
        assert_eq!(Place::at(204.0, 1000.0, &view, &cuts), Place::Start(0));
        assert_eq!(Place::at(300.0, 1000.0, &view, &cuts), Place::Inside(0));
        assert_eq!(Place::at(500.0, 1000.0, &view, &cuts), Place::Free);
        let marking = Marking::begin(Place::Start(0), 2.0, &mut cuts);
        marking.drag(9.0, 10.0, &mut cuts);
        assert_eq!(cuts, [cut(3.9, 4.0)]);
    }

    #[test]
    fn a_moved_part_is_pushed_beside_another() {
        let mut cuts = vec![cut(0.0, 2.0), cut(5.0, 6.0)];
        let marking = Marking::begin(Place::Inside(0), 1.0, &mut cuts);
        marking.drag(4.5, 10.0, &mut cuts);
        assert_eq!(cuts[0], cut(2.99, 4.99));
        marking.drag(100.0, 10.0, &mut cuts);
        assert_eq!(cuts[0], cut(8.0, 10.0));
        assert_eq!(cuts[1], cut(5.0, 6.0));
    }
}
