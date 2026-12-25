use super::queue_state::{
    LoadedAfterSwap, loaded_after_swap, podcast_episode_tracks, start_podcast_queue,
    swap_queue_for_tab,
};
use super::*;
use big_media_widgets::layout::dialog_footer::{BigDialogFooter, BigDialogFooterSpec};
use big_relm4_components::layout::dialog_page::BigDialogPage;
use std::time::{Duration, Instant};

impl AudioShell {
    pub(super) fn handle_files(&mut self, out: FileBrowserOutput, sender: &ComponentSender<Self>) {
        match out {
            FileBrowserOutput::PlayFile { path, .. } => {
                self.resolve_and_insert(self.queue.len(), vec![path], sender);
            }
            FileBrowserOutput::ScanFolder(path) => self.scan_folder(path, sender),
        }
    }

    /// Watch `folder` from here on, then scan it, once a running scan ends.
    pub(super) fn scan_folder(&self, folder: String, sender: &ComponentSender<Self>) {
        let Some(db) = self.writer() else {
            return;
        };
        let input = sender.input_sender().clone();
        spawn_db_query(
            db,
            move |conn| (queries::add_watch_folder(conn, &folder), folder),
            move |(added, folder)| {
                if let Err(error) = &added {
                    log::warn!("{folder} could not be watched: {error}");
                }
                let saved = added.is_ok();
                let _ = input.send(AudioShellInput::FolderWatched { folder, saved });
            },
        );
    }

    pub(super) fn folder_watched(
        &mut self,
        folder: String,
        saved: bool,
        sender: &ComponentSender<Self>,
    ) {
        if !saved {
            self.notify(&i18n("The folder could not be added. Try again."));
            return;
        }
        if self.scan_running() {
            self.notify(&folder_waits_text());
            self.folders_waiting.push(folder);
            return;
        }
        self.start_library_scan(Some(vec![folder]), sender);
    }

    fn scan_running(&self) -> bool {
        let slot = self.scan_slot.0.borrow();
        slot.as_ref()
            .is_some_and(|control| !control.finished.load(Ordering::Acquire))
    }

