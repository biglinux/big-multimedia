use super::*;
use crate::audio::queue_undo::append_new;
use std::collections::HashSet;

impl AudioShell {
    /// Show the saved queue, with the songs queued before it could be read
    /// after its own, and on the first open run the library reads that waited
    /// for the database.
    pub(super) fn restore_queue(
        &mut self,
        restored: queue_persistence::RestoredQueue,
        sender: &ComponentSender<Self>,
    ) {
        // Startup and Retry can both read it: the second would bring back what
        // was removed since the first.
        if let Some(session) = &restored.session
            && !self.queue_persistence.is_loaded()
        {
            self.music_history.follow_on(&session.music.tracks);
            join_saved_queues(
                self.podcast_mode,
                &mut self.queue,
                &mut self.saved_music_queue,
                &mut self.saved_podcast_queue,
                session,
            );
            if self.queue_persistence.status().revision == 0 {
                self.sync_queue_to_panels();
            } else {
                self.commit_queue();
            }
            let paths = self
                .queue
                .tracks()
                .iter()
                // The saved queue holds no genre, year, bitrate or format.
                .filter(|track| track.id == 0)
                .map(|track| track.file_path.clone())
                .collect();
            Self::load_external_metadata(paths, sender);
        }
        if self.db.is_none() {
            self.db = Some(restored.writer.clone());
            self.db_read = restored.reader;
            self.rebuild_library_tree(sender);
            self.refresh_playlist_dialog_entries(sender);
            self.load_radio_stations(sender);
        }
        self.queue_persistence
            .loaded(restored.writer, restored.session.is_some());
    }

    /// Ask whether to give up the saved queue that cannot be read. Until the
    /// person agrees it stays, and no other queue is saved over it.
    pub(super) fn offer_new_queue(&self, sender: &ComponentSender<Self>) {
        let input = sender.input_sender().clone();
        big_relm4_components::feedback::confirm::confirm_destructive(
            self.window().as_ref(),
            &i18n("Start a new queue?"),
            &i18n(
                "The queue saved before still cannot be read. Starting a new one deletes it and saves the songs queued now. Music files, playlists and ratings stay.",
            ),
            &i18n("Start New Queue"),
            &i18n("Cancel"),
            move |start| {
                if start {
                    let _ = input.send(AudioShellInput::StartNewQueue);
                }
            },
        );
    }

    /// After a scan, look up the queued songs that were not in the library.
    pub(super) fn find_imported_songs(&mut self, sender: &ComponentSender<Self>) {
        let paths: HashSet<String> = self
            .queued_tracks_mut()
            .filter(|track| track.id == 0)
            .map(|track| track.file_path.clone())
            .collect();
        let Some(db) = self.deferred_reader().filter(|_| !paths.is_empty()) else {
            return;
        };
        let input = sender.input_sender().clone();
        spawn_db_query(
            db,
            move |conn| {
                paths
                    .iter()
                    .filter_map(|path| queries::get_track_by_path(conn, path).transpose())
                    .collect::<Result<Vec<_>, _>>()
            },
            move |songs| match songs {
                Ok(songs) if songs.is_empty() => {}
                Ok(songs) => {
                    let _ = input.send(AudioShellInput::QueuedSongsImported(songs));
                }
                Err(error) => log::warn!("queued songs not looked up in the library: {error}"),
            },
        );
    }

    /// Make each queued file that `songs` holds that library song.
    pub(super) fn adopt_library_songs(&mut self, songs: Vec<Track>) {
        let songs: std::collections::HashMap<_, _> = songs
            .into_iter()
            .map(|song| (song.file_path.clone(), song))
            .collect();
        for track in self.queued_tracks_mut().filter(|track| track.id == 0) {
            if let Some(song) = songs.get(&track.file_path) {
                track.clone_from(song);
            }
        }
        self.music_history.update(|track| {
            songs
                .get(&track.file_path)
                .filter(|_| track.id == 0)
                .cloned()
        });
        self.commit_queue();
    }

    /// Make the queued songs of the removed records `ids` files outside the
    /// library, which a later scan can import again.
    pub(super) fn forget_records(&mut self, ids: &HashSet<i64>) {
        let outside = |track: &Track| Track {
            id: 0,
            rating: 0,
            play_count: 0,
            last_played: None,
            ..track.clone()
        };
        let mut queued = false;
        for track in self.queued_tracks_mut().filter(|t| ids.contains(&t.id)) {
            *track = outside(track);
            queued = true;
        }
        self.music_history
            .update(|track| ids.contains(&track.id).then(|| outside(track)));
        // A commit without a change would leave an unread queue unsaved.
        if queued {
            self.commit_queue();
        }
    }

    /// Play the queue's current entry, on the TV while it has the transport.
    pub(super) fn play_current(&mut self) {
        let status = self.status_for_chosen();
        self.play_current_as(status);
    }

