//! Generic playback queue for ordered, shuffled, and repeated media lists.

use std::borrow::Cow;
use std::collections::HashMap;

/// Repeat behavior for [`PlayQueue::advance`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RepeatMode {
    /// Stop after the last track.
    #[default]
    None,
    /// Replay the current track forever.
    One,
    /// Wrap to the first track after the last one.
    All,
}

/// Item identity used by [`PlayQueue::remove_duplicates`].
pub trait QueueEntry {
    /// Two items with the same key are the same item for duplicate removal.
    fn queue_key(&self) -> Cow<'_, str>;
}

/// Music-library play queue with ordering, shuffle, and repeat.
///
/// Generic over any `T: QueueEntry`, so apps reuse it for tracks, video
/// items, or anything else that has a stable identifying key. Internal
/// shuffle uses an xorshift PRNG seeded from the system clock; not
/// suitable for cryptographic use.
///
/// # Examples
///
/// ```
/// use std::borrow::Cow;
/// use big_media_engines::queue::{PlayQueue, QueueEntry, RepeatMode};
///
/// #[derive(Clone)]
/// struct Track { path: String }
/// impl QueueEntry for Track {
///     fn queue_key(&self) -> Cow<'_, str> { Cow::Borrowed(&self.path) }
/// }
///
/// let mut q = PlayQueue::new();
/// q.set_tracks(vec![
///     Track { path: "/a.flac".into() },
///     Track { path: "/b.flac".into() },
/// ]);
/// q.set_repeat(RepeatMode::All);
///
/// assert_eq!(q.advance().unwrap().path, "/b.flac");
/// assert_eq!(q.advance().unwrap().path, "/a.flac");
/// ```
#[derive(Debug)]
pub struct PlayQueue<T> {
    tracks: Vec<T>,
    current_index: Option<usize>,
    /// The current track is one the list only starts at, not one stepped to.
    current_unplayed: bool,
    shuffle: bool,
    repeat: RepeatMode,
    shuffle_order: Vec<usize>,
    shuffle_pos: usize,
}

impl<T> Default for PlayQueue<T> {
    fn default() -> Self {
        Self {
            tracks: Vec::new(),
            current_index: None,
            current_unplayed: true,
            shuffle: false,
            repeat: RepeatMode::None,
            shuffle_order: Vec::new(),
            shuffle_pos: 0,
        }
    }
}

impl<T: QueueEntry> PlayQueue<T> {
    /// Build an empty queue.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Replace all tracks; current position resets to `0` (or `None` if empty).
    pub fn set_tracks(&mut self, tracks: Vec<T>) {
        log::debug!("[QUEUE] set_tracks: {} tracks", tracks.len());
        self.tracks = tracks;
        self.current_unplayed = true;
        self.current_index = if self.tracks.is_empty() {
            None
        } else {
            Some(0)
        };
        if self.shuffle {
            self.regenerate_shuffle();
        }
    }

    /// Put the tracks in `order`, where `order[i]` is the position of the
    /// track that moves to `i`; the current track stays current. Changes
    /// nothing and returns `false` when `order` is not a permutation of the
    /// queue's positions.
    pub fn reorder(&mut self, order: &[usize]) -> bool {
        let mut seen = vec![false; self.tracks.len()];
        let is_permutation = order.len() == self.tracks.len()
            && order.iter().all(|&from| {
                seen.get_mut(from)
                    .is_some_and(|seen| !std::mem::replace(seen, true))
            });
        if !is_permutation {
            return false;
        }
        let mut slots: Vec<Option<T>> = self.tracks.drain(..).map(Some).collect();
        self.tracks = order
            .iter()
            .filter_map(|&from| slots.get_mut(from).and_then(Option::take))
            .collect();
        self.current_index = self
            .current_index
            .and_then(|current| order.iter().position(|&from| from == current));
        if self.shuffle {
            self.regenerate_shuffle();
        }
        true
    }

