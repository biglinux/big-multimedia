//! A conversion that runs apart from the window.

use std::path::Path;

use big_converter_ui::Work;
use big_media_convert::{Call, Converted, Job, News, Pace, Running};
use big_media_runtime::media::playlist::trash_file;

use crate::queue::QueueEntry;

/// A conversion that runs. Dropping it stops it.
pub struct Batch {
    /// The entries it converts, in the order of the job.
    pub entries: Vec<QueueEntry>,
    pace: Pace,
    /// How many files it makes: one for all entries when it joins them.
    files: usize,
    finished: usize,
    is_cancelling: bool,
    running: Running<Converted>,
}

impl Batch {
    /// Start converting `entries` as `job` says; `call` runs on another thread.
    pub fn start(
        entries: Vec<QueueEntry>,
        job: Job,
        call: impl Fn(Call<Converted>) + Send + 'static,
    ) -> Self {
        // One file: its progress is told of the first entry alone.
        let files = if job.join { 1 } else { entries.len() };
        let seconds = |entry: &QueueEntry| entry.state().seconds.max(1.0);
        Self {
            pace: Pace::new(entries.iter().take(files).map(seconds)),
            files,
            finished: 0,
            is_cancelling: false,
            entries,
            running: Running::sound(job, call),
        }
    }

    /// Show what is new since the last time in the entries it is about.
    pub fn show_news(&mut self) {
        for news in self.running.take_news() {
            match news {
                News::Progress(progress) => {
                    self.pace.reached(progress.entry, progress.fraction);
                    if let Some(entry) = self.entries.get(progress.entry) {
                        entry.update(|state| state.progress = Some(progress.fraction));
                    }
                }
                News::Log { entry, line } => {
                    if let Some(entry) = self.entries.get(entry) {
                        entry.state().log.push(&line);
                    }
                }
                News::Finished(entry, outcome) => {
                    self.pace.reached(entry, 1.0);
                    self.finished += 1;
                    if let Some(entry) = self.entries.get(entry) {
                        entry.update(|state| {
                            state.progress = None;
                            state.outcome = Some(outcome);
                        });
                    }
                }
            }
        }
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

/// Move the file at `path` to the Trash, or delete it for good. Blocks.
pub fn remove(path: &Path, permanently: bool) -> std::io::Result<()> {
    if permanently {
        std::fs::remove_file(path)
    } else {
        trash_file(path).map_err(std::io::Error::other)
    }
}
