//! The sounds last read, kept so that going back to a file shows its waveform
//! at once.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

/// A sound as it was when it was read.
#[derive(PartialEq)]
pub struct Sound {
    path: PathBuf,
    stream: String,
    size: u64,
    modified: Option<SystemTime>,
}

impl Sound {
    /// The sound `stream` of the file at `path`, by FFmpeg's name of it.
    ///
    /// # Errors
    ///
    /// The file cannot be read.
    pub fn of(path: &Path, stream: &str) -> std::io::Result<Self> {
        let file = std::fs::metadata(path)?;
        Ok(Self {
            path: path.to_owned(),
            stream: stream.to_owned(),
            size: file.len(),
            modified: file.modified().ok(),
        })
    }
}

/// The findings used last, the latest at the end.
pub struct Kept<Key, Found> {
    found: Mutex<Vec<(Key, Arc<Found>)>>,
    most: usize,
}

impl<Key: PartialEq, Found> Kept<Key, Found> {
    /// Room for `most` findings.
    #[must_use]
    pub fn new(most: usize) -> Self {
        Self {
            found: Mutex::default(),
            most,
        }
    }

    /// What was found under `key`.
    pub fn find(&self, key: &Key) -> Option<Arc<Found>> {
        let mut found = self.lock();
        let place = found.iter().position(|(other, _)| other == key)?;
        let used = found.remove(place);
        let answer = Arc::clone(&used.1);
        found.push(used);
        Some(answer)
    }

    /// Keep `new` under `key`, in place of the one unused for longest when
    /// there is no room.
    pub fn keep(&self, key: Key, new: Arc<Found>) {
        let mut found = self.lock();
        if found.len() == self.most {
            found.remove(0);
        }
        found.push((key, new));
    }

    fn lock(&self) -> MutexGuard<'_, Vec<(Key, Arc<Found>)>> {
        self.found.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn least_recently_used_goes() {
        let kept = Kept::new(2);
        kept.keep('a', Arc::new(1));
        kept.keep('b', Arc::new(2));
        assert_eq!(kept.find(&'a').as_deref(), Some(&1));
        kept.keep('c', Arc::new(3));
        assert_eq!(kept.find(&'b'), None);
        assert_eq!(kept.find(&'a').as_deref(), Some(&1));
    }
}