    /// Append `track` to the end of the queue.
    pub fn add_track(&mut self, track: T) {
        self.tracks.push(track);
        if self.current_index.is_none() {
            self.current_unplayed = true;
            self.current_index = Some(0);
        }
        if self.shuffle {
            self.shuffle_order.push(self.tracks.len() - 1);
        }
    }

    /// Insert `track` at `index` (clamped to `len`), shifting the current track if needed.
    pub fn insert_at(&mut self, index: usize, track: T) {
        let pos = index.min(self.tracks.len());
        self.tracks.insert(pos, track);
        if self.current_index.is_none() {
            self.current_unplayed = true;
            self.current_index = Some(0);
        } else if let Some(cur) = self.current_index
            && pos <= cur
        {
            self.current_index = Some(cur + 1);
        }
        if self.shuffle {
            self.regenerate_shuffle();
        }
    }

    /// Remove every track and reset the current index.
    pub fn clear(&mut self) {
        self.tracks.clear();
        self.current_index = None;
        self.shuffle_order.clear();
        self.shuffle_pos = 0;
    }

    /// Borrow the currently-playing track, if any.
    #[must_use]
    pub fn current(&self) -> Option<&T> {
        self.current_index.and_then(|i| self.tracks.get(i))
    }

    /// Borrow the underlying track list.
    #[must_use]
    pub fn tracks(&self) -> &[T] {
        &self.tracks
    }

    /// Borrow the underlying track list mutably (callers must keep ordering invariants).
    pub fn tracks_mut(&mut self) -> &mut Vec<T> {
        &mut self.tracks
    }

    /// Index of the currently-playing track, if any.
    #[must_use]
    pub fn current_index(&self) -> Option<usize> {
        self.current_index
    }

    /// Number of tracks in the queue.
    #[must_use]
    pub fn len(&self) -> usize {
        self.tracks.len()
    }

    /// `true` if the queue has no tracks.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }

    /// Move to the next track honoring [`RepeatMode`] and shuffle settings.
    pub fn advance(&mut self) -> Option<&T> {
        let old_idx = self.current_index;
        if self.tracks.is_empty() {
            log::debug!("[QUEUE] advance: tracks empty");
            return None;
        }

        self.current_unplayed = false;
        match self.repeat {
            RepeatMode::One => self.current(),
            _ if self.shuffle => self.advance_shuffled(old_idx),
            _ => self.advance_ordered(old_idx),
        }
    }

    /// The track [`Self::advance`] would move to. [`None`] also when a new
    /// shuffle, not drawn yet, decides it.
    #[must_use]
    pub fn following(&self) -> Option<&T> {
        let next = match self.repeat {
            RepeatMode::One => self.current_index?,
            _ if self.shuffle => *self.shuffle_order.get(self.shuffle_pos + 1)?,
            _ => {
                let next = self.current_index.map_or(0, |index| index + 1);
                if next == self.tracks.len() && self.repeat == RepeatMode::All {
                    0
                } else {
                    next
                }
            }
        };
        self.tracks.get(next)
    }

    /// Move to the previous track, wrapping when off the start.
    pub fn previous(&mut self) -> Option<&T> {
        let old_idx = self.current_index;
        if self.tracks.is_empty() {
            return None;
        }
        self.current_unplayed = false;
        if self.shuffle {
            if self.shuffle_pos > 0 {
                self.shuffle_pos -= 1;
                self.current_index = Some(self.shuffle_order[self.shuffle_pos]);
            }
        } else {
            let prev = self
                .current_index
                .map_or(0, |i| if i > 0 { i - 1 } else { self.tracks.len() - 1 });
            self.current_index = Some(prev);
        }
        log::debug!(
            "[QUEUE] previous: {old_idx:?} -> {:?} (total={})",
            self.current_index,
            self.tracks.len()
        );
        self.current()
    }

    /// The current track plays: [`Self::jump_to`] with shuffle leaves it behind.
    /// Needed where no step of the queue led to it.
    pub fn current_started(&mut self) {
        self.current_unplayed = false;
    }