    /// Scan `folders`, or every watched one.
    fn start_library_scan(&mut self, folders: Option<Vec<String>>, sender: &ComponentSender<Self>) {
        let Some(db) = self.writer() else {
            return;
        };
        let Some(admission) = library_scan_engine::ScanAdmission::reserve() else {
            self.notify(&i18n(
                "Library scanning is busy. Try again after another scan finishes.",
            ));
            return;
        };
        let control = Arc::new(library_scan_engine::ScanControl::default());
        *self.scan_slot.0.borrow_mut() = Some(control.clone());
        if let Some(parent) = self.window() {
            super::super::scan_progress::show_if_it_lasts(&parent, control.clone());
        }
        self.set_bar_status(i18n("Scanning library…"));
        let worker_control = control.clone();
        let input = sender.input_sender().clone();
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || {
                let _admission = admission;
                let folders = match folders {
                    Some(folders) => folders,
                    None => library_scan_engine::watch_folder_paths_cancellable(
                        &db,
                        &worker_control.cancelled,
                    )?,
                };
                library_scan_engine::scan_folders(&db, &folders, &worker_control)
            })
            .await;
            if !matches!(result, Ok(Ok(()))) && !control.cancelled.load(Ordering::Acquire) {
                control.failed.store(true, Ordering::Release);
            }
            control.finished.store(true, Ordering::Release);
            let _ = input.send(AudioShellInput::LibraryScanFinished(control));
        });
    }

    /// Show what the scan changed, and what it left out if its window was
    /// closed meanwhile.
    pub(super) fn library_scan_finished(
        &mut self,
        control: &Arc<library_scan_engine::ScanControl>,
        sender: &ComponentSender<Self>,
    ) {
        let current = self
            .scan_slot
            .0
            .borrow()
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, control));
        self.apply_file_tags(control.take_retagged(), sender);
        self.find_imported_songs(sender);
        self.rebuild_library_tree(sender);
        // An import changes which tracks a playlist can offer, so the open
        // dialog goes stale exactly as it does after a folder's removal.
        self.refresh_playlist_dialog_entries(sender);
        let problems = control.problems();
        if control.in_background.load(Ordering::Acquire)
            && let Some(message) = super::super::scan_progress::problems_text(&problems)
            && let Some(window) = self.window()
        {
            let window = window.downgrade();
            let control = control.clone();
            self.notice.show_action(&message, &i18n("Show"), move || {
                if let Some(window) = window.upgrade() {
                    super::super::scan_progress::show(&window, control);
                }
            });
        } else if let missing @ 1.. = control.missing.load(Ordering::Acquire) {
            let input = sender.input_sender().clone();
            self.notice
                .show_action(&missing_songs_text(missing), &i18n("Review"), move || {
                    let _ = input.send(AudioShellInput::Library(
                        LibraryPanelOutput::ReviewUnavailable,
                    ));
                });
        }
        // A scan started since then has the bar, and the waiting folders.
        if !current {
            return;
        }
        self.scan_slot.0.borrow_mut().take();
        self.notice.withdraw(&folder_waits_text());
        // A clean import shows in the library itself, so it clears the
        // "Scanning" line; the bar keeps a short line for a scan that did not
        // end well.
        let status = if control.cancelled.load(Ordering::Acquire) {
            i18n("Scan cancelled")
        } else if control.failed.load(Ordering::Acquire) {
            i18n("Scan incomplete")
        } else {
            String::new()
        };
        self.set_bar_status(status);
        if !self.folders_waiting.is_empty() {
            let folders = std::mem::take(&mut self.folders_waiting);
            self.start_library_scan(Some(folders), sender);
        }
    }

    /// Stop monitoring a watch folder, preserving its tracks, and tell the
    /// folder manager how it went.
    pub(super) fn remove_watch_folder(&self, id: i64) {
        let panel = self.library.sender().clone();
        let Some(db) = self.writer() else {
            panel.emit(LibraryPanelInput::WatchFolderRemoved { id, removed: false });
            return;
        };
        spawn_blocking_result(
            move || library_scan_engine::remove_watch_folder_blocking(&db, id),
            move |removed| {
                let _ = panel.send(LibraryPanelInput::WatchFolderRemoved { id, removed });
            },
        );
    }

    /// Scan every watched folder, or show again the scan that already runs.
    pub(super) fn scan_all_watch_folders(&mut self, sender: &ComponentSender<Self>) {
        if self.scan_running() {
            let running = self.scan_slot.0.borrow().clone();
            if let Some(control) = running
                && control.in_background.load(Ordering::Acquire)
                && let Some(parent) = self.window()
            {
                super::super::scan_progress::show(&parent, control);
            }
            return;
        }
        self.start_library_scan(None, sender);
    }

    /// Resolve watched folders off-thread, then open the folder manager dialog.
    pub(super) fn resolve_watch_folders(&self, sender: &ComponentSender<Self>) {
        let Some(db) = self.reader() else {
            return;
        };
        let input = sender.input_sender().clone();
        spawn_db_query(db, queries::get_watch_folders, move |folders| {
            let message = match folders {
                Ok(folders) => AudioShellInput::ManageFoldersResolved(folders),
                Err(_) => AudioShellInput::Notify(i18n(
                    "Watch folders could not be read. Previous settings were kept.",
                )),
            };
            let _ = input.send(message);
        });
    }

    /// Resolve a radio-panel intent: station CRUD (DB) + stream playback (mpv).
    /// Explore search, favicons, and the explore cache are self-contained in the
    /// panel. Recording is deferred to the recording subsystem.
    pub(super) fn handle_radio(&mut self, out: RadioPanelOutput, sender: &ComponentSender<Self>) {
        match out {
            RadioPanelOutput::RequestStations => self.load_radio_stations(sender),
            RadioPanelOutput::SaveStation {
                name,
                url,
                favicon,
                group_name,
            } => {
                if let Some(db) = self.writer() {
                    let input = sender.input_sender().clone();
                    spawn_db_query(
                        db,
                        move |conn| {
                            queries::insert_radio_station(conn, &name, &url, &favicon, &group_name)
                        },
                        move |saved| {
                            let _ = input.send(after_station_write(saved, || {
                                i18n("The station could not be saved.")
                            }));
                        },
                    );
                }
            }
            RadioPanelOutput::DeleteStation(id) => {
                if let Some(db) = self.writer() {
                    let input = sender.input_sender().clone();
                    let notice = self.notice.clone();
                    let undo_db = db.clone();
                    spawn_db_query(
                        db,
                        move |conn| queries::delete_radio_station(conn, id),
                        move |deleted| {
                            if let Ok(Some((station, position))) = &deleted {
                                offer_station_back(
                                    &notice,
                                    station.clone(),
                                    *position,
                                    undo_db,
                                    input.clone(),
                                );
                            }
                            let _ = input.send(after_station_write(deleted, || {
                                i18n("The station could not be removed.")
                            }));
                        },
                    );
                }
            }
            RadioPanelOutput::PlayStation { url, name, favicon } => {
                if self.report_missing_engine() {
                    return;
                }
                self.stop_radio_recording();
                self.radio_retry.reset();
                self.withdraw_station_notices();
                self.mpris_state.invalidate();
                self.beside_queue = None;
                let status = self.status_for_chosen();
                self.is_playing = status == PlaybackStatus::Playing;
                self.is_stream = true;
                if self.tv.attached().is_none() {
                    self.playback_bar.emit(AudioPlaybackBarInput::SetLive(true));
                }
                self.announce_now_playing(&name);
                self.radio_station_name = name;
                self.radio_song.clear();
                self.radio_station_icon = None;
                // A cover still being read belongs to the song before.
                self.now_playing_gen = self.now_playing_gen.wrapping_add(1);
                self.apply_resolved_art(None);
                self.fetch_station_icon(&url, favicon, sender);
                if let Some(mpv) = &self.mpv {
                    // Faster than real time, a live stream runs dry.
                    mpv.set_speed(1.0);
                    mpv.load_file_with_audio_profile(
                        &url,
                        TargetSource::List(ListOrigin::Network),
                        AudioCacheProfile::Radio,
                    );
                    if status == PlaybackStatus::Playing {
                        mpv.play();
                    } else {
                        mpv.pause();
                    }
                }
                // Tuning in reads as playing, also while a first try fails.
                if self.tv.attached().is_none() {
                    self.show_paused(false);
                }
                self.current_file.clone_from(&url);
                // A stream is not a queue/library track; clear those indicators.
                self.playlist.emit(PlaylistPanelInput::SetPlaying {
                    idx: None,
                    playback: PlaybackStatus::Stopped,
                });
                self.radio.emit(RadioPanelInput::NowPlayingChanged {
                    url,
                    is_stream: true,
                });
                self.sync_now_playing_card();
            }
            RadioPanelOutput::RecordStream => self.record_radio_stream(sender),
            RadioPanelOutput::StopRecording => self.stop_radio_recording(),
        }
    }

    /// Fetch the station's icon off the main loop, at the now-playing card's
    /// size, through the radio list's disk cache.
    fn fetch_station_icon(&self, url: &str, favicon: String, sender: &ComponentSender<Self>) {
        if favicon.is_empty() {
            return;
        }
        let size = self.np_art.pixel_size() * self.np_art.scale_factor();
        let input = sender.input_sender().clone();
        let url = url.to_owned();
        spawn_blocking_result(
            move || {
                big_player_ui::favicon_cache::fetch_favicon_bytes(&favicon).and_then(|bytes| {
                    big_media_components::media::images::bytes_to_thumbnail(&bytes, size)
                })
            },
            move |icon| {
                if let Some(icon) = icon {
                    let _ = input.send(AudioShellInput::StationIconLoaded { url, icon });
                }
            },
        );
    }

    /// A stream that ends or fails is tried again after each delay of
    /// [`RADIO_RETRY_DELAYS`]; when they run out, playback stops. mpv tells
    /// no live stream from a file: both report a length once data arrives.
    pub(super) fn radio_dropped(&mut self, sender: &ComponentSender<Self>) {
        // An end queued before the person's Stop is no drop.
        if self.radio_retry.is_stopped() {
            return;
        }
        self.stop_radio_recording();
        let Some((delay, generation)) = self.radio_retry.schedule(Instant::now()) else {
            self.handle_mpris_command(MprisCommand::Stop, sender);
            self.notify(&station_stopped_text());
            return;
        };
        self.withdraw_station_notices();
        self.notify(&station_retrying_text());
        let input = sender.input_sender().clone();
        glib::timeout_add_local_once(delay, move || {
            let _ = input.send(AudioShellInput::RadioReconnect { generation });
        });
    }

    /// Take back what was said of a station that did not play.
    pub(super) fn withdraw_station_notices(&self) {
        for text in [station_stopped_text(), station_retrying_text()] {
            self.notice.withdraw(&text);
        }
    }

    pub(super) fn radio_reconnect(&mut self, generation: u64) {
        // A pause meanwhile (also the TV taking over) holds the try back.
        if !self.radio_retry.is_current(generation) || !self.is_stream {
            return;
        }
        if let Some(mpv) = &self.mpv
            && !mpv.is_paused()
        {
            mpv.load_file_with_audio_profile(
                &self.current_file,
                TargetSource::List(ListOrigin::Network),
                AudioCacheProfile::Radio,
            );
        }
    }

    /// Tell the person something, in the row above the transport.
    pub(super) fn notify(&self, message: &str) {
        self.notice.show(message);
    }

    /// Say again why nothing can play when the engine failed to start; true then.
    pub(super) fn report_missing_engine(&self) -> bool {
        let Some(failure) = &self.engine_failure else {
            return false;
        };
        self.notify(failure);
        true
    }

    /// Start recording the current radio stream into `~/Music/Radio Recordings`.
    pub(super) fn record_radio_stream(&mut self, sender: &ComponentSender<Self>) {
        if self.report_missing_engine() {
            return;
        }
        let Some(mpv) = &self.mpv else {
            return;
        };
        let Some(music_dir) = music_dir() else {
            self.notify(&i18n(
                "There is no Music or home folder to save recordings in.",
            ));
            return;
        };
        let rec_dir = music_dir.join("Radio Recordings");
        let safe_name = big_media_app::files::sanitize_filename_stem_preserve_unicode(
            &self.radio_station_name,
            "radio",
        );
        let ts = glib::DateTime::now_local()
            .ok()
            .and_then(|now| now.format("%Y-%m-%d_%H-%M-%S").ok())
            .map_or_else(|| "unknown".to_string(), |s| s.to_string());
        let extension = recording_extension(&mpv.get_audio_codec_name());
        let filename = format!("{safe_name}_{ts}.{extension}");
        let path = rec_dir.join(&filename);

        self.recording_generation = self.recording_generation.wrapping_add(1);
        let generation = self.recording_generation;
        let source = self.current_file.clone();
        let input = sender.input_sender().clone();
        spawn_blocking_result(
            move || std::fs::create_dir_all(&rec_dir).map_err(|error| error.to_string()),
            move |result| {
                let _ = input.send(AudioShellInput::RadioRecordingPrepared {
                    generation,
                    source,
                    path,
                    result,
                });
            },
        );
    }

    pub(super) fn start_prepared_recording(
        &mut self,
        generation: u64,
        source: &str,
        path: PathBuf,
        result: Result<(), String>,
        sender: &ComponentSender<Self>,
    ) {
        if generation != self.recording_generation || !self.is_stream || source != self.current_file
        {
            return;
        }
        if let Err(error) = result {
            log::warn!("cannot prepare recording directory: {error}");
            self.notify(&i18n("Recording was not saved"));
            return;
        }
        let Some(mpv) = &self.mpv else {
            return;
        };
        // mpv takes a UTF-8 path; an empty one would silently disable recording.
        let Some(record_path) = path.to_str() else {
            self.notify(&i18n("Recording was not saved"));
            return;
        };
        mpv.set_stream_record(record_path);
        self.notify(&recording_notice(&path));
        self.recording_path.replace(Some(path.clone()));
        self.radio.emit(RadioPanelInput::RecordingChanged(true));
        let input = sender.input_sender().clone();
        glib::timeout_add_local_once(RECORDING_START_TIMEOUT, move || {
            spawn_blocking_result(
                move || is_open_here(&path),
                move |under_way| {
                    if !under_way {
                        let _ = input.send(AudioShellInput::RadioRecordingFailed { generation });
                    }
                },
            );
        });
    }

    /// mpv could not write the recording `generation`; one that ended since
    /// already said how it went.
    pub(super) fn radio_recording_failed(&mut self, generation: u64) {
        if generation == self.recording_generation {
            self.stop_radio_recording();
        }
    }

    /// End the recording, if any, and show a saved dialog with open actions.
    /// Runs before every load: mpv would write the next stream over the file.
    pub(super) fn stop_radio_recording(&mut self) {
        self.recording_generation = self.recording_generation.wrapping_add(1);
        let Some(path) = self.recording_path.take() else {
            return;
        };
        if let Some(mpv) = &self.mpv {
            mpv.set_stream_record("");
        }
        self.radio.emit(RadioPanelInput::RecordingChanged(false));
        self.notice.withdraw(&recording_notice(&path));
        let parent = self.window().map(|window| window.downgrade());
        let notice = self.notice.clone();
        spawn_blocking_result(
            move || {
                let saved = finish_recording(&path);
                (path, saved)
            },
            move |(path, saved)| {
                if !saved {
                    notice.show(&i18n("Recording was not saved"));
                } else if let Some(parent) = parent.as_ref().and_then(glib::WeakRef::upgrade) {
                    present_recording_saved_dialog(&parent, path);
                }
            },
        );
    }

    /// Resolve a podcast-panel intent: fetch the feed off-thread → enter podcast
    /// mode (`PodcastFeedResolved`). Subscribe/search/feed-list are self-contained.
    pub(super) fn handle_podcast(
        &mut self,
        out: PodcastPanelOutput,
        sender: &ComponentSender<Self>,
    ) {
        match out {
            PodcastPanelOutput::LoadFeed(url) => {
                self.podcast_feed_request = self.podcast_feed_request.wrapping_add(1);
                let request = self.podcast_feed_request;
                self.playlist
                    .emit(PlaylistPanelInput::LoadingEpisodes(true));
                let input = sender.input_sender().clone();
                let podcasts = self.podcast.sender().clone();
                let feed_url = url.clone();
                spawn_blocking_result(
                    move || crate::library::podcast::load_feed(&feed_url),
                    move |feed| {
                        if let Ok(feed) = &feed {
                            podcasts.emit(PodcastPanelInput::FeedLoaded {
                                url,
                                title: feed.title.clone(),
                            });
                        }
                        let _ = input.send(AudioShellInput::PodcastFeedResolved { request, feed });
                    },
                );
            }
            PodcastPanelOutput::Notify(message) => self.notify(&message),
            PodcastPanelOutput::Unsubscribed {
                url,
                position,
                title,
            } => {
                let podcasts = self.podcast.sender().clone();
                self.notice
                    .show_action(&removed_text(&title), &i18n("Undo"), move || {
                        podcasts.emit(PodcastPanelInput::Resubscribe { url, position });
                    });
            }
        }
    }

    /// Answer the latest feed request: say why nothing loaded, or enter
    /// podcast mode with its episodes. An older request is ignored.
    pub(super) fn podcast_feed_resolved(
        &mut self,
        request: u64,
        feed: Result<PodcastFeed, FeedError>,
    ) {
        if request != self.podcast_feed_request {
            return;
        }
        self.playlist
            .emit(PlaylistPanelInput::LoadingEpisodes(false));
        let feed = match feed {
            Ok(feed) => feed,
            Err(error) => {
                self.notify(&feed_error_text(error));
                return;
            }
        };
        for failure in [
            FeedError::Unreachable,
            FeedError::TooLarge,
            FeedError::Unreadable,
        ] {
            self.notice.withdraw(&feed_error_text(failure));
        }
        self.notice.withdraw(&no_episodes_text());
        if let Some(notice) = left_out_notice(false, feed.skipped) {
            self.notify(&notice);
        }
        let episodes = feed
            .episodes
            .into_iter()
            .map(|episode| (episode.audio_url, episode.title))
            .collect();
        self.enter_podcast_mode(feed.title, episodes);
    }

    /// Enter podcast mode: stash the music queue (first entry), rebuild the queue
    /// from the feed's episodes, and start the first one.
    pub(super) fn enter_podcast_mode(&mut self, title: String, episodes: Vec<(String, String)>) {
        if episodes.is_empty() {
            self.notify(&no_episodes_text());
            return;
        }
        self.cancel_pending_opens();
        start_podcast_queue(
            &mut self.podcast_mode,
            &mut self.queue,
            &mut self.saved_music_queue,
            podcast_episode_tracks(&title, episodes),
        );
        self.current_playlist_name = title;
        self.play_current();
        self.commit_queue();
    }

    /// Stash/restore the music vs podcast queues on view-stack tab switches.
    /// A queue track that plays or is paused keeps its queue on every tab:
    /// browsing never stops it, playing something else does.
    pub(super) fn handle_tab_changed(&mut self, name: &str, sender: &ComponentSender<Self>) {
        let status = *self
            .mpris_state
            .status
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !self.is_stream && status != PlaybackStatus::Stopped {
            return;
        }
        if !swap_queue_for_tab(
            name,
            &mut self.podcast_mode,
            &mut self.queue,
            &mut self.saved_music_queue,
            &mut self.saved_podcast_queue,
        ) {
            return;
        }
        self.cancel_pending_opens();
        // The podcast tab shows the episode again; the music tab never had it.
        self.beside_queue = None;
        let loaded = loaded_after_swap(&self.queue, &self.current_file);
        if !self.is_stream && loaded != LoadedAfterSwap::Keep {
            self.handle_mpris_command(MprisCommand::Stop, sender);
            if loaded == LoadedAfterSwap::Select {
                self.play_current_as(PlaybackStatus::Stopped);
            } else {
                self.current_file.clear();
            }
            self.now_playing_gen = self.now_playing_gen.wrapping_add(1);
            self.sync_now_playing_card();
        }
        self.commit_queue();
    }

    /// Load the saved radio stations off-thread → `RadioStationsResolved`.
    pub(super) fn load_radio_stations(&self, sender: &ComponentSender<Self>) {
        let Some(db) = self.deferred_reader() else {
            return;
        };
        let input = sender.input_sender().clone();
        spawn_db_query(db, queries::get_all_radio_stations, move |stations| {
            let _ = input.send(loaded_stations_message(stations));
        });
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RecordingSavedPaths {
    file_name: String,
    folder_name: String,
}

fn folder_waits_text() -> String {
    i18n("This folder will be scanned when the running scan ends.")
}

pub(super) fn station_stopped_text() -> String {
    i18n("The station stopped playing. Press Play to try again.")
}

fn station_retrying_text() -> String {
    i18n("The station is not answering. Trying again…")
}

fn no_episodes_text() -> String {
    i18n("This podcast has no episodes to play.")
}

fn removed_text(name: &str) -> String {
    i18n("“{name}” was removed.").replace("{name}", name)
}

/// Say that `station` left the list, with a button that puts it back.
fn offer_station_back(
    notice: &big_media_widgets::layout::media_window::MediaNotice,
    station: RadioStation,
    position: i64,
    db: DbHandle,
    input: relm4::Sender<AudioShellInput>,
) {
    let message = removed_text(&station.name);
    notice.show_action(&message, &i18n("Undo"), move || {
        spawn_db_query(
            db,
            move |conn| queries::restore_radio_station(conn, &station, position),
            move |restored| {
                let _ = input.send(after_station_write(restored, || {
                    i18n("The station could not be saved.")
                }));
            },
        );
    });
}

fn missing_songs_text(songs: usize) -> String {
    ni18n(
        "{count} song of the library was not found on the disk.",
        "{count} songs of the library were not found on the disk.",
        songs as u64,
    )
    .replace("{count}", &songs.to_string())
}

fn feed_error_text(error: FeedError) -> String {
    match error {
        FeedError::Unreachable => {
            i18n("The podcast could not be loaded. Check your connection and try again.")
        }
        FeedError::TooLarge => i18n("The podcast is larger than {} MB.").replace(
            "{}",
            &(crate::library::podcast::MAX_FEED_BYTES / (1024 * 1024)).to_string(),
        ),
        FeedError::Unreadable => i18n("This podcast is in a format the player cannot read."),
    }
}

/// The person's Music folder, or `Music` in their home when XDG names none.
pub(super) fn music_dir() -> Option<PathBuf> {
    big_os_kit::settings::user_dir(big_os_kit::settings::UserDir::Music)
        .or_else(|| big_os_kit::settings::home_dir().map(|home| home.join("Music")))
}

fn recording_saved_paths(path: &Path) -> RecordingSavedPaths {
    RecordingSavedPaths {
        file_name: path
            .file_name()
            .map_or_default(|name| name.to_string_lossy().into_owned()),
        folder_name: path
            .parent()
            .map_or_default(|folder| folder.to_string_lossy().into_owned()),
    }
}

/// What the notice says while mpv records to `path`.
fn recording_notice(path: &Path) -> String {
    let filename = path.file_name().unwrap_or_default().to_string_lossy();
    format!("{}: {filename}", i18n("Recording to"))
}

/// The file extension mpv picks a recording's container by, for a stream whose
/// codec has this mpv name. Matroska takes the codecs without a file of their
/// own, FLAC because its own file would have no length, and any codec when the
/// station has not started to play.
fn recording_extension(codec: &str) -> &'static str {
    match codec {
        "mp3" => "mp3",
        "aac" => "aac",
        "vorbis" => "ogg",
        "opus" => "opus",
        _ => "mka",
    }
}