    /// Show the queue's current entry as what plays: mpv went on to it alone.
    pub(super) fn show_opened_by_mpv(&mut self) {
        self.start_current(PlaybackStatus::Playing, false);
    }

    pub(super) fn play_current_as(&mut self, status: PlaybackStatus) {
        self.start_current(status, true);
    }

    fn start_current(&mut self, status: PlaybackStatus, loads: bool) {
        if status != PlaybackStatus::Stopped && self.report_missing_engine() {
            return;
        }
        let Some(path) = self.queue.current().map(|track| track.file_path.clone()) else {
            return;
        };
        if status != PlaybackStatus::Stopped {
            self.queue.current_started();
        }
        self.stop_radio_recording();
        self.beside_queue = None;
        self.mpris_state.invalidate();
        self.current_file.clone_from(&path);
        if self.is_stream {
            self.is_stream = false;
            self.playback_bar
                .emit(AudioPlaybackBarInput::SetLive(false));
            if let Some(mpv) = &self.mpv {
                mpv.set_speed(self.chosen_speed);
            }
            self.radio.emit(RadioPanelInput::NowPlayingChanged {
                url: String::new(),
                is_stream: false,
            });
        }
        self.is_playing = status == PlaybackStatus::Playing;
        if status == PlaybackStatus::Stopped {
            // Select the next item without starting decoder/audio output.
            self.mpris_state.selected();
            *self
                .mpris_state
                .status
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = status;
            *self
                .mpris_state
                .position
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = 0.0;
        } else if loads && let Some(mpv) = &self.mpv {
            // Either queue mixes files the person opened with list entries;
            // a feed's entries were checked as a network list when parsed.
            let profile = if self.podcast_mode {
                AudioCacheProfile::Podcast
            } else {
                AudioCacheProfile::Music
            };
            mpv.load_audio_paused(
                &path,
                TargetSource::List(ListOrigin::LocalFile),
                profile,
                status == PlaybackStatus::Paused,
            );
        }
        if status == PlaybackStatus::Playing
            && let Some(title) = self
                .queue
                .current()
                .map(|track| track.display_title().into_owned())
        {
            self.announce_now_playing(&title);
        }
        self.sync_now_playing();
    }

    pub(super) fn save_queue_to_db(&self) {
        use crate::db::queries_advanced::{QueueSession, SavedQueue};
        let active = SavedQueue {
            tracks: self.queue.tracks().to_vec(),
            current: self.queue.current_index(),
        };
        let stashed = |queue: &Option<(Vec<Track>, Option<usize>)>| {
            queue
                .as_ref()
                .map_or_default(|(tracks, current)| SavedQueue {
                    tracks: tracks.clone(),
                    current: *current,
                })
        };
        let session = if self.podcast_mode {
            QueueSession {
                music: stashed(&self.saved_music_queue),
                podcasts: active,
            }
        } else {
            QueueSession {
                music: active,
                podcasts: stashed(&self.saved_podcast_queue),
            }
        };
        self.queue_persistence.replace(session);
    }

    /// Save which track is current, after a change that left both queues' tracks
    /// as they were.
    pub(super) fn save_queue_position(&self) {
        let active = self.queue.current_index();
        let stashed = |queue: &Option<StashedQueue>| queue.as_ref().and_then(|(_, at)| *at);
        let (music, podcasts) = if self.podcast_mode {
            (stashed(&self.saved_music_queue), active)
        } else {
            (active, stashed(&self.saved_podcast_queue))
        };
        if !self.queue_persistence.reposition(music, podcasts) {
            self.save_queue_to_db();
        }
    }

    /// Push the queue to the panels and persist it. Call after any track-set
    /// mutation (add / remove / reorder / clear / dedupe / set).
    pub(super) fn commit_queue(&self) {
        self.sync_queue_to_panels();
        self.save_queue_to_db();
    }

    /// Whether a song added to the queue starts at once: nothing is loaded, or
    /// it was stopped. A paused song waits for the person, and so does one on
    /// the TV.
    pub(super) fn is_idle(&self) -> bool {
        if self.tv_session.receiver().is_some() {
            return false;
        }
        let status = *self
            .mpris_state
            .status
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        is_idle(&self.current_file, self.is_playing, status)
    }

    /// Append a node's tracks to the queue, starting playback from the first new
    /// one when idle (the Music-tab activate-to-enqueue behavior) or `play_now`.
    pub(super) fn enqueue_tracks(&mut self, tracks: Vec<Track>, play_now: bool) {
        if tracks.is_empty() {
            return;
        }
        self.leave_podcast_mode();
        self.snapshot_queue();
        let start = self.queue.len();
        for track in tracks {
            self.queue.add_track(track);
        }
        if play_now || self.is_idle() {
            self.queue.jump_to(start);
            self.play_current();
        }
        self.commit_queue();
    }

