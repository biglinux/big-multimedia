//! Pure (GTK-free) queue undo/redo for the Relm4 `AudioShell`.
//!
//! Snapshot-based: each user queue edit pushes the prior track list onto the
//! undo stack (bounded by `MAX_UNDO`, oldest evicted), and a new edit clears the
//! redo stack. Undo/redo swap the current list with the neighboring snapshot.
//! Snapshotting the full list (rather than inverting per-op) is lossless for
//! order/identity and keeps the shell wiring to a single `snapshot` call per
//! edit. Neighboring snapshots share the tracks an edit left alone.

use std::borrow::Borrow;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use big_media_data::db::models::Track;

/// Maximum retained undo/redo steps (oldest evicted on overflow).
const MAX_UNDO: usize = 30;

type Snapshot = Vec<Arc<Track>>;

/// Undo + redo snapshot stacks for the play queue.
#[derive(Default)]
pub(crate) struct QueueHistory {
    undo: VecDeque<Snapshot>,
    redo: VecDeque<Snapshot>,
    /// The last snapshot is of a move by the keyboard, which the next step of
    /// that move shares.
    moving: bool,
}

impl QueueHistory {
    /// Metadata arrival is not a queue edit and must survive undo and redo.
    pub(crate) fn resolve_metadata(&mut self, tracks: &HashMap<String, Track>) {
        self.update(|track| {
            let metadata = tracks.get(&track.file_path).filter(|_| track.id == 0)?;
            track.with_file_metadata(metadata)
        });
    }

    /// Replace every track an undo or redo can bring back for which `change`
    /// answers another.
    pub(crate) fn update(&mut self, change: impl Fn(&Track) -> Option<Track>) {
        // By address, with the old track beside the new one to keep it taken.
        let mut replaced: HashMap<*const Track, (Arc<Track>, Option<Arc<Track>>)> = HashMap::new();
        for track in self.undo.iter_mut().chain(&mut self.redo).flatten() {
            let (_, changed) = replaced
                .entry(Arc::as_ptr(track))
                .or_insert_with(|| (track.clone(), change(track).map(Arc::new)));
            if let Some(changed) = changed {
                *track = changed.clone();
            }
        }
    }

    /// Put `earlier` before each list an undo or redo can bring back: those
    /// edits were made before the saved queue could be read.
    pub(crate) fn follow_on(&mut self, earlier: &[Track]) {
        let earlier = share(&[], earlier);
        for tracks in self.undo.iter_mut().chain(&mut self.redo) {
            *tracks = append_new(earlier.clone(), std::mem::take(tracks));
        }
    }

    /// Record the pre-edit track list; clears the redo history. Call before any
    /// user-initiated queue mutation.
    pub(crate) fn snapshot(&mut self, current: &[Track]) {
        let current = share(self.undo.back().map_or(&[], Vec::as_slice), current);
        if self.undo.len() >= MAX_UNDO {
            self.undo.pop_front();
        }
        self.undo.push_back(current);
        self.redo.clear();
        self.moving = false;
    }

    /// Record `before`, unless the edit left it as it was: undoing it would
    /// change nothing.
    pub(crate) fn snapshot_change(&mut self, before: &[Track], after: &[Track]) {
        if before != after {
            self.snapshot(before);
        }
    }

    /// Record the list before a step of a move by the keyboard. A held key makes
    /// some thirty steps a second: those that continue one move are undone
    /// together, and do not push older edits out.
    pub(crate) fn snapshot_step(&mut self, before: &[Track], continues: bool) {
        if !(continues && self.moving) {
            self.snapshot(before);
        }
        self.moving = true;
    }

    /// Pop the last snapshot, stashing `current` onto the redo stack. Returns the
    /// track list to restore, or `None` when there is nothing to undo.
    pub(crate) fn undo(&mut self, current: &[Track]) -> Option<Vec<Track>> {
        self.moving = false;
        let previous = self.undo.pop_back()?;
        self.redo.push_back(share(&previous, current));
        Some(restored(previous))
    }

    /// Re-apply the last undone edit, stashing `current` back onto the undo
    /// stack. Returns the track list to restore, or `None` when redo is empty.
    pub(crate) fn redo(&mut self, current: &[Track]) -> Option<Vec<Track>> {
        self.moving = false;
        let next = self.redo.pop_back()?;
        self.undo.push_back(share(&next, current));
        Some(restored(next))
    }
}

/// `tracks` as a snapshot, holding the tracks at its start and end that are
/// those of `neighbor` rather than copies of them.
fn share(neighbor: &[Arc<Track>], tracks: &[Track]) -> Snapshot {
    let same = |(held, track): &(&Arc<Track>, &Track)| ***held == **track;
    let start = neighbor.iter().zip(tracks).take_while(same).count();
    let end = neighbor[start..]
        .iter()
        .rev()
        .zip(tracks[start..].iter().rev())
        .take_while(same)
        .count();
    let changed = &tracks[start..tracks.len() - end];
    neighbor[..start]
        .iter()
        .cloned()
        .chain(changed.iter().cloned().map(Arc::new))
        .chain(neighbor[neighbor.len() - end..].iter().cloned())
        .collect()
}