/// mpv opens the file with the first packet it records, or never. The file's
/// size tells nothing: a low bitrate leaves it empty for over a minute.
const RECORDING_START_TIMEOUT: Duration = Duration::from_secs(5);

/// mpv's network timeout: how long a stalled station keeps its file open.
const RECORDING_CLOSE_TIMEOUT: Duration = Duration::from_secs(60);

/// Save what `recording` still holds in memory once the window is gone: the
/// program ends only after mpv closed the file.
pub(super) fn finish_recording_on_close(
    root: &gtk::Box,
    mpv: Option<&Arc<MpvBackend>>,
    recording: &Rc<RefCell<Option<PathBuf>>>,
) {
    let Some(mpv) = mpv.map(Arc::downgrade) else {
        return;
    };
    let recording = Rc::clone(recording);
    big_media_runtime::app::on_first_window(root, move |window| {
        // Hiding to the tray unmaps the window; only its end unrealizes it.
        window.connect_unrealize(move |_| {
            let (Some(path), Some(mpv)) = (recording.take(), mpv.upgrade()) else {
                return;
            };
            mpv.set_stream_record("");
            // Closing the station wakes its reader, which closes the file.
            mpv.stop();
            let hold = gio::Application::default().map(|app| app.hold());
            spawn_blocking_result(move || finish_recording(&path), move |_| drop(hold));
        });
    });
}