    /// Set the current track to `index`, or return [`None`] if out of range.
    pub fn jump_to(&mut self, index: usize) -> Option<&T> {
        let old_idx = self.current_index;
        if index < self.tracks.len() {
            self.current_index = Some(index);
            if self.current_unplayed {
                self.pin_current_in_shuffle();
            } else {
                self.step_shuffle_to_current();
            }
            self.current_unplayed = false;
            log::debug!(
                "[QUEUE] jump_to({index}): {old_idx:?} -> {:?} (total={})",
                self.current_index,
                self.tracks.len()
            );
            self.current()
        } else {
            log::warn!(
                "[QUEUE] jump_to({index}): out of range (total={})",
                self.tracks.len()
            );
            None
        }
    }

    /// Enable or disable shuffle; enabling regenerates the shuffle order with the current track pinned.
    pub fn set_shuffle(&mut self, enabled: bool) {
        self.shuffle = enabled;
        if enabled {
            self.regenerate_shuffle();
        }
    }

    /// `true` if shuffle mode is enabled.
    #[must_use]
    pub fn shuffle(&self) -> bool {
        self.shuffle
    }

    /// Set the [`RepeatMode`] used by [`advance`](Self::advance).
    pub fn set_repeat(&mut self, mode: RepeatMode) {
        self.repeat = mode;
    }

    /// Current [`RepeatMode`].
    #[must_use]
    pub fn repeat(&self) -> RepeatMode {
        self.repeat
    }

    /// Remove the track at `index`, adjusting `current_index` so playback continues sanely.
    pub fn remove(&mut self, index: usize) -> Option<T> {
        if index >= self.tracks.len() {
            return None;
        }
        let track = self.tracks.remove(index);
        if self.tracks.is_empty() {
            self.current_index = None;
        } else if let Some(cur) = self.current_index {
            self.current_unplayed |= index == cur;
            if index < cur {
                self.current_index = Some(cur - 1);
            } else if index == cur && cur >= self.tracks.len() {
                self.current_index = Some(self.tracks.len() - 1);
            }
        }
        if self.shuffle {
            self.regenerate_shuffle();
        }
        Some(track)
    }

    /// Adjusts `current_index` so playback follows the moved track.
    pub fn move_track(&mut self, from: usize, to: usize) {
        if from >= self.tracks.len() || to >= self.tracks.len() || from == to {
            return;
        }
        let track = self.tracks.remove(from);
        self.tracks.insert(to, track);
        if let Some(cur) = self.current_index {
            if cur == from {
                self.current_index = Some(to);
            } else if from < cur && to >= cur {
                self.current_index = Some(cur - 1);
            } else if from > cur && to <= cur {
                self.current_index = Some(cur + 1);
            }
        }
        if self.shuffle {
            self.regenerate_shuffle();
        }
    }

    /// Keep one item per [`QueueEntry::queue_key`]: the current one where it
    /// has copies, else the first. Returns how many went.
    pub fn remove_duplicates(&mut self) -> usize {
        let keys: Vec<String> = self
            .tracks
            .iter()
            .map(|track| track.queue_key().into_owned())
            .collect();
        let mut keeper: HashMap<&str, usize> = HashMap::new();
        for (index, key) in keys.iter().enumerate() {
            keeper.entry(key.as_str()).or_insert(index);
        }
        if let Some(current) = self.current_index
            && let Some(key) = keys.get(current)
        {
            keeper.insert(key.as_str(), current);
        }
        let keep: Vec<bool> = keys
            .iter()
            .enumerate()
            .map(|(index, key)| keeper.get(key.as_str()) == Some(&index))
            .collect();

        let current = self.current_index;
        let mut kept = Vec::with_capacity(self.tracks.len());
        let mut new_current = None;
        let mut removed = 0_usize;
        for (index, (track, keep)) in self.tracks.drain(..).zip(keep).enumerate() {
            if !keep {
                removed += 1;
                continue;
            }
            if current == Some(index) {
                new_current = Some(kept.len());
            }
            kept.push(track);
        }
        self.tracks = kept;
        self.current_index = new_current;

        if self.shuffle {
            self.regenerate_shuffle();
        }

        removed
    }

