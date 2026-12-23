//! Pure (GTK-free) queue undo/redo for the Relm4 `AudioShell`.
//!
//! Snapshot-based: each user queue edit pushes the prior track list onto the
//! undo stack (bounded by `MAX_UNDO`, oldest evicted), and a new edit clears the
//! redo stack. Undo/redo swap the current list with the neighboring snapshot.
//! Snapshotting the full list (rather than inverting per-op) is lossless for
//! order/identity and keeps the shell wiring to a single `snapshot` call per
//! edit. Bounded queues make the memory cost negligible.

use std::collections::{HashSet, VecDeque};

use crate::db::models::Track;

/// Maximum retained undo/redo steps (oldest evicted on overflow).
const MAX_UNDO: usize = 30;

/// Undo + redo snapshot stacks for the play queue.
#[derive(Default)]
pub(crate) struct QueueHistory {
    undo: VecDeque<Vec<Track>>,
    redo: VecDeque<Vec<Track>>,
    /// The last snapshot is of a move by the keyboard, which the next step of
    /// that move shares.
    moving: bool,
}

impl QueueHistory {
    /// Metadata arrival is not a queue edit and must survive undo and redo.
    pub(crate) fn resolve_metadata(&mut self, tracks: &std::collections::HashMap<String, Track>) {
        for track in self.tracks_mut() {
            if track.id == 0
                && let Some(metadata) = tracks.get(&track.file_path)
            {
                track.apply_file_metadata(metadata);
            }
        }
    }

    /// Every track an undo or redo can bring back.
    pub(crate) fn tracks_mut(&mut self) -> impl Iterator<Item = &mut Track> {
        self.undo.iter_mut().chain(&mut self.redo).flatten()
    }

    /// Put `earlier` before each list an undo or redo can bring back: those
    /// edits were made before the saved queue could be read.
    pub(crate) fn follow_on(&mut self, earlier: &[Track]) {
        for tracks in self.undo.iter_mut().chain(&mut self.redo) {
            *tracks = append_new(earlier.to_vec(), std::mem::take(tracks));
        }
    }

    /// Record the pre-edit track list; clears the redo history. Call before any
    /// user-initiated queue mutation.
    pub(crate) fn snapshot(&mut self, current: Vec<Track>) {
        if self.undo.len() >= MAX_UNDO {
            self.undo.pop_front();
        }
        self.undo.push_back(current);
        self.redo.clear();
        self.moving = false;
    }

    /// Record the list before a step of a move by the keyboard. A held key makes
    /// some thirty steps a second: those that continue one move are undone
    /// together, and do not push older edits out.
    pub(crate) fn snapshot_step(&mut self, before: impl FnOnce() -> Vec<Track>, continues: bool) {
        if !(continues && self.moving) {
            self.snapshot(before());
        }
        self.moving = true;
    }

    /// Pop the last snapshot, stashing `current` onto the redo stack. Returns the
    /// track list to restore, or `None` when there is nothing to undo.
    pub(crate) fn undo(&mut self, current: Vec<Track>) -> Option<Vec<Track>> {
        self.moving = false;
        let previous = self.undo.pop_back()?;
        self.redo.push_back(current);
        Some(previous)
    }

    /// Re-apply the last undone edit, stashing `current` back onto the undo
    /// stack. Returns the track list to restore, or `None` when redo is empty.
    pub(crate) fn redo(&mut self, current: Vec<Track>) -> Option<Vec<Track>> {
        self.moving = false;
        let next = self.redo.pop_back()?;
        self.undo.push_back(current);
        Some(next)
    }
}

/// `queued`, then the tracks of `added` whose file it does not hold.
pub(crate) fn append_new(mut queued: Vec<Track>, added: Vec<Track>) -> Vec<Track> {
    let held: HashSet<String> = queued.iter().map(|track| track.file_path.clone()).collect();
    queued.extend(
        added
            .into_iter()
            .filter(|track| !held.contains(&track.file_path)),
    );
    queued
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: i64) -> Track {
        Track::new_podcast_episode(id, "u", "t", "p", 1)
    }

    /// `Track` has no `PartialEq`; compare restored lists by id.
    fn ids(tracks: &Option<Vec<Track>>) -> Option<Vec<i64>> {
        tracks.as_ref().map(|ts| ts.iter().map(|t| t.id).collect())
    }

    #[test]
    fn undo_then_redo_round_trips() {
        let mut h = QueueHistory::default();
        let v0 = vec![track(1)];
        let v1 = vec![track(1), track(2)];
        h.snapshot(v0.clone()); // editing v0 → v1
        assert_eq!(ids(&h.undo(v1)), Some(vec![1]));
        assert_eq!(ids(&h.redo(v0.clone())), Some(vec![1, 2]));
        assert_eq!(ids(&h.undo(v0)), Some(vec![1]));
    }

    #[test]
    fn a_held_move_is_one_step_to_undo() {
        let mut h = QueueHistory::default();
        h.snapshot(vec![track(1)]);
        for step in 0..100 {
            h.snapshot_step(|| vec![track(2 + step)], step > 0);
        }
        assert_eq!(ids(&h.undo(vec![track(200)])), Some(vec![2]));
        // After an undo the same selection starts another move.
        h.snapshot_step(|| vec![track(2)], true);
        assert_eq!(ids(&h.undo(vec![track(3)])), Some(vec![2]));
        assert_eq!(ids(&h.undo(vec![track(2)])), Some(vec![1]));
    }

    #[test]
    fn nothing_to_undo_or_redo() {
        let mut h = QueueHistory::default();
        assert!(h.undo(Vec::new()).is_none());
        assert!(h.redo(Vec::new()).is_none());
    }

    #[test]
    fn new_edit_clears_redo() {
        let mut h = QueueHistory::default();
        h.snapshot(vec![track(1)]);
        let _ = h.undo(vec![track(1), track(2)]);
        h.snapshot(vec![track(1)]); // a fresh edit invalidates redo
        assert!(h.redo(vec![track(1)]).is_none());
    }

    #[test]
    fn resolved_tags_survive_undo_and_redo() {
        let blank = Track::new_external_path("song.flac");
        let mut history = QueueHistory::default();
        history.snapshot(vec![blank.clone()]);
        history.snapshot(vec![blank.clone(), track(1)]);
        history.undo(vec![blank.clone(), track(1), track(2)]);
        let mut tagged = blank;
        tagged.title = Some("Title from file".into());
        tagged.duration_secs = 120.0;
        history.resolve_metadata(&std::collections::HashMap::from([(
            tagged.file_path.clone(),
            tagged.clone(),
        )]));
        // The shell enriches its current queue as well as the retained history.
        let restored = history.undo(vec![tagged.clone()]).unwrap();
        assert_eq!(restored[0], tagged);
        assert_eq!(history.redo(restored).unwrap()[0], tagged);
    }

    #[test]
    fn undo_stack_is_bounded() {
        let mut h = QueueHistory::default();
        for i in 0..(MAX_UNDO + 5) {
            h.snapshot(vec![track(i as i64)]);
        }
        assert_eq!(h.undo.len(), MAX_UNDO);
    }
}
