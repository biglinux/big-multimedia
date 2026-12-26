//! Reading the files of a queue off the main loop.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use big_media_convert::Cancel;

/// Files read at once. More would wait for the disk.
const MOST_AT_ONCE: usize = 4;

/// Files waiting to be read, each into what is `Found` in it. Its threads end
/// with the last one; dropping it stops them.
pub struct Inspection<Found> {
    shared: Arc<Shared>,
    read: fn(&Path, &Cancel) -> Found,
    report: Arc<dyn Fn(u64, Found) + Send + Sync>,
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

impl<Found: 'static> Inspection<Found> {
    /// Nothing to read yet; `report` runs on the reading threads, with the id
    /// each file was added by.
    pub fn new(
        read: fn(&Path, &Cancel) -> Found,
        report: impl Fn(u64, Found) + Send + Sync + 'static,
    ) -> Self {
        Self {
            shared: Arc::default(),
            read,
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
            let read = self.read;
            let report = Arc::clone(&self.report);
            std::thread::spawn(move || {
                while let Some((id, path)) = shared.next() {
                    report(id, read(&path, &shared.cancel));
                }
            });
        }
    }

    /// Forget all files and start again.
    pub fn clear(&mut self) {
        *self = Self {
            shared: Arc::default(),
            read: self.read,
            report: Arc::clone(&self.report),
        };
    }
}

impl<Found> Drop for Inspection<Found> {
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
        let read = |path: &Path, _: &Cancel| path.to_owned();
        let inspection = Inspection::new(read, move |id, path| {
            let _ = sender.send((id, path));
        });
        // Twice, so a reader that ended is replaced.
        for round in 0..2 {
            let files: Vec<_> = (0..20)
                .map(|id| (round * 20 + id, PathBuf::from(format!("/{id}"))))
                .collect();
            inspection.add(files.clone());
            let mut answered: Vec<_> = (0..20)
                .map(|_| answers.recv_timeout(Duration::from_secs(10)).unwrap())
                .collect();
            answered.sort_unstable();
            assert_eq!(answered, files);
        }
    }
}
