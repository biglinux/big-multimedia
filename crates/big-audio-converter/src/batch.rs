//! A conversion on its own thread.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use big_media_convert::{Cancel, Job, Originals, Outcome, Progress, run};
use big_media_runtime::media::playlist::trash_file;

use crate::queue::QueueEntry;

/// What a running conversion tells the main loop.
pub enum News {
    /// [`Batch::progress`] has something new.
    Progress,
    /// It is over, with what became of each entry.
    Finished(Vec<Outcome>),
}

/// A conversion that runs. Dropping it stops it.
pub struct Batch {
    /// The entries it converts, in the order of the job.
    pub entries: Vec<QueueEntry>,
    /// How far each one got, from 0 to 1.
    fractions: Vec<f64>,
    is_joined: bool,
    cancel: Arc<Cancel>,
    fresh: Arc<Mutex<Vec<Progress>>>,
}

impl Batch {
    /// Start converting `entries` as `job` says; `tell` runs on other threads.
    pub fn start(
        entries: Vec<QueueEntry>,
        job: Job,
        tell: impl Fn(News) + Send + Sync + 'static,
    ) -> Self {
        let batch = Self {
            fractions: vec![0.0; entries.len()],
            is_joined: job.join && entries.len() > 1,
            entries,
            cancel: Arc::default(),
            fresh: Arc::default(),
        };
        let cancel = Arc::clone(&batch.cancel);
        let fresh = Arc::clone(&batch.fresh);
        std::thread::spawn(move || {
            let report = |progress| {
                let mut fresh = fresh.lock().unwrap_or_else(PoisonError::into_inner);
                fresh.push(progress);
                // The main loop takes all there is each time it is told.
                let is_first = fresh.len() == 1;
                drop(fresh);
                if is_first {
                    tell(News::Progress);
                }
            };
            let outcomes = run(&job, &cancel, &report, &|path| {
                remove(path, job.originals == Originals::Delete)
            });
            tell(News::Finished(outcomes));
        });
        batch
    }

    /// Take what is new since the last time: each entry and how far it got.
    pub fn progress(&mut self) -> Vec<(QueueEntry, f64)> {
        let fresh = std::mem::take(&mut *self.fresh.lock().unwrap_or_else(PoisonError::into_inner));
        let mut changed = Vec::with_capacity(fresh.len());
        for Progress { entry, fraction } in fresh {
            if let (Some(known), Some(shown)) =
                (self.fractions.get_mut(entry), self.entries.get(entry))
            {
                *known = fraction;
                changed.push((shown.clone(), fraction));
            }
        }
        changed
    }

    /// How far all of it got, from 0 to 1.
    #[must_use]
    pub fn fraction(&self) -> f64 {
        if self.is_joined {
            // One file: its progress is told of the first entry alone.
            return self.fractions.first().copied().unwrap_or(0.0);
        }
        self.fractions.iter().sum::<f64>() / self.fractions.len().max(1) as f64
    }

    /// Stop it; it still tells when it is over.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }
}

impl Drop for Batch {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Move the file at `path` to the Trash, or delete it for good. Blocks.
pub fn remove(path: &Path, permanently: bool) -> std::io::Result<()> {
    if permanently {
        std::fs::remove_file(path)
    } else {
        trash_file(path).map_err(std::io::Error::other)
    }
}