    fn advance_shuffled(&mut self, old_idx: Option<usize>) -> Option<&T> {
        if self.shuffle_pos + 1 < self.shuffle_order.len() {
            self.shuffle_pos += 1;
        } else if self.repeat == RepeatMode::All {
            self.regenerate_shuffle();
            // The track that just ended goes last in the new cycle instead of replaying.
            self.shuffle_order.rotate_left(1);
        } else {
            return None;
        }
        self.current_index = Some(self.shuffle_order[self.shuffle_pos]);
        log::debug!(
            "[QUEUE] advance(shuffle): {old_idx:?} -> {:?} (total={})",
            self.current_index,
            self.tracks.len()
        );
        self.current()
    }

    fn advance_ordered(&mut self, old_idx: Option<usize>) -> Option<&T> {
        let next = self.current_index.map_or(0, |i| i + 1);
        if next >= self.tracks.len() {
            if self.repeat == RepeatMode::All {
                self.current_index = Some(0);
            } else {
                return None;
            }
        } else {
            self.current_index = Some(next);
        }
        log::debug!(
            "[QUEUE] advance: {old_idx:?} -> {:?} (total={})",
            self.current_index,
            self.tracks.len()
        );
        self.current()
    }

    fn regenerate_shuffle(&mut self) {
        let len = self.tracks.len();
        self.shuffle_order = (0..len).collect();

        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(42, |d| d.as_nanos());
        let mut rng = seed as u64;

        for i in (1..len).rev() {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            let j = (rng as usize) % (i + 1);
            self.shuffle_order.swap(i, j);
        }

        self.shuffle_pos = 0;
        self.pin_current_in_shuffle();
    }

    /// Give the current track the current shuffle place. The track that held it
    /// takes the other's place, so a jump right after [`Self::set_tracks`]
    /// leaves the first track to be played.
    fn pin_current_in_shuffle(&mut self) {
        if self.shuffle
            && let Some(current) = self.current_index
            && let Some(place) = self.shuffle_order.iter().position(|&x| x == current)
        {
            self.shuffle_order.swap(self.shuffle_pos, place);
        }
    }