    /// Put the music queue back before songs join the list, so they never land
    /// among podcast episodes. A playing episode keeps playing until something
    /// else starts. True when the queue changed.
    pub(super) fn leave_podcast_mode(&mut self) -> bool {
        let loaded = self.loaded_track().cloned();
        let left = restore_music_queue(
            &mut self.podcast_mode,
            &mut self.queue,
            &mut self.saved_music_queue,
            &mut self.saved_podcast_queue,
        );
        if left && !self.is_stream && !self.current_file.is_empty() {
            self.beside_queue = loaded.map(|track| BesideQueue {
                track,
                after_current: false,
            });
        }
        left
    }

    /// The tracks of both queues, and the one beside them.
    pub(super) fn queued_tracks_mut(&mut self) -> impl Iterator<Item = &mut Track> {
        let stashed = [&mut self.saved_music_queue, &mut self.saved_podcast_queue];
        self.queue
            .tracks_mut()
            .iter_mut()
            .chain(stashed.into_iter().flatten().flat_map(|(tracks, _)| tracks))
            .chain(self.beside_queue.iter_mut().map(|beside| &mut beside.track))
    }

    /// The track the player has loaded, one beside the queue included.
    pub(super) fn loaded_track(&self) -> Option<&Track> {
        loaded_track(&self.queue, self.beside_queue.as_ref())
    }

    /// Keep showing the loaded song after [`remove_rows`] took it out of the
    /// queue as `removed`: it plays on, and the queue goes on from its place.
    pub(super) fn keep_loaded_beside(&mut self, removed: Option<BesideQueue>) {
        let Some(removed) = removed else {
            return;
        };
        if let Some(beside) = &mut self.beside_queue {
            // What went is the neighbor that marked the loaded track's place.
            beside.after_current = removed.after_current;
        } else if !self.is_stream && !self.is_idle() {
            self.beside_queue = Some(removed);
        }
    }

    /// Whether the queue's current entry plays after the loaded track, as
    /// after a station.
    pub(super) fn hands_over_to_current(&self) -> bool {
        self.is_stream
            || self
                .beside_queue
                .as_ref()
                .is_some_and(|beside| !beside.after_current)
    }

    /// Move the queue past the loaded file; false when there is nothing to
    /// move to, and what plays keeps playing.
    pub(super) fn step_forward(&mut self) -> bool {
        let hands_over = self.hands_over_to_current();
        let moved = if self.beside_queue.is_some() {
            // The entry a removed song leaves current had its turn before it.
            self.without_repeat_one(|shell| step_forward(&mut shell.queue, hands_over))
        } else {
            step_forward(&mut self.queue, hands_over)
        };
        if moved {
            self.beside_queue = None;
        }
        moved
    }

    /// [`Self::step_forward`] for a person's Next.
    pub(super) fn skip_forward(&mut self) -> bool {
        self.without_repeat_one(Self::step_forward)
    }

    /// Repeat as a person chose, on the bar too, and keep it for the next start.
    pub(super) fn set_repeat(&mut self, repeat: RepeatMode) {
        self.queue.set_repeat(repeat);
        self.playback_bar
            .emit(AudioPlaybackBarInput::SetRepeat(repeat));
        let mode = match repeat {
            RepeatMode::None => "no",
            RepeatMode::One => "file",
            RepeatMode::All => "playlist",
        };
        let _ = self.settings.put_string(keys::LOOP_MODE, mode);
    }

    /// Shuffle or not, as [`Self::set_repeat`] does.
    pub(super) fn set_shuffle(&mut self, shuffle: bool) {
        self.queue.set_shuffle(shuffle);
        self.playback_bar
            .emit(AudioPlaybackBarInput::SetShuffleActive(shuffle));
        let _ = self.settings.put_bool(keys::PLAYLIST_SHUFFLE, shuffle);
    }

    /// Run `step` as if no song repeated: repeat-one is for a song that ends,
    /// not for a person who asks for the next.
    pub(super) fn without_repeat_one<T>(&mut self, step: impl FnOnce(&mut Self) -> T) -> T {
        let repeat = self.queue.repeat();
        if repeat == RepeatMode::One {
            self.queue.set_repeat(RepeatMode::None);
        }
        let moved = step(self);
        self.queue.set_repeat(repeat);
        moved
    }

    /// Move the queue to the entry before the loaded file; false when the
    /// queue is empty.
    pub(super) fn step_backward(&mut self) -> bool {
        let moved = match &self.beside_queue {
            Some(beside) if beside.after_current => self.queue.current().is_some(),
            _ => self.queue.previous().is_some(),
        };
        if moved {
            self.beside_queue = None;
        }
        moved
    }

    /// Record the pre-edit queue snapshot. Call before a user-initiated queue
    /// mutation (add / remove / reorder / sort / clear / dedupe).
    pub(super) fn snapshot_queue(&mut self) {
        let history = if self.podcast_mode {
            &mut self.podcast_history
        } else {
            &mut self.music_history
        };
        history.snapshot(self.queue.tracks());
    }

