//! Playlist entries on their way into mpv.
//!
//! Each entry is a `loadfile` of its own: `loadlist` reads a list only while
//! mpv may follow references, which it may not between two files. Every
//! asynchronous command holds a slot of mpv's bounded reply queue until the
//! event loop takes its answer, so a large folder goes in as answers come.

use std::collections::VecDeque;
use std::sync::Mutex;

use log::error;

use super::MpvError;

/// Entries sent and not answered yet: a quarter of mpv's reply queue.
const LIMIT: usize = 250;

#[derive(Default)]
pub(super) struct QueuedLoads(Mutex<Loads>);

#[derive(Default)]
struct Loads {
    /// A path and the playlist index it goes to, or the end.
    waiting: VecDeque<(String, Option<usize>)>,
    unanswered: usize,
}

impl QueuedLoads {
    /// Queue `entries`, after the ones still waiting. `send` hands mpv one
    /// `loadfile` with these arguments, answered through [`Self::answered`].
    pub(super) fn add(
        &self,
        entries: impl IntoIterator<Item = (String, Option<usize>)>,
        send: impl Fn(&[&str]) -> Result<(), MpvError>,
    ) {
        let mut loads = self.lock();
        loads.waiting.extend(entries);
        loads.send_waiting(send);
    }

    /// mpv answered one entry: the next one waiting takes its slot.
    pub(super) fn answered(&self, send: impl Fn(&[&str]) -> Result<(), MpvError>) {
        let mut loads = self.lock();
        loads.unanswered = loads.unanswered.saturating_sub(1);
        loads.send_waiting(send);
    }

    /// Drop what waits: the playlist it was for is replaced or emptied.
    pub(super) fn forget_waiting(&self) {
        self.lock().waiting.clear();
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        let loads = self.lock();
        loads.waiting.is_empty() && loads.unanswered == 0
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Loads> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl Loads {
    fn send_waiting(&mut self, send: impl Fn(&[&str]) -> Result<(), MpvError>) {
        while self.unanswered < LIMIT
            && let Some((path, index)) = self.waiting.pop_front()
        {
            let index = index.map(|index| index.to_string());
            let sent = match &index {
                Some(index) => send(&[&path, "insert-at", index]),
                None => send(&[&path, "append-play"]),
            };
            match sent {
                Ok(()) => self.unanswered += 1,
                Err(error) => error!(
                    "Failed to queue {}: {error}",
                    big_media_engines::url::MediaLogTarget(&path)
                ),
            }
        }
    }
}