    /// Give the current track the shuffle place after the one that played, which
    /// stays among those heard.
    fn step_shuffle_to_current(&mut self) {
        if self.shuffle
            && let Some(current) = self.current_index
            && let Some(place) = self.shuffle_order.iter().position(|&x| x == current)
            && place != self.shuffle_pos
        {
            self.shuffle_order.remove(place);
            // Taking out an earlier place already moved the played one back.
            if place > self.shuffle_pos {
                self.shuffle_pos += 1;
            }
            self.shuffle_order.insert(self.shuffle_pos, current);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct TestTrack {
        id: usize,
        path: String,
    }

    impl QueueEntry for TestTrack {
        fn queue_key(&self) -> Cow<'_, str> {
            Cow::Borrowed(&self.path)
        }
    }

    fn tracks(count: usize) -> Vec<TestTrack> {
        (0..count)
            .map(|id| TestTrack {
                id,
                path: format!("/media/{id}.flac"),
            })
            .collect()
    }

    #[test]
    fn following_names_where_advance_goes() {
        for repeat in [RepeatMode::None, RepeatMode::One, RepeatMode::All] {
            for shuffle in [false, true] {
                let mut queue = PlayQueue::new();
                queue.set_tracks(tracks(4));
                queue.set_repeat(repeat);
                queue.set_shuffle(shuffle);
                for step in 0..6 {
                    let following = queue
                        .following()
                        .map(|track| track.queue_key().into_owned());
                    let next = queue.advance().map(|track| track.queue_key().into_owned());
                    let undrawn = shuffle && repeat == RepeatMode::All && following.is_none();
                    assert!(
                        following == next || undrawn,
                        "{repeat:?}, shuffle {shuffle}, step {step}: {following:?}, {next:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn ordered_advance_stops_without_repeat() {
        let mut queue = PlayQueue::new();
        queue.set_tracks(tracks(2));

        assert_eq!(queue.current().unwrap().id, 0);
        assert_eq!(queue.advance().unwrap().id, 1);
        assert!(queue.advance().is_none());
        assert_eq!(queue.current().unwrap().id, 1);
    }

    #[test]
    fn repeat_all_wraps_to_first_track() {
        let mut queue = PlayQueue::new();
        queue.set_tracks(tracks(2));
        queue.set_repeat(RepeatMode::All);

        assert_eq!(queue.advance().unwrap().id, 1);
        assert_eq!(queue.advance().unwrap().id, 0);
    }

    #[test]
    fn previous_wraps_to_last_track() {
        let mut queue = PlayQueue::new();
        queue.set_tracks(tracks(3));

        assert_eq!(queue.previous().unwrap().id, 2);
    }

    #[test]
    fn insert_before_current_keeps_same_current_track() {
        let mut queue = PlayQueue::new();
        queue.set_tracks(tracks(3));
        queue.jump_to(2);
        queue.insert_at(
            1,
            TestTrack {
                id: 99,
                path: "/media/99.flac".to_string(),
            },
        );

        assert_eq!(queue.current().unwrap().id, 2);
        assert_eq!(queue.current_index(), Some(3));
    }

    #[test]
    fn move_track_follows_current_track() {
        let mut queue = PlayQueue::new();
        queue.set_tracks(tracks(4));
        queue.jump_to(2);
        queue.move_track(2, 0);

        assert_eq!(queue.current().unwrap().id, 2);
        assert_eq!(queue.current_index(), Some(0));
    }

    #[test]
    fn remove_current_moves_to_previous_valid_slot() {
        let mut queue = PlayQueue::new();
        queue.set_tracks(tracks(3));
        queue.jump_to(2);

        assert_eq!(queue.remove(2).unwrap().id, 2);
        assert_eq!(queue.current().unwrap().id, 1);
    }

    #[test]
    fn remove_duplicates_keeps_first_and_reanchors_current() {
        let mut queue = PlayQueue::new();
        queue.set_tracks(vec![
            TestTrack {
                id: 1,
                path: "/same.flac".to_string(),
            },
            TestTrack {
                id: 2,
                path: "/unique.flac".to_string(),
            },
            TestTrack {
                id: 3,
                path: "/same.flac".to_string(),
            },
        ]);
        queue.jump_to(1);

        assert_eq!(queue.remove_duplicates(), 1);
        assert_eq!(queue.tracks().len(), 2);
        assert_eq!(queue.current().unwrap().id, 2);
    }

    /// Guards: regression: the playing copy must stay, or the queue points
    /// at another file than the one playing.
    #[test]
    fn remove_duplicates_keeps_playing_copy() {
        let track = |id, path: &str| TestTrack {
            id,
            path: path.to_string(),
        };
        let mut queue = PlayQueue::new();
        queue.set_tracks(vec![
            track(1, "/same"),
            track(2, "/other"),
            track(3, "/same"),
        ]);
        queue.jump_to(2);

        assert_eq!(queue.remove_duplicates(), 1);
        let ids: Vec<usize> = queue.tracks().iter().map(|t| t.id).collect();
        assert_eq!(ids, [2, 3]);
        assert_eq!(queue.current().unwrap().id, 3);
    }

    #[test]
    fn shuffle_visits_each_track_once() {
        let mut queue = PlayQueue::new();
        queue.set_tracks(tracks(5));
        queue.jump_to(3);
        queue.set_shuffle(true);

        let mut played = vec![3];
        while let Some(track) = queue.advance() {
            played.push(track.id);
        }
        played.sort_unstable();
        assert_eq!(played, [0, 1, 2, 3, 4]);
    }

    #[test]
    fn jump_keeps_shuffle_order_complete() {
        let mut queue = PlayQueue::new();
        queue.set_shuffle(true);
        queue.set_tracks(tracks(5));
        queue.jump_to(3);

        let mut played = vec![queue.current().unwrap().id];
        while let Some(track) = queue.advance() {
            played.push(track.id);
        }
        assert_eq!(played[0], 3);
        played.sort_unstable();
        assert_eq!(played, [0, 1, 2, 3, 4]);
    }

    #[test]
    fn jump_leaves_played_tracks_behind() {
        // A track still to come, then one already heard.
        for (place, left) in [(4, 2), (0, 3)] {
            let mut queue = PlayQueue::new();
            queue.set_shuffle(true);
            queue.set_tracks(tracks(6));
            queue.jump_to(0);
            queue.advance();
            let interrupted = queue.advance().unwrap().id;
            let chosen = queue.shuffle_order[place];
            queue.jump_to(chosen);

            let mut order = queue.shuffle_order.clone();
            order.sort_unstable();
            assert_eq!(order, [0, 1, 2, 3, 4, 5]);
            assert_eq!(queue.previous().unwrap().id, interrupted);
            assert_eq!(queue.advance().unwrap().id, chosen);
            let to_come = std::iter::from_fn(|| queue.advance().map(|track| track.id));
            let to_come: Vec<_> = to_come.collect();
            assert!(!to_come.contains(&interrupted), "{to_come:?}");
            assert_eq!(to_come.len(), left);
        }
    }

    #[test]
    fn started_track_is_left_behind_by_a_jump() {
        let mut queue = PlayQueue::new();
        queue.set_shuffle(true);
        queue.set_tracks(tracks(6));
        queue.jump_to(2);
        queue.remove(2);
        queue.current_started();
        let handed_over = queue.current().unwrap().id;
        queue.jump_to(0);
        assert_eq!(queue.previous().unwrap().id, handed_over);
    }

    #[test]
    fn previous_steps_back_after_shuffle_end() {
        let mut queue = PlayQueue::new();
        queue.set_tracks(tracks(3));
        queue.set_shuffle(true);
        queue.advance();
        let before_last = queue.current().unwrap().id;
        queue.advance();
        assert!(queue.advance().is_none());
        assert!(queue.advance().is_none());

        assert_eq!(queue.previous().unwrap().id, before_last);
    }

    #[test]
    fn shuffle_wrap_skips_ended_track() {
        for count in [2, 3, 5] {
            let mut queue = PlayQueue::new();
            queue.set_tracks(tracks(count));
            queue.jump_to(0);
            queue.set_shuffle(true);
            queue.set_repeat(RepeatMode::All);
            for _ in 1..count {
                queue.advance();
            }
            for _cycle in 0..20 {
                let ended = queue.current().unwrap().id;
                let mut cycle: Vec<_> = (0..count).map(|_| queue.advance().unwrap().id).collect();
                assert_ne!(
                    cycle[0], ended,
                    "{count} tracks replayed {ended} at the wrap"
                );
                cycle.sort_unstable();
                assert_eq!(cycle, (0..count).collect::<Vec<_>>());
            }
        }
    }

    #[test]
    fn repeat_one_stays_on_current_track() {
        let mut queue = PlayQueue::new();
        queue.set_tracks(tracks(3));
        queue.jump_to(1);
        queue.set_repeat(RepeatMode::One);
        assert_eq!(queue.advance().unwrap().id, 1);
        assert_eq!(queue.current_index(), Some(1));
    }

    #[test]
    fn out_of_range_jump_keeps_current() {
        let mut queue = PlayQueue::new();
        queue.set_tracks(tracks(3));
        queue.jump_to(1);
        assert!(queue.jump_to(99).is_none());
        assert_eq!(queue.current().unwrap().id, 1);
        assert_eq!(queue.current_index(), Some(1));
    }

    #[test]
    fn remove_before_current_shifts_index_down() {
        let mut queue = PlayQueue::new();
        queue.set_tracks(tracks(4));
        queue.jump_to(2);
        assert_eq!(queue.remove(0).unwrap().id, 0);
        // Same track stays current (id 2); its index shifts 2 -> 1.
        assert_eq!(queue.current().unwrap().id, 2);
        assert_eq!(queue.current_index(), Some(1));
    }

    #[test]
    fn remove_after_current_keeps_index() {
        let mut queue = PlayQueue::new();
        queue.set_tracks(tracks(4));
        queue.jump_to(1);
        queue.remove(3);
        assert_eq!(queue.current().unwrap().id, 1);
        assert_eq!(queue.current_index(), Some(1));
    }

    #[test]
    fn removing_last_current_clamps_index() {
        let mut queue = PlayQueue::new();
        queue.set_tracks(tracks(3));
        queue.jump_to(2);
        queue.remove(2); // removing the last + current track clamps to new last.
        assert_eq!(queue.current_index(), Some(1));
        assert_eq!(queue.current().unwrap().id, 1);
    }

    #[test]
    fn remove_last_remaining_track_clears_current() {
        let mut queue = PlayQueue::new();
        queue.set_tracks(tracks(1));
        queue.jump_to(0);
        queue.remove(0);
        assert_eq!(queue.current_index(), None);
        assert!(queue.current().is_none());
    }

    #[test]
    fn move_current_track_follows_to_new_position() {
        let mut queue = PlayQueue::new();
        queue.set_tracks(tracks(4));
        queue.jump_to(1);
        queue.move_track(1, 3); // from == current -> index follows to `to`.
        assert_eq!(queue.current_index(), Some(3));
        assert_eq!(queue.current().unwrap().id, 1);
    }

    #[test]
    fn moving_earlier_track_later_decrements() {
        let mut queue = PlayQueue::new();
        queue.set_tracks(tracks(4));
        queue.jump_to(2);
        queue.move_track(0, 3); // from < cur && to >= cur -> cur - 1.
        assert_eq!(queue.current_index(), Some(1));
        assert_eq!(queue.current().unwrap().id, 2);
    }

    #[test]
    fn moving_later_track_earlier_increments() {
        let mut queue = PlayQueue::new();
        queue.set_tracks(tracks(4));
        queue.jump_to(1);
        queue.move_track(3, 0); // from > cur && to <= cur -> cur + 1.
        assert_eq!(queue.current_index(), Some(2));
        assert_eq!(queue.current().unwrap().id, 1);
    }

    #[test]
    fn reorder_keeps_current_track() {
        let mut queue = PlayQueue::new();
        queue.set_tracks(tracks(4));
        queue.jump_to(1);
        assert!(queue.reorder(&[3, 1, 0, 2]));
        let ids: Vec<usize> = queue.tracks().iter().map(|track| track.id).collect();
        assert_eq!(ids, [3, 1, 0, 2]);
        assert_eq!(queue.current().unwrap().id, 1);
        assert!(queue.reorder(&[2, 0, 3, 1]));
        assert_eq!(queue.current().unwrap().id, 1);
        assert_eq!(queue.current_index(), Some(3));
    }

    #[test]
    fn reorder_refuses_non_permutation() {
        let mut queue = PlayQueue::new();
        queue.set_tracks(tracks(3));
        queue.jump_to(2);
        for order in [&[0, 1][..], &[0, 1, 1], &[0, 1, 3], &[0, 1, 2, 3]] {
            assert!(!queue.reorder(order), "{order:?}");
        }
        let ids: Vec<usize> = queue.tracks().iter().map(|track| track.id).collect();
        assert_eq!(ids, [0, 1, 2]);
        assert_eq!(queue.current_index(), Some(2));
    }
}