/// Whether the recording at `path` holds sound, once mpv closed it; an empty
/// file is removed. mpv writes the last 256 KiB and closes the file only when
/// the station's reader wakes, which a stalled station delays.
fn finish_recording(path: &Path) -> bool {
    let deadline = Instant::now() + RECORDING_CLOSE_TIMEOUT;
    while is_open_here(path) {
        if Instant::now() >= deadline {
            return recording_file_has_content(path);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let saved = recording_file_has_content(path);
    if !saved
        && let Err(error) = std::fs::remove_file(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("cannot remove an empty recording: {error}");
    }
    saved
}

/// Whether this process, mpv included, has the file at `path` open.
pub(super) fn is_open_here(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let identity = |path: &Path| {
        std::fs::metadata(path)
            .ok()
            .map(|metadata| (metadata.dev(), metadata.ino()))
    };
    let Some(file) = identity(path) else {
        return false;
    };
    std::fs::read_dir("/proc/self/fd").is_ok_and(|open| {
        open.flatten()
            .any(|descriptor| identity(&descriptor.path()) == Some(file))
    })
}

fn recording_file_has_content(path: &Path) -> bool {
    std::fs::metadata(path)
        .is_ok_and(|metadata| recording_metadata_has_content(metadata.is_file(), metadata.len()))
}

fn recording_metadata_has_content(is_file: bool, byte_len: u64) -> bool {
    is_file && byte_len > 0
}

fn present_recording_saved_dialog(parent: &impl IsA<gtk::Widget>, path: PathBuf) {
    let saved_paths = recording_saved_paths(&path);
    let dialog = big_gtk_kit::dialog::Dialog::builder(Some(parent))
        .title(i18n("Recording Saved"))
        .content_width(460)
        .content_height(340)
        .build();
    let page = BigDialogPage::plain();
    page.content().set_spacing(12);
    page.append_description(&i18n("The recording was saved and is ready to open."));

    let rows = gtk::Box::new(gtk::Orientation::Vertical, 8);
    rows.append(&recording_saved_field(
        &i18n("File"),
        &saved_paths.file_name,
    ));
    rows.append(&recording_saved_field(
        &i18n("Folder"),
        &saved_paths.folder_name,
    ));
    page.content().append(&rows);

    let open_folder_button = gtk::Button::builder()
        .label(i18n("Open Folder"))
        .halign(gtk::Align::Start)
        .build();
    page.content().append(&open_folder_button);

    let footer = BigDialogFooter::new(&BigDialogFooterSpec::new(i18n("Close"), i18n("Open File")));
    page.root().add_bottom_bar(footer.root());
    dialog.set_child(Some(page.root()));

    let folder_path = path.clone();
    let dialog_weak = dialog.downgrade();
    open_folder_button.connect_clicked(move |_| {
        big_media_app::desktop::open_containing_folder(&folder_path);
        if let Some(dialog) = dialog_weak.upgrade() {
            dialog.close();
        }
    });

    let file_path = path;
    let dialog_weak = dialog.downgrade();
    footer.accept_button().connect_clicked(move |_| {
        big_media_app::desktop::open_file(&file_path);
        if let Some(dialog) = dialog_weak.upgrade() {
            dialog.close();
        }
    });

    footer.close_on_cancel(&dialog);

    dialog.present();
}

/// A failed station write keeps the shown list and says so; a successful one rereads it.
fn after_station_write<T>(
    written: big_media_runtime::Result<T>,
    failure: impl FnOnce() -> String,
) -> AudioShellInput {
    match written {
        Ok(_) => AudioShellInput::Radio(RadioPanelOutput::RequestStations),
        Err(error) => {
            log::warn!("radio station could not be written: {error}");
            AudioShellInput::Notify(failure())
        }
    }
}

fn loaded_stations_message(
    stations: big_media_runtime::Result<Vec<RadioStation>>,
) -> AudioShellInput {
    match stations {
        Ok(stations) => AudioShellInput::RadioStationsResolved(stations),
        Err(error) => {
            log::warn!("radio stations could not be read: {error}");
            AudioShellInput::Notify(i18n("Saved radio stations could not be read."))
        }
    }
}

fn recording_saved_field(label: &str, value: &str) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Vertical, 4);
    let title = gtk::Label::builder()
        .label(label)
        .halign(gtk::Align::Start)
        .build();
    title.add_css_class("caption");
    title.add_css_class("dim-label");

    let text = gtk::Label::builder()
        .label(value)
        .halign(gtk::Align::Start)
        .selectable(true)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::Char)
        .build();
    row.append(&title);
    row.append(&text);
    row
}

