//! Reading the files of the queue off the main loop.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use big_media_convert::{AudioTrack, Cancel, Error, audio_tracks};

/// Files read at once. More would wait for the disk.
const MOST_AT_ONCE: usize = 4;

/// The tracks of the file of entry `id`, or why it has none.
pub type Answer = (u64, Result<Vec<AudioTrack>, Error>);

type Report = Arc<dyn Fn(Answer) + Send + Sync>;

/// Files waiting to be read. Its threads end with the last one; dropping it
/// stops them.
pub struct Inspection {
    shared: Arc<Shared>,
    report: Report,
}

#[derive(Default)]
struct Shared {
    waiting: Mutex<Waiting>,
    cancel: Cancel,
}

#[derive(Default)]
struct Waiting {
    files: VecDeque<(u64, PathBuf)>,
    readers: usize,
}

impl Inspection {
    /// Nothing to read yet; `report` runs on the reading threads.
    pub fn new(report: impl Fn(Answer) + Send + Sync + 'static) -> Self {
        Self {
            shared: Arc::default(),
            report: Arc::new(report),
        }
    }

    /// Read `files` after those that wait.
    pub fn add(&self, files: Vec<(u64, PathBuf)>) {
        let mut waiting = self.shared.lock();
        waiting.files.extend(files);
        while waiting.readers < MOST_AT_ONCE.min(waiting.files.len()) {
            waiting.readers += 1;
            let shared = Arc::clone(&self.shared);
            let report = Arc::clone(&self.report);
            std::thread::spawn(move || {
                while let Some((id, path)) = shared.next() {
                    report((id, audio_tracks(&path, &shared.cancel)));
                }
            });
        }
    }

    /// Forget all files and start again.
    pub fn clear(&mut self) {
        *self = Self {
            shared: Arc::default(),
            report: Arc::clone(&self.report),
        };
    }
}

impl Drop for Inspection {
    fn drop(&mut self) {
        self.shared.lock().files.clear();
        self.shared.cancel.cancel();
    }
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next file; without one the calling reader is over.
    fn next(&self) -> Option<(u64, PathBuf)> {
        let mut waiting = self.lock();
        let next = waiting.files.pop_front();
        if next.is_none() {
            waiting.readers -= 1;
        }
        next
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    #[test]
    fn every_file_is_answered() {
        let (sender, answers) = mpsc::channel();
        let inspection = Inspection::new(move |answer| {
            let _ = sender.send(answer);
        });
        // Twice, so a reader that ended is replaced.
        for round in 0..2 {
            let files = (0..20).map(|id| (round * 20 + id, "/nonexistent".into()));
            inspection.add(files.collect());
            let mut ids: Vec<_> = (0..20)
                .map(|_| answers.recv_timeout(Duration::from_secs(10)).unwrap())
                .map(|(id, answer)| {
                    assert!(answer.is_err());
                    id
                })
                .collect();
            ids.sort_unstable();
            assert_eq!(ids, (round * 20..round * 20 + 20).collect::<Vec<_>>());
        }
    }
}