    /// The history of the queue that plays.
    pub(super) fn history(&mut self) -> &mut QueueHistory {
        if self.podcast_mode {
            &mut self.podcast_history
        } else {
            &mut self.music_history
        }
    }

    pub(super) fn cancel_pending_opens(&mut self) {
        self.pending_opens.clear();
        self.open_generation = self.open_generation.wrapping_add(1);
    }

    /// Append files opened from the desktop / CLI as external queue tracks
    /// (playlists are expanded) and play from the first new entry.
    pub(super) fn open_paths(&mut self, paths: Vec<String>, sender: &ComponentSender<Self>) {
        self.pending_opens.push_back(paths);
        if self.queue_ready && self.pending_opens.len() == 1 {
            self.resolve_next_open(sender);
        }
    }

    pub(super) fn resolve_next_open(&mut self, sender: &ComponentSender<Self>) {
        let Some(paths) = self.pending_opens.front().cloned() else {
            return;
        };
        self.open_generation = self.open_generation.wrapping_add(1);
        let generation = self.open_generation;
        let input = sender.input_sender().clone();
        spawn_blocking_result(
            move || {
                let mut resolved = Vec::new();
                let mut failed = false;
                let mut unreachable = false;
                let mut truncated = false;
                let mut skipped = 0;
                for path in paths {
                    use crate::media::playlist;
                    let remote = playlist::is_playlist_address(&path);
                    let list = if remote {
                        playlist::fetch_playlist(&path)
                    } else if !is_stream_uri(&path) && playlist::is_playlist_file(&path) {
                        playlist::parse_playlist_file(&big_media_engines::url::media_path(&path))
                    } else {
                        resolved.push(PlaylistItem::new(path));
                        continue;
                    };
                    match list {
                        Ok(list) => {
                            truncated |= list.truncated;
                            skipped += list.skipped;
                            resolved.extend(list.entries);
                        }
                        Err(error) if remote => {
                            log::warn!("playlist address: {error}");
                            unreachable = true;
                        }
                        Err(_) => failed = true,
                    }
                }
                (resolved, failed, unreachable, truncated, skipped)
            },
            move |(items, failed, unreachable, truncated, skipped)| {
                let _ = input.send(AudioShellInput::OpenPathsResolved {
                    generation,
                    items,
                    failed,
                    unreachable,
                    truncated,
                    skipped,
                });
            },
        );
    }

    pub(super) fn append_opened(
        &mut self,
        items: Vec<PlaylistItem>,
        sender: &ComponentSender<Self>,
    ) {
        // What a list says of a stream, which holds no tags to read.
        let mut listed = std::collections::HashMap::new();
        let mut resolved = Vec::with_capacity(items.len());
        for item in items {
            resolved.push(item.address.clone());
            if is_stream_uri(&item.address) {
                listed.entry(item.address.clone()).or_insert(item);
            }
        }
        if resolved.is_empty() {
            return;
        }
        let left_podcasts = self.leave_podcast_mode();
        let queued: Vec<&str> = self
            .queue
            .tracks()
            .iter()
            .map(|track| track.file_path.as_str())
            .collect();
        let (added, target) = plan_open(&queued, &resolved);
        let Some(target) = target else {
            return;
        };
        if !added.is_empty() {
            self.snapshot_queue();
            for path in &added {
                let item = listed.remove(path).unwrap_or_default();
                self.queue.add_track(Track {
                    duration_secs: item.seconds.unwrap_or_default(),
                    ..Track::new_external_path_with_title(path.clone(), item.title)
                });
            }
        }
        // Opening the file that is already playing leaves it playing.
        let already_playing = self.queue.current_index() == Some(target)
            && self.current_file == resolved[0]
            && self.is_playing;
        if !already_playing {
            self.queue.jump_to(target);
            self.play_current();
        }
        if !added.is_empty() || left_podcasts {
            self.commit_queue();
        }
        self.sync_current_to_panels();
        if !added.is_empty() {
            Self::load_external_metadata(added, sender);
        }
    }

    /// Restore the previous queue snapshot (Ctrl+Z).
    pub(super) fn undo_queue(&mut self, sender: &ComponentSender<Self>) {
        let current = self.queue.tracks().to_vec();
        if let Some(previous) = self.history().undo(&current) {
            self.restore_queue_snapshot(previous, sender);
        }
    }

    /// Re-apply the last undone queue edit (Ctrl+Shift+Z / Ctrl+Y).
    pub(super) fn redo_queue(&mut self, sender: &ComponentSender<Self>) {
        let current = self.queue.tracks().to_vec();
        if let Some(next) = self.history().redo(&current) {
            self.restore_queue_snapshot(next, sender);
        }
    }