/// The waits before each new try at a station whose stream dropped.
const RADIO_RETRY_DELAYS: [Duration; 3] = [
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(15),
];
/// A stream that played this long was working: its next drop starts the tries
/// over.
const RADIO_STABLE_AFTER: Duration = Duration::from_secs(60);

/// New tries at a radio station whose stream dropped.
#[derive(Default)]
pub(super) struct RadioRetry {
    /// Tries made since the stream last played for [`RADIO_STABLE_AFTER`].
    attempts: usize,
    /// Changes with every scheduled try and when the round ends, so only the
    /// newest timer acts.
    generation: u64,
    /// When the stream last opened.
    connected_at: Option<Instant>,
    /// The stream dropped and a try is due.
    waiting: bool,
    /// The person stopped playback; nothing plays until they start it.
    stopped: bool,
}

impl RadioRetry {
    /// Another station, a stop or the person's Play: no try is due and none
    /// was made.
    pub(super) fn reset(&mut self) {
        self.attempts = 0;
        self.generation = self.generation.wrapping_add(1);
        self.connected_at = None;
        self.waiting = false;
        self.stopped = false;
    }

    /// The person's Stop: also an end already on its way is no drop.
    pub(super) fn stop(&mut self) {
        self.reset();
        self.stopped = true;
    }

