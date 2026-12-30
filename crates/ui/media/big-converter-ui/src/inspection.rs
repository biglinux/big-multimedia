//! Reads the files added to a queue on worker threads.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

use big_media_convert::Cancel;

/// Files read at once. More would wait for the disk.
const MOST_AT_ONCE: usize = 4;

/// Files waiting to be read, each a `File` into what is `Found` in it. Its
/// threads end with the last one; dropping it stops them.
pub struct Inspection<File, Found> {
    shared: Arc<Shared<File>>,
    read: fn(&File, &Cancel) -> Found,
    report: Arc<dyn Fn(u64, Found) + Send + Sync>,
}

struct Shared<File> {
    waiting: Mutex<Waiting<File>>,
    cancel: Cancel,
}

struct Waiting<File> {
    files: VecDeque<(u64, File)>,
    readers: usize,
}

impl<File: Send + 'static, Found: 'static> Inspection<File, Found> {
    /// Nothing to read yet; `report` runs on the reading threads, with the id
    /// each file was added by.
    pub fn new(
        read: fn(&File, &Cancel) -> Found,
        report: impl Fn(u64, Found) + Send + Sync + 'static,
    ) -> Self {
        Self {
            shared: Shared::new(),
            read,
            report: Arc::new(report),
        }
    }

    /// Read `files` after those that wait.
    pub fn add(&self, files: Vec<(u64, File)>) {
        let mut waiting = self.shared.lock();
        waiting.files.extend(files);
        while waiting.readers < MOST_AT_ONCE.min(waiting.files.len()) {
            waiting.readers += 1;
            let shared = Arc::clone(&self.shared);
            let read = self.read;
            let report = Arc::clone(&self.report);
            std::thread::spawn(move || {
                while let Some((id, file)) = shared.next() {
                    report(id, read(&file, &shared.cancel));
                }
            });
        }
    }

    /// Forget all files and start again.
    pub fn clear(&mut self) {
        *self = Self {
            shared: Shared::new(),
            read: self.read,
            report: Arc::clone(&self.report),
        };
    }
}

impl<File, Found> Drop for Inspection<File, Found> {
    fn drop(&mut self) {
        self.shared.lock().files.clear();
        self.shared.cancel.cancel();
    }
}

impl<File> Shared<File> {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            waiting: Mutex::new(Waiting {
                files: VecDeque::new(),
                readers: 0,
            }),
            cancel: Cancel::default(),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Waiting<File>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next file; without one the calling reader is over.
    fn next(&self) -> Option<(u64, File)> {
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
        let read = |name: &String, _: &Cancel| name.clone();
        let inspection = Inspection::new(read, move |id, name| {
            let _ = sender.send((id, name));
        });
        // Twice, so a reader that ended is replaced.
        for round in 0..2 {
            let files: Vec<_> = (0..20)
                .map(|id| (round * 20 + id, id.to_string()))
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
