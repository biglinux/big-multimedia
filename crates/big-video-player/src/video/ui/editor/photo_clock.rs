//! How long the photo in the picture has been there. mpv holds it until told
//! otherwise and has no time for it.

use std::time::Instant;

#[derive(Clone, Copy, Debug)]
pub(super) struct PhotoClock {
    /// The second it was at when it last stopped, or was sent there.
    at: f64,
    /// When it went on from there; `None` while it is paused.
    since: Option<Instant>,
}

impl PhotoClock {
    pub(super) fn at(second: f64, is_running: bool) -> Self {
        Self {
            at: second,
            since: is_running.then(Instant::now),
        }
    }

    pub(super) fn second(&self) -> f64 {
        self.at
            + self
                .since
                .map_or(0.0, |since| since.elapsed().as_secs_f64())
    }

    pub(super) fn run(&mut self, is_running: bool) {
        if self.since.is_some() != is_running {
            *self = Self::at(self.second(), is_running);
        }
    }
}