    fn is_stopped(&self) -> bool {
        self.stopped
    }

    /// The stream plays again.
    pub(super) fn connected(&mut self, now: Instant) {
        self.generation = self.generation.wrapping_add(1);
        self.connected_at = Some(now);
        self.waiting = false;
    }

    /// Whether the stream dropped and a try is due.
    pub(super) fn is_waiting(&self) -> bool {
        self.waiting
    }

    fn is_current(&self, generation: u64) -> bool {
        self.waiting && generation == self.generation
    }

    /// The wait before the next try and its generation, or `None` when the
    /// tries ran out.
    fn schedule(&mut self, now: Instant) -> Option<(Duration, u64)> {
        if self
            .connected_at
            .take()
            .is_some_and(|at| now.duration_since(at) >= RADIO_STABLE_AFTER)
        {
            self.attempts = 0;
        }
        let Some(delay) = RADIO_RETRY_DELAYS.get(self.attempts).copied() else {
            self.reset();
            return None;
        };
        self.attempts += 1;
        self.generation = self.generation.wrapping_add(1);
        self.waiting = true;
        Some((delay, self.generation))
    }
}

#[cfg(test)]
mod tests {
    #[cfg(not(miri))]
    use super::recording_file_has_content;
    use super::{RecordingSavedPaths, recording_metadata_has_content, recording_saved_paths};
    use std::path::Path;
    #[cfg(not(miri))]
    use std::{fs, io::Write};