    fn restore_queue_snapshot(&mut self, tracks: Vec<Track>, sender: &ComponentSender<Self>) {
        self.cancel_pending_opens();
        let selected = tracks
            .iter()
            .position(|track| track.file_path == self.current_file);
        let cursor = self.queue.current().map(|track| track.file_path.clone());
        let status = *self
            .mpris_state
            .status
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.queue.set_tracks(tracks);
        if let Some(index) = selected {
            self.queue.jump_to(index);
            self.beside_queue = None;
        } else if !self.is_stream && !self.current_file.is_empty() && self.beside_queue.is_none() {
            if self.queue.is_empty() {
                self.handle_mpris_command(MprisCommand::Stop, sender);
                self.current_file.clear();
                self.now_playing_gen = self.now_playing_gen.wrapping_add(1);
                self.sync_now_playing_card();
            } else {
                self.play_current_as(status);
            }
        } else if let Some(index) = cursor.and_then(|path| {
            self.queue
                .tracks()
                .iter()
                .position(|track| track.file_path == path)
        }) {
            // The song a station or a track beside the queue hands over to.
            self.queue.jump_to(index);
        }
        self.commit_queue();
    }
}

/// `status` still reads `Stopped` while the first song after a stop loads;
/// `is_playing` is already true then.
fn is_idle(loaded: &str, is_playing: bool, status: PlaybackStatus) -> bool {
    loaded.is_empty() || (!is_playing && status == PlaybackStatus::Stopped)
}

/// What opening `resolved` does to a queue holding `queued`: the paths to
/// append, each once and only if the queue lacks it, and the index to play,
/// the first opened path wherever it now sits. Opening a file twice used to
/// queue it twice.
fn plan_open(queued: &[&str], resolved: &[String]) -> (Vec<String>, Option<usize>) {
    let mut seen: HashSet<&str> = queued.iter().copied().collect();
    let added: Vec<String> = resolved
        .iter()
        .filter(|path| seen.insert(path))
        .cloned()
        .collect();
    let target = resolved.first().map(|first| {
        queued
            .iter()
            .position(|queued| *queued == first)
            .unwrap_or_else(|| {
                queued.len() + added.iter().position(|path| path == first).unwrap_or(0)
            })
    });
    (added, target)
}

/// A queue set aside while the other one plays, with its playing index.
type StashedQueue = (Vec<Track>, Option<usize>);

/// Join the queues of `session` with those filled before it could be read, as
/// if it had been there first: songs opened meanwhile come after the saved
/// ones and stay current, while a feed played meanwhile replaces the saved
/// episodes.
fn join_saved_queues(
    podcast_mode: bool,
    queue: &mut PlayQueue,
    saved_music: &mut Option<StashedQueue>,
    saved_podcast: &mut Option<StashedQueue>,
    session: &crate::db::queries_advanced::QueueSession,
) {
    let live = stash(queue);
    let (songs, episodes) = if podcast_mode {
        (saved_music.take().unwrap_or_default(), live)
    } else {
        (live, saved_podcast.take().unwrap_or_default())
    };
    let music = join_songs(&session.music, songs);
    let podcasts = if episodes.0.is_empty() {
        (session.podcasts.tracks.clone(), session.podcasts.current)
    } else {
        episodes
    };
    let (tracks, current) = if podcast_mode {
        *saved_music = Some(music);
        podcasts
    } else {
        *saved_podcast = Some(podcasts);
        music
    };
    queue.set_tracks(tracks);
    if let Some(index) = current {
        queue.jump_to(index);
    }
}

/// The songs of `saved`, then those of `live` it lacks. The current one is
/// that of `live`, if it has one.
fn join_songs(
    saved: &crate::db::queries_advanced::SavedQueue,
    (live, live_current): StashedQueue,
) -> StashedQueue {
    let playing = live_current.and_then(|index| Some(live.get(index)?.file_path.clone()));
    let tracks = append_new(saved.tracks.clone(), live);
    let current = playing.map_or(saved.current, |playing| {
        tracks.iter().position(|track| track.file_path == playing)
    });
    (tracks, current)
}

fn stash(queue: &PlayQueue) -> StashedQueue {
    (queue.tracks().to_vec(), queue.current_index())
}

/// The feed's episodes as tracks numbered from 1, with ids counting down from
/// -1 so none matches a library track, whose database ids are positive.
pub(super) fn podcast_episode_tracks(
    feed_title: &str,
    episodes: Vec<(String, String)>,
) -> Vec<Track> {
    episodes
        .into_iter()
        .zip(1..)
        .map(|((audio_url, episode_title), number)| {
            Track::new_podcast_episode(
                -i64::from(number),
                audio_url,
                episode_title,
                feed_title,
                number,
            )
        })
        .collect()
}

