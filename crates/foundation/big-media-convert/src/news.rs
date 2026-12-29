//! The messages of a running job: its progress, the log and each finished file.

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
/// When the first of the marks of a job is set.
const FIRST_MARK: Duration = Duration::from_secs(1);

/// How far a whole job got, and how long the rest takes.
#[derive(Debug)]
pub struct Pace {
    started: Instant,
    entries: Vec<Share>,
    /// The work is in seconds the entries are expected to take.
    is_expected: bool,
    /// Two moments, each at least twice as far into the job as the one before.
    /// The rate is told from the first, so that it follows what changes.
    marks: [Mark; 2],
}

/// The work done at a moment of a job.
#[derive(Debug, Clone, Copy, Default)]
struct Mark {
    elapsed: Duration,
    done: f64,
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
            marks: [Mark::default(); 2],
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
        self.mark(self.elapsed());
    }

    fn mark(&mut self, elapsed: Duration) {
        let [_, last] = self.marks;
        if elapsed >= FIRST_MARK.max(last.elapsed * 2) {
            let done = self.done();
            self.marks = [last, Mark { elapsed, done }];
        }
    }

    fn work(&self) -> f64 {
        self.entries.iter().map(|share| share.work).sum()
    }

    fn done(&self) -> f64 {
        let done = self.entries.iter().map(|share| share.work * share.fraction);
        done.sum()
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
        let work = self.work();
        if work > 0.0 { self.done() / work } else { 0.0 }
    }

    /// How long the rest takes at the rate it has lately, and as expected until
    /// there is one.
    #[must_use]
    pub fn left(&self) -> Option<Duration> {
        self.left_after(self.elapsed())
    }

    fn left_after(&self, elapsed: Duration) -> Option<Duration> {
        let done = self.done();
        let rest = (self.work() - done).max(0.0);
        if elapsed < LEAST_TIME || self.fraction() < LEAST_DONE {
            let rest = Duration::try_from_secs_f64(rest).ok();
            return rest.filter(|_| self.is_expected);
        }
        // An entry left out since then takes what was done of it along.
        let since = Some(self.marks[0]).filter(|mark| mark.done < done);
        let since = since.unwrap_or_default();
        let took = elapsed.saturating_sub(since.elapsed);
        Duration::try_from_secs_f64(took.as_secs_f64() * rest / (done - since.done)).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_left_follows_past_speed() {
        let left = |seconds, fraction| {
            let mut pace = Pace::new([60.0]);
            pace.reached(0, fraction);
            pace.left_after(Duration::from_secs(seconds))
        };
        assert_eq!(left(30, 0.75), Some(Duration::from_secs(10)));
        assert_eq!(left(30, 1.0), Some(Duration::ZERO));
        assert_eq!(left(1, 0.5), None);
        assert_eq!(left(30, 0.0), None);
    }

    #[test]
    fn job_that_speeds_up_ends_sooner() {
        let mut pace = Pace::new([100.0]);
        for (second, percent) in [(4, 1), (8, 2), (16, 34), (20, 50)] {
            pace.entries[0].fraction = f64::from(percent) / 100.0;
            pace.mark(Duration::from_secs(second));
        }
        // Four in a second since the eighth, of which half is left.
        let left = pace.left_after(Duration::from_secs(20)).unwrap();
        assert!(left.abs_diff(Duration::from_millis(12_500)) < Duration::from_millis(1));
        pace.leave_out(0);
        assert_eq!(pace.left_after(Duration::from_secs(20)), None);
    }

    #[test]
    fn longer_entry_counts_for_more() {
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
