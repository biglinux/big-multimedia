//! How a pointer marks parts on the waveform of a sound.

use big_media_convert::Cut;
use big_media_widgets::time::view::View;

/// Pixels around an edge that take hold of it.
const EDGE_REACH: f64 = 5.0;
/// Pixels from where the sound begins or ends that mean its very end.
const END_REACH: f64 = 6.0;
/// Seconds the shortest part made with the pointer has.
const LEAST_SECONDS: f64 = 0.1;
/// Seconds between a part and the one it is pushed against.
const GAP: f64 = 0.01;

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
            let time = view.start() + x / width * view.shown();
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

/// The second meant at `x` of `width`: the sound's own beginning or end just
/// beside it, which no pixel stands for.
#[must_use]
pub fn second_at(x: f64, width: f64, view: &View) -> f64 {
    if x <= view.x_of(0.0, width) + END_REACH {
        0.0
    } else if x >= view.x_of(view.seconds, width) - END_REACH {
        view.seconds
    } else {
        view.time_at(x, width)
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

    /// 0.17 s a pixel, as a video of 170 s in a usual window.
    #[test]
    fn a_click_beside_an_end_means_it() {
        let view = View::of(170.0);
        assert_eq!(second_at(995.0, 1000.0, &view), 170.0);
        assert_eq!(second_at(2.0, 1000.0, &view), 0.0);
        assert_eq!(second_at(500.0, 1000.0, &view), 85.0);
        let mut near = view;
        near.zoom_to(10.0, 0.5);
        assert_eq!(second_at(0.0, 1000.0, &near), near.start());
        assert_eq!(second_at(1000.0, 1000.0, &near), near.end());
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