    #[test]
    fn saved_paths_split_file_and_folder() {
        assert_eq!(
            recording_saved_paths(Path::new("Music/Radio Recordings/show.mp3")),
            RecordingSavedPaths {
                file_name: "show.mp3".into(),
                folder_name: "Music/Radio Recordings".into(),
            }
        );
    }

    #[test]
    fn metadata_content_needs_file_bytes() {
        assert!(!recording_metadata_has_content(false, 4));
        assert!(!recording_metadata_has_content(true, 0));
        assert!(recording_metadata_has_content(true, 4));
    }

    #[test]
    #[cfg(not(miri))]
    fn file_content_needs_non_empty_file() {
        let mut path = std::env::temp_dir();
        path.push(format!(
            "big-audio-recording-test-{}.mp3",
            std::process::id()
        ));
        let _ = fs::remove_file(&path);

        assert!(!recording_file_has_content(&path));

        fs::File::create(&path).expect("create empty recording fixture");
        assert!(!recording_file_has_content(&path));

        let mut file = fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .expect("open recording fixture");
        file.write_all(b"audio").expect("write recording fixture");
        file.sync_all().expect("sync recording fixture");
        assert!(recording_file_has_content(&path));

        fs::remove_file(&path).expect("remove recording fixture");
    }

    #[test]
    #[cfg(not(miri))]
    fn empty_recording_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let (empty, whole) = (dir.path().join("empty.mka"), dir.path().join("whole.mka"));
        fs::write(&empty, b"").unwrap();
        fs::write(&whole, b"audio").unwrap();