/// Plays `episodes` from the first one, stashing the music queue unless
/// podcasts already play.
pub(super) fn start_podcast_queue(
    podcast_mode: &mut bool,
    queue: &mut PlayQueue,
    saved_music: &mut Option<StashedQueue>,
    episodes: Vec<Track>,
) {
    if !*podcast_mode {
        *saved_music = Some(stash(queue));
    }
    *podcast_mode = true;
    queue.set_tracks(episodes);
    queue.jump_to(0);
}

/// Swaps the playing queue with the stashed one when the `tab` switch crosses
/// between music and podcasts; true when `queue` changed.
pub(super) fn swap_queue_for_tab(
    tab: &str,
    podcast_mode: &mut bool,
    queue: &mut PlayQueue,
    saved_music: &mut Option<StashedQueue>,
    saved_podcast: &mut Option<StashedQueue>,
) -> bool {
    let (tracks, current) = if tab == "podcast" {
        if *podcast_mode {
            return false;
        }
        let Some(podcasts) = saved_podcast.take() else {
            return false;
        };
        *saved_music = Some(stash(queue));
        *podcast_mode = true;
        podcasts
    } else {
        if !*podcast_mode {
            return false;
        }
        *saved_podcast = Some(stash(queue));
        *podcast_mode = false;
        let Some(music) = saved_music.take() else {
            return false;
        };
        music
    };
    queue.set_tracks(tracks);
    if let Some(index) = current {
        queue.jump_to(index);
    }
    true
}

/// Stashes the podcast queue and puts the music one back, when podcasts fill
/// `queue`; true when it did.
fn restore_music_queue(
    podcast_mode: &mut bool,
    queue: &mut PlayQueue,
    saved_music: &mut Option<StashedQueue>,
    saved_podcast: &mut Option<StashedQueue>,
) -> bool {
    if !*podcast_mode {
        return false;
    }
    *saved_podcast = Some(stash(queue));
    *podcast_mode = false;
    let (tracks, current) = saved_music.take().unwrap_or_default();
    queue.set_tracks(tracks);
    if let Some(index) = current {
        queue.jump_to(index);
    }
    true
}

/// What the transport holds once a tab switch put the other queue on screen.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum LoadedAfterSwap {
    /// The visible queue's current entry is the loaded file.
    Keep,
    /// Unload, then select the visible queue's current entry without playing it.
    Select,
    /// Unload; the visible queue is empty.
    Clear,
}

/// The transport follows the visible queue: the player keeps `loaded` (empty
/// when nothing is) only while `queue` shows it as current.
pub(super) fn loaded_after_swap(queue: &PlayQueue, loaded: &str) -> LoadedAfterSwap {
    match queue.current() {
        Some(track) if track.file_path == loaded => LoadedAfterSwap::Keep,
        Some(_) => LoadedAfterSwap::Select,
        None => LoadedAfterSwap::Clear,
    }
}

/// The loaded track while it is not the queue's current entry: an episode that
/// plays on after songs replaced its queue, or a song taken out of the queue.
pub(super) struct BesideQueue {
    pub(super) track: Track,
    /// The current entry came before the track and nothing after it, so an
    /// entry added since plays next. Otherwise the current one does.
    after_current: bool,
}

/// Take `rows` out of `queue`, in any order and each once; the current entry
/// if it was among them.
pub(super) fn remove_rows(queue: &mut PlayQueue, mut rows: Vec<usize>) -> Option<BesideQueue> {
    let len = queue.len();
    // Highest first, so each row still names its track.
    rows.sort_unstable_by(|a, b| b.cmp(a));
    rows.dedup();
    rows.retain(|row| *row < len);
    let removed = queue
        .current_index()
        .filter(|current| rows.contains(current))
        .and_then(|current| {
            Some(BesideQueue {
                track: queue.tracks().get(current)?.clone(),
                // Every row from the last down to the current one goes.
                after_current: rows.len() < len && rows.get(len - 1 - current) == Some(&current),
            })
        });
    if rows.len() == len {
        queue.clear();
    } else {
        for row in rows {
            queue.remove(row);
        }
    }
    removed
}

/// The track the player has loaded: `queue`'s current one, or the one beside it.
fn loaded_track<'a>(queue: &'a PlayQueue, beside: Option<&'a BesideQueue>) -> Option<&'a Track> {
    beside.map_or_else(|| queue.current(), |beside| Some(&beside.track))
}

/// Move `queue` past the loaded file: to the current song when that one
/// `hands_over` to it, else to the entry after it. False when there is none.
fn step_forward(queue: &mut PlayQueue, hands_over: bool) -> bool {
    if hands_over {
        queue.current().is_some()
    } else {
        queue.advance().is_some()
    }
}

#[cfg(test)]
mod podcast_queue_tests {
    use super::*;

    fn titles(queue: &PlayQueue) -> Vec<&str> {
        queue
            .tracks()
            .iter()
            .map(|track| track.title.as_deref().unwrap_or_default())
            .collect()
    }