fn restored(snapshot: Snapshot) -> Vec<Track> {
    snapshot.into_iter().map(Arc::unwrap_or_clone).collect()
}

/// `queued`, then the tracks of `added` whose file it does not hold.
pub(crate) fn append_new<T: Borrow<Track>>(mut queued: Vec<T>, added: Vec<T>) -> Vec<T> {
    let path = |track: &T| track.borrow().file_path.clone();
    let held: HashSet<String> = queued.iter().map(path).collect();
    queued.extend(
        added
            .into_iter()
            .filter(|track| !held.contains(&track.borrow().file_path)),
    );
    queued
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: i64) -> Track {
        Track::new_podcast_episode(id, "u", "t", "p", 1)
    }

    fn ids(tracks: &Option<Vec<Track>>) -> Option<Vec<i64>> {
        tracks.as_ref().map(|ts| ts.iter().map(|t| t.id).collect())
    }

    #[test]
    fn undo_then_redo_round_trips() {
        let mut h = QueueHistory::default();
        let v0 = vec![track(1)];
        let v1 = vec![track(1), track(2)];
        h.snapshot(&v0); // editing v0 → v1
        assert_eq!(ids(&h.undo(&v1)), Some(vec![1]));
        assert_eq!(ids(&h.redo(&v0)), Some(vec![1, 2]));
        assert_eq!(ids(&h.undo(&v0)), Some(vec![1]));
    }

    #[test]
    fn a_held_move_is_one_step_to_undo() {
        let mut h = QueueHistory::default();
        h.snapshot(&[track(1)]);
        for step in 0..100 {
            h.snapshot_step(&[track(2 + step)], step > 0);
        }
        assert_eq!(ids(&h.undo(&[track(200)])), Some(vec![2]));
        // After an undo the same selection starts another move.
        h.snapshot_step(&[track(2)], true);
        assert_eq!(ids(&h.undo(&[track(3)])), Some(vec![2]));
        assert_eq!(ids(&h.undo(&[track(2)])), Some(vec![1]));
    }

    #[test]
    fn unchanged_queue_adds_no_undo_step() {
        let (one, two) = ([track(1)], [track(1), track(2)]);
        let mut h = QueueHistory::default();
        h.snapshot_change(&one, &two);
        assert_eq!(ids(&h.undo(&two)), Some(vec![1]));
        h.snapshot_change(&one, &one);
        assert!(h.undo(&one).is_none());
        assert_eq!(ids(&h.redo(&one)), Some(vec![1, 2]));
    }

    #[test]
    fn nothing_to_undo_or_redo() {
        let mut h = QueueHistory::default();
        assert!(h.undo(&[]).is_none());
        assert!(h.redo(&[]).is_none());
    }

    #[test]
    fn new_edit_clears_redo() {
        let mut h = QueueHistory::default();
        h.snapshot(&[track(1)]);
        let _ = h.undo(&[track(1), track(2)]);
        h.snapshot(&[track(1)]); // a fresh edit invalidates redo
        assert!(h.redo(&[track(1)]).is_none());
    }

    #[test]
    fn resolved_tags_survive_undo_and_redo() {
        let blank = Track::new_external_path("song.flac");
        let mut history = QueueHistory::default();
        history.snapshot(std::slice::from_ref(&blank));
        history.snapshot(&[blank.clone(), track(1)]);
        history.undo(&[blank.clone(), track(1), track(2)]);
        let mut tagged = blank;
        tagged.title = Some("Title from file".into());
        tagged.duration_secs = 120.0;
        history.resolve_metadata(&std::collections::HashMap::from([(
            tagged.file_path.clone(),
            tagged.clone(),
        )]));
        // The shell enriches its current queue as well as the retained history.
        let restored = history.undo(&[tagged.clone()]).unwrap();
        assert_eq!(restored[0], tagged);
        assert_eq!(history.redo(&restored).unwrap()[0], tagged);
    }

    #[test]
    fn undo_stack_is_bounded() {
        let mut h = QueueHistory::default();
        for i in 0..(MAX_UNDO + 5) {
            h.snapshot(&[track(i as i64)]);
        }
        assert_eq!(h.undo.len(), MAX_UNDO);
    }

    #[test]
    fn neighboring_snapshots_share_their_tracks() {
        let queue: Vec<Track> = (1..=100).map(track).collect();
        let mut moved = queue.clone();
        moved.swap(40, 41);
        let mut history = QueueHistory::default();
        history.snapshot(&queue);
        history.snapshot(&moved);
        history.snapshot(&moved[..99]);
        let distinct: HashSet<_> = history.undo.iter().flatten().map(Arc::as_ptr).collect();
        assert_eq!(distinct.len(), 102);
        history.update(|track| {
            Some(Track {
                rating: 5,
                ..track.clone()
            })
        });
        let changed: HashSet<_> = history.undo.iter().flatten().map(Arc::as_ptr).collect();
        assert_eq!(changed.len(), 102);
        assert_eq!(ids(&history.undo(&[])), ids(&Some(moved[..99].to_vec())));
        assert_eq!(ids(&history.undo(&[])), ids(&Some(moved)));
        assert_eq!(ids(&history.undo(&[])), ids(&Some(queue)));
    }
}
