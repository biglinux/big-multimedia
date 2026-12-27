//! A conversion that runs apart from the window.

use std::collections::BTreeSet;

use big_media_convert::{ConvertedVideo, News, Pace, Running};

use crate::band::Work;

/// A conversion that runs, and where it is. Dropping it stops it.
pub struct Batch<Made> {
    pace: Pace,
    /// How many files it makes something of.
    files: usize,
    finished: usize,
    skipped: BTreeSet<usize>,
    is_cancelling: bool,
    running: Running<Made>,
}

impl<Made: Send + 'static> Batch<Made> {
    /// Follow `running`, whose files last these `seconds`; 0 when unknown.
    pub fn new(running: Running<Made>, seconds: &[f64]) -> Self {
        Self {
            pace: Pace::new(seconds.iter().map(|seconds| seconds.max(1.0))),
            files: seconds.len(),
            finished: 0,
            skipped: BTreeSet::new(),
            is_cancelling: false,
            running,
        }
    }

    /// What is new since the last time.
    pub fn take_news(&mut self) -> Vec<News<Made>> {
        let fresh = self.running.take_news();
        for news in &fresh {
            match news {
                News::Progress(progress) => self.pace.reached(progress.entry, progress.fraction),
                News::Log { .. } => {}
                News::Finished(entry, _) => {
                    self.pace.reached(*entry, 1.0);
                    self.finished += usize::from(!self.skipped.contains(entry));
                }
            }
        }
        fresh
    }

    /// Where all of it is.
    #[must_use]
    pub fn work(&self) -> Work {
        Work {
            current: (self.finished + 1).min(self.files),
            total: self.files,
            fraction: self.pace.fraction(),
            left: self.pace.left(),
            is_cancelling: self.is_cancelling,
        }
    }

    /// Stop it; it still tells when it is over.
    pub fn cancel(&mut self) {
        self.is_cancelling = true;
        self.running.cancel();
    }
}

impl Batch<ConvertedVideo> {
    /// Leave out the video at `place`, also when it is being converted.
    pub fn skip(&mut self, place: usize) {
        if self.skipped.insert(place) {
            self.files -= 1;
            self.pace.leave_out(place);
            self.running.skip(place);
        }
    }
}