    /// Songs A, B and C with C playing.
    fn music_queue() -> PlayQueue {
        let mut queue = PlayQueue::new();
        for title in ["Song A", "Song B", "Song C"] {
            let mut track = Track::new_external_path(format!("/music/{title}.mp3"));
            track.title = Some(title.to_string());
            queue.add_track(track);
        }
        queue.jump_to(2);
        queue
    }

    fn episodes(count: usize) -> Vec<(String, String)> {
        (0..count)
            .map(|index| {
                (
                    format!("https://feed/{index}.mp3"),
                    format!("Episode {index}"),
                )
            })
            .collect()
    }

    #[test]
    fn episode_ids_negative_and_unique() {
        let tracks = podcast_episode_tracks("Feed", episodes(50));
        let mut ids: Vec<i64> = tracks.iter().map(|track| track.id).collect();
        assert!(ids.iter().all(|id| *id < 0), "{ids:?}");
        let numbers: Vec<Option<i32>> = tracks.iter().map(|track| track.track_number).collect();
        assert_eq!(numbers, (1..=50).map(Some).collect::<Vec<_>>());
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 50);
    }

    /// A feed played before the saved queue was read keeps its episodes, and
    /// the saved music waits in the stash instead of being saved over.
    #[test]
    fn early_feed_keeps_saved_music() {
        use crate::db::queries_advanced::{QueueSession, SavedQueue};
        let session = QueueSession {
            music: SavedQueue {
                tracks: music_queue().tracks().to_vec(),
                current: Some(2),
            },
            podcasts: SavedQueue::default(),
        };
        let mut podcast_mode = false;
        let mut queue = PlayQueue::new();
        let (mut saved_music, mut saved_podcast) = (None, None);
        start_podcast_queue(
            &mut podcast_mode,
            &mut queue,
            &mut saved_music,
            podcast_episode_tracks("Feed", episodes(2)),
        );
        join_saved_queues(
            podcast_mode,
            &mut queue,
            &mut saved_music,
            &mut saved_podcast,
            &session,
        );
        assert_eq!(titles(&queue), ["Episode 0", "Episode 1"]);
        let (music, current) = saved_music.unwrap();
        assert_eq!(music.len(), 3);
        assert_eq!(current, Some(2));
        assert_eq!(saved_podcast, None);
    }

    #[test]
    fn tab_switches_restore_each_queue() {
        let mut queue = music_queue();
        let (mut podcast_mode, mut saved_music, mut saved_podcast) = (false, None, None);

        start_podcast_queue(
            &mut podcast_mode,
            &mut queue,
            &mut saved_music,
            podcast_episode_tracks("Feed", episodes(3)),
        );
        queue.jump_to(1);

        let mut switch = |tab: &str, queue: &mut PlayQueue| {
            swap_queue_for_tab(
                tab,
                &mut podcast_mode,
                queue,
                &mut saved_music,
                &mut saved_podcast,
            )
        };
        assert!(switch("music", &mut queue));
        assert_eq!(titles(&queue), ["Song A", "Song B", "Song C"]);
        assert_eq!(queue.current_index(), Some(2));
        assert!(!switch("radio", &mut queue));

        assert!(switch("podcast", &mut queue));
        assert_eq!(titles(&queue), ["Episode 0", "Episode 1", "Episode 2"]);
        assert_eq!(queue.current_index(), Some(1));
        assert!(!switch("podcast", &mut queue));

        assert!(switch("music", &mut queue));
        assert_eq!(titles(&queue), ["Song A", "Song B", "Song C"]);
        assert_eq!(queue.current_index(), Some(2));
    }

    #[test]
    fn songs_put_the_music_queue_back() {
        let mut queue = music_queue();
        queue.jump_to(2);
        let (mut podcast_mode, mut saved_music, mut saved_podcast) = (false, None, None);
        assert!(!restore_music_queue(
            &mut podcast_mode,
            &mut queue,
            &mut saved_music,
            &mut saved_podcast,
        ));
        assert_eq!(titles(&queue), ["Song A", "Song B", "Song C"]);
        assert!(saved_podcast.is_none());

        start_podcast_queue(
            &mut podcast_mode,
            &mut queue,
            &mut saved_music,
            podcast_episode_tracks("Feed", episodes(3)),
        );
        queue.jump_to(1);
        assert!(restore_music_queue(
            &mut podcast_mode,
            &mut queue,
            &mut saved_music,
            &mut saved_podcast,
        ));
        assert!(!podcast_mode);
        assert_eq!(titles(&queue), ["Song A", "Song B", "Song C"]);
        assert_eq!(queue.current_index(), Some(2));
        let (episodes, current) = saved_podcast.expect("podcast queue stashed");
        assert_eq!(episodes.len(), 3);
        assert_eq!(current, Some(1));
    }

    /// Guards: regression: a song queued while an episode plays starts when
    /// the episode ends, and MPRIS names the episode until then.
    #[test]
    fn queued_song_follows_playing_episode() {
        let (mut podcast_mode, mut saved_music, mut saved_podcast) = (false, None, None);
        let mut queue = PlayQueue::new();
        start_podcast_queue(
            &mut podcast_mode,
            &mut queue,
            &mut saved_music,
            podcast_episode_tracks("Feed", episodes(2)),
        );
        let episode = BesideQueue {
            track: queue.current().unwrap().clone(),
            after_current: false,
        };
        assert!(restore_music_queue(
            &mut podcast_mode,
            &mut queue,
            &mut saved_music,
            &mut saved_podcast,
        ));
        queue.add_track(Track::new_external_path("/music/C.mp3".to_string()));
        let loaded = loaded_track(&queue, Some(&episode));
        assert_eq!(
            loaded.map(|track| track.file_path.as_str()),
            Some("https://feed/0.mp3")
        );
        assert!(step_forward(&mut queue, true));
        assert_eq!(
            queue.current().map(|track| track.file_path.as_str()),
            Some("/music/C.mp3")
        );
        assert!(!step_forward(&mut queue, false));
    }

    /// Songs A, B and C with one playing: what is current once some are
    /// removed, and whether the removed song came after it.
    #[test]
    fn removed_song_keeps_its_place() {
        let cases: [(usize, &[usize], Option<&str>, Option<bool>); 7] = [
            (0, &[0], Some("Song B"), Some(false)),
            (1, &[2, 1, 1], Some("Song A"), Some(true)),
            (2, &[2], Some("Song B"), Some(true)),
            (2, &[0, 2], Some("Song B"), Some(true)),
            (1, &[0, 1], Some("Song C"), Some(false)),
            (2, &[0, 9], Some("Song C"), None),
            (1, &[0, 1, 2], None, Some(false)),
        ];
        for (playing, rows, current, after_current) in cases {
            let mut queue = music_queue();
            queue.jump_to(playing);
            let removed = remove_rows(&mut queue, rows.to_vec());
            let title = queue.current().and_then(|track| track.title.as_deref());
            assert_eq!(title, current, "{playing} playing, {rows:?} removed");
            assert_eq!(
                removed.map(|removed| removed.after_current),
                after_current,
                "{playing} playing, {rows:?} removed"
            );
        }
    }

    /// A restored session stashes the podcast queue even when it is empty.
    #[test]
    fn transport_follows_the_queue_each_tab_shows() {
        let mut queue = music_queue();
        let song = "/music/Song C.mp3";
        let (mut podcast_mode, mut saved_music) = (false, None);
        let mut saved_podcast = Some((Vec::new(), None));
        let mut switch = |tab: &str, queue: &mut PlayQueue| {
            swap_queue_for_tab(
                tab,
                &mut podcast_mode,
                queue,
                &mut saved_music,
                &mut saved_podcast,
            )
        };

        assert!(switch("podcast", &mut queue));
        assert!(queue.is_empty());
        assert_eq!(loaded_after_swap(&queue, song), LoadedAfterSwap::Clear);

        assert!(switch("music", &mut queue));
        assert_eq!(titles(&queue), ["Song A", "Song B", "Song C"]);
        assert_eq!(loaded_after_swap(&queue, ""), LoadedAfterSwap::Select);
        assert_eq!(loaded_after_swap(&queue, song), LoadedAfterSwap::Keep);

        queue.set_tracks(podcast_episode_tracks("Feed", episodes(2)));
        assert_eq!(loaded_after_swap(&queue, song), LoadedAfterSwap::Select);
    }
}

