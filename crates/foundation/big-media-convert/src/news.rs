//! What a job tells while it runs.

use std::ops::Range;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::error::Error;

/// What a running job tells of the entry at a place of its queue. `Made` is
/// what a converted one gives.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum News<Made> {
    /// It got further.
    Progress(Progress),
    /// For whoever looks for the cause of a problem.
    Log {
        /// The first one for a joined job.
        entry: usize,
        /// A command as a terminal takes it, after `$ `, or what it printed.
        line: String,
    },
    /// Its file has its name, or there will be none. What became of its
    /// original may come only with the end of the job.
    Finished(usize, Result<Made, Error>),
}

/// How far one entry got.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    /// Its place in the queue; the first one for a joined job.
    pub entry: usize,
    /// From 0 to 1.
    pub fraction: f64,
    /// Pictures encoded in each second, where pictures are.
    pub frames_per_second: Option<f64>,
}

/// What the work on one entry tells.
pub(crate) enum Step<'a> {
    Reached {
        fraction: f64,
        frames_per_second: Option<f64>,
    },
    /// The line of a [`News::Log`].
    Said(&'a str),
}

impl Step<'_> {
    pub(crate) fn at(fraction: f64) -> Self {
        Self::Reached {
            fraction,
            frames_per_second: None,
        }
    }

    /// The same step of a longer work, of which this one is the part `span`.
    pub(crate) fn within(self, span: &Range<f64>) -> Self {
        match self {
            Self::Reached {
                fraction,
                frames_per_second,
            } => Self::Reached {
                fraction: span.start + fraction * (span.end - span.start),
                frames_per_second,
            },
            Self::Said(line) => Self::Said(line),
        }
    }

    pub(crate) fn news<Made>(self, entry: usize) -> News<Made> {
        match self {
            Self::Reached {
                fraction,
                frames_per_second,
            } => News::Progress(Progress {
                entry,
                fraction,
                frames_per_second,
            }),
            Self::Said(line) => News::Log {
                entry,
                line: line.to_owned(),
            },
        }
    }
}

/// Time over which a rate is worth telling: the first frames come late.
const LEAST_TIME: Duration = Duration::from_secs(2);
/// Part of the work from which a rate is worth telling.
const LEAST_DONE: f64 = 0.01;

/// How far a whole job got, and how long the rest takes.
#[derive(Debug)]
pub struct Pace {
    started: Instant,
    entries: Vec<Share>,
    /// The work is in seconds the entries are expected to take.
    is_expected: bool,
}

#[derive(Debug)]
struct Share {
    work: f64,
    fraction: f64,
}

impl Pace {
    /// A job that begins now. `work` is how much each entry takes, in any unit
    /// they share, and counts as 1 at least.
    #[must_use]
    pub fn new(work: impl IntoIterator<Item = f64>) -> Self {
        let share = |work: f64| Share {
            work: work.max(1.0),
            fraction: 0.0,
        };
        Self {
            started: Instant::now(),
            entries: work.into_iter().map(share).collect(),
            is_expected: false,
        }
    }

    /// A job that begins now and whose entries are expected to take `seconds`
    /// each, so that the rest can be told from its start.
    #[must_use]
    pub fn expecting(seconds: impl IntoIterator<Item = f64>) -> Self {
        Self {
            is_expected: true,
            ..Self::new(seconds)
        }
    }

    /// How many entries the job has, those left out too.
    #[must_use]
    pub fn entries(&self) -> usize {
        self.entries.len()
    }

    /// How long the job runs.
    #[must_use]
    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// The entry at `entry` got to `fraction`. One that failed is at 1.
    pub fn reached(&mut self, entry: usize, fraction: f64) {
        if let Some(share) = self.entries.get_mut(entry) {
            share.fraction = fraction;
        }
    }

    /// The entry at `entry` is left out: it takes no more time.
    pub fn leave_out(&mut self, entry: usize) {
        if let Some(share) = self.entries.get_mut(entry) {
            share.work = 0.0;
        }
    }

    /// The part done, from 0 to 1.
    #[must_use]
    pub fn fraction(&self) -> f64 {
        let all: f64 = self.entries.iter().map(|share| share.work).sum();
        let done = self.entries.iter().map(|share| share.work * share.fraction);
        if all > 0.0 {
            done.sum::<f64>() / all
        } else {
            0.0
        }
    }

    /// How long the rest takes at the rate so far, and as expected until there
    /// is one.
    #[must_use]
    pub fn left(&self) -> Option<Duration> {
        let rest = |share: &Share| share.work * (1.0 - share.fraction);
        left(self.elapsed(), self.fraction()).or_else(|| {
            let seconds = self.entries.iter().map(rest).sum();
            self.is_expected
                .then(|| Duration::try_from_secs_f64(seconds).ok())?
        })
    }
}

fn left(elapsed: Duration, done: f64) -> Option<Duration> {
    (elapsed >= LEAST_TIME && done >= LEAST_DONE)
        .then(|| elapsed.mul_f64((1.0 - done).max(0.0) / done))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rest_takes_as_long_as_it_did() {
        assert_eq!(
            left(Duration::from_secs(30), 0.75),
            Some(Duration::from_secs(10))
        );
        assert_eq!(left(Duration::from_secs(30), 1.0), Some(Duration::ZERO));
        assert_eq!(left(Duration::from_secs(1), 0.5), None);
        assert_eq!(left(Duration::from_secs(30), 0.0), None);
    }

    #[test]
    fn a_longer_entry_counts_for_more() {
        let mut pace = Pace::new([30.0, 10.0]);
        pace.reached(0, 0.5);
        pace.reached(1, 1.0);
        pace.reached(2, 1.0);
        assert!((pace.fraction() - 0.625).abs() < 1e-9);
        assert_eq!(Pace::new([0.0]).fraction().to_bits(), 0.0_f64.to_bits());
    }

    #[test]
    fn expected_time_told_from_start() {
        let mut pace = Pace::expecting([30.0, 90.0]);
        pace.reached(0, 0.5);
        assert_eq!(pace.left(), Some(Duration::from_secs(105)));
        pace.leave_out(1);
        assert_eq!(pace.left(), Some(Duration::from_secs(15)));
        assert_eq!(Pace::new([30.0]).left(), None);
    }
}
