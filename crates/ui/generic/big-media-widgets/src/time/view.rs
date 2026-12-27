// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! Which stretch of a sound or a video a wide strip shows.

/// How far in a person can look.
pub const MOST_ZOOM: f64 = 1000.0;
/// Pixels before the end of the view at which it moves on with the playhead.
const FOLLOW_MARGIN: f64 = 50.0;

/// The zoom at `place`, from 0 to 100, of a slider that goes up to `most`:
/// each step makes it larger by the same share.
#[must_use]
pub fn zoom_at(place: f64, most: f64) -> f64 {
    most.powf(place / 100.0)
}

/// Where `zoom` is on that slider.
#[must_use]
pub fn place_of_zoom(zoom: f64, most: f64) -> f64 {
    if most > 1.0 {
        zoom.ln() / most.ln() * 100.0
    } else {
        0.0
    }
}

/// The stretch of a sound or a video on screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    /// Length of all of it.
    pub seconds: f64,
    /// 1 shows all of it.
    zoom: f64,
    /// The first second shown.
    start: f64,
}

impl View {
    /// All of what lasts `seconds`.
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

    /// The second at `x` of `width`, within what there is.
    #[must_use]
    pub fn time_at(&self, x: f64, width: f64) -> f64 {
        let time = self.start + x / width * self.shown();
        // No finer than a millisecond, which is what a time field shows.
        ((time * 1000.0).round() / 1000.0).clamp(0.0, self.seconds)
    }

    /// Where the second `time` is, of `width`; outside of it when not shown.
    #[must_use]
    pub fn x_of(&self, time: f64, width: f64) -> f64 {
        (time - self.start) / self.shown() * width
    }

    /// It lasts `seconds` from now on: the same stretch stays, where there is
    /// as much. All of it stays all of it.
    pub fn resize(&mut self, seconds: f64) {
        let shown = self.shown();
        self.seconds = seconds;
        if self.zoom > 1.0 {
            self.zoom = (seconds / shown).clamp(1.0, MOST_ZOOM);
        }
        self.show_from(self.start);
    }

    /// Show from the second `start` on, as far as there is something.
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn the_same_stretch_stays_when_more_comes() {
        let mut view = View::of(100.0);
        view.resize(200.0);
        assert_eq!((view.zoom(), view.shown()), (1.0, 200.0));
        view.zoom_to(10.0, 0.5);
        view.resize(400.0);
        assert_eq!((view.start(), view.end()), (90.0, 110.0));
        view.resize(95.0);
        assert_eq!((view.start(), view.end()), (75.0, 95.0));
        view.resize(10.0);
        assert_eq!(view, View::of(10.0));
    }

    #[test]
    fn a_slider_of_zooms_goes_both_ways() {
        assert_eq!(zoom_at(place_of_zoom(1.0, MOST_ZOOM), MOST_ZOOM), 1.0);
        assert!((zoom_at(100.0, MOST_ZOOM) - MOST_ZOOM).abs() < 1e-6);
        assert_eq!(place_of_zoom(1.0, 1.0), 0.0);
    }
}