#[cfg(test)]
mod open_tests {
    use super::{PlaybackStatus, is_idle, plan_open};

    fn paths(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    #[test]
    fn added_song_starts_only_when_idle() {
        use PlaybackStatus::{Paused, Playing, Stopped};
        assert!(is_idle("", false, Stopped));
        assert!(is_idle("/a.mp3", false, Stopped));
        assert!(!is_idle("/a.mp3", true, Playing));
        assert!(!is_idle("/a.mp3", false, Paused));
        assert!(!is_idle("/a.mp3", true, Stopped), "still loading");
    }

    #[test]
    fn queued_file_plays_in_place() {
        let (added, target) = plan_open(&["/a.mp3", "/b.mp3"], &paths(&["/b.mp3"]));
        assert_eq!(added, Vec::<String>::new());
        assert_eq!(target, Some(1));
    }

    #[test]
    fn new_files_append_once_play_first() {
        let (added, target) = plan_open(
            &["/a.mp3"],
            &paths(&["/c.mp3", "/a.mp3", "/c.mp3", "/d.mp3"]),
        );
        assert_eq!(added, paths(&["/c.mp3", "/d.mp3"]));
        assert_eq!(target, Some(1));
    }

    #[test]
    fn opening_nothing_does_nothing() {
        assert_eq!(plan_open(&["/a.mp3"], &[]), (Vec::new(), None));
    }
}