        assert!(!super::finish_recording(&empty));
        assert!(!empty.exists());
        assert!(!super::finish_recording(&empty), "never written at all");
        assert!(super::finish_recording(&whole));
        assert!(whole.exists());
    }

    #[test]
    #[cfg(not(miri))]
    fn station_failures_keep_the_list() {
        use super::{
            AudioShellInput, RadioPanelOutput, after_station_write, loaded_stations_message,
        };
        use crate::db::{queries, schema};

        let conn = rusqlite::Connection::open_in_memory().unwrap();
        schema::run_migrations(&conn).unwrap();
        let saved = queries::insert_radio_station(&conn, "A", "https://a.test", "", "");
        assert!(matches!(
            after_station_write(saved, || "save failed".into()),
            AudioShellInput::Radio(RadioPanelOutput::RequestStations)
        ));

        conn.execute_batch(
            "CREATE TEMP TRIGGER refuse BEFORE INSERT ON radio_stations
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .unwrap();
        let refused = queries::insert_radio_station(&conn, "B", "https://b.test", "", "");
        assert!(matches!(
            after_station_write(refused, || "save failed".into()),
            AudioShellInput::Notify(message) if message == "save failed"
        ));

        conn.execute_batch("DROP TABLE radio_stations").unwrap();
        assert!(matches!(
            loaded_stations_message(queries::get_all_radio_stations(&conn)),
            AudioShellInput::Notify(_)
        ));
    }

    #[test]
    fn tries_run_out_then_restart_after_playing() {
        use super::{RADIO_RETRY_DELAYS, RADIO_STABLE_AFTER, RadioRetry};
        use std::time::Instant;

        let start = Instant::now();
        let mut retry = RadioRetry::default();
        let (_, first) = retry.schedule(start).unwrap();
        let (_, second) = retry.schedule(start).unwrap();
        assert!(!retry.is_current(first), "only the newest try acts");
        assert!(retry.is_current(second) && retry.is_waiting());
        assert_eq!(retry.schedule(start).unwrap().0, RADIO_RETRY_DELAYS[2]);
        assert_eq!(retry.schedule(start), None, "no fourth try");
        assert!(!retry.is_waiting(), "the round ended");
        // A drop soon after connecting counts on; a minute of play starts over.
        for _ in 0..RADIO_RETRY_DELAYS.len() {
            retry.connected(start);
            retry.schedule(start).unwrap();
        }
        retry.connected(start);
        assert_eq!(retry.schedule(start), None);
        retry.connected(start);
        let later = start + RADIO_STABLE_AFTER;
        assert_eq!(retry.schedule(later).unwrap().0, RADIO_RETRY_DELAYS[0]);
        retry.connected(later);
        assert!(!retry.is_waiting());
    }
}
