use super::*;
use crate::video::ui::iptv::fetcher::ChannelUrls;
use big_media_components::surface::toggle_surface_fullscreened;
use big_media_runtime::player::mpv_backend::TargetSource;

mod opened_list;
pub(crate) use opened_list::{OpenedList, is_remote_uri};
use opened_list::{resolve_open_files, with_played_channels};

fn unreachable_text() -> String {
    i18n("Could not open this address or disc. Check that it can be reached, then try again.")
}

fn unplayable_text() -> String {
    i18n("Could not play this file: it may be unsupported or corrupt.")
}

impl VideoShell {
    /// Reflect an mpv event in the transport display + now-playing title.
    pub(super) fn on_player_event(
        &mut self,
        event: PlayerEvent,
        root: Option<&adw::ApplicationWindow>,
    ) {
        // While the TV has the controls they show the TV, not the paused mpv.
        let tv = self.tv.attached().is_some();
        match event {
            PlayerEvent::PositionChanged(pos) => {
                if !tv {
                    self.controls
                        .emit(VideoControlsBarInput::SetPosition(playback_time(pos)));
                    if let Some(frac) = seek_fraction(pos, self.duration_secs) {
                        self.controls
                            .emit(VideoControlsBarInput::SetSeekFraction(frac));
                    }
                }
                // Seeking back from the end plays on without a pause change.
                if self.ended && !tv {
                    let mpv = self.mpv.borrow().clone();
                    if let Some(mpv) = mpv.filter(|mpv| !mpv.eof_reached()) {
                        self.ended = false;
                        self.follow_ending(&mpv);
                        self.playing = !mpv.is_paused();
                        self.sync_screen_inhibit(root);
                        self.show_paused(mpv.is_paused());
                    }
                }
                self.feed_edit_position(pos);
                self.feed_cut_position(pos);
                self.shuffle_when_listed();
                // The playlist's end time moves with the minutes, not frames.
                let second = pos as i64;
                if second != self.playlist_second {
                    self.playlist_second = second;
                    self.playlist
                        .emit(VideoBrowserSidebarInput::SetPosition(pos));
                }
            }
            PlayerEvent::DurationChanged(dur) => {
                self.duration_secs = dur;
                if !tv {
                    self.controls
                        .emit(VideoControlsBarInput::SetDuration(playback_time(dur)));
                }
                self.controls
                    .emit(VideoControlsBarInput::SetDurationSecs(dur));
                self.feed_edit_duration(dur);
                self.feed_cut_duration(dur);
            }
            PlayerEvent::PauseChanged(paused) => {
                self.playing = !paused;
                if !paused {
                    self.notice
                        .withdraw(&big_media_runtime::sleep_timer::paused_text());
                }
                self.refresh_speech_steps();
                self.sync_screen_inhibit(root);
                if !tv {
                    self.show_paused(paused || self.ended);
                }
                // The controls stay shown while paused; resuming re-arms the
                // auto-hide.
                self.osd.is_paused.set(paused);
                self.osd.show_and_schedule_hide();
            }
            PlayerEvent::FileLoaded(_title) => {
                self.set_opening(false);
                // The next file of a folder loads at once, before the failure
                // of the last one was read.
                for failure in [unreachable_text(), unplayable_text()] {
                    self.notice.withdraw_soon(&failure);
                }
                self.settle_renamed_entries();
                self.show_edited_file();
                self.show_cut_file();
                if let Some(mpv) = self.mpv.borrow().as_ref() {
                    self.follow_ending(mpv);
                    self.video_transform.reset_for_new_file(mpv);
                    // `EndFile` cleared `playing`, but mpv keeps playing into
                    // the next file without a pause change to report it.
                    self.playing = !mpv.is_paused();
                    if std::mem::take(&mut self.ended) && !tv {
                        self.show_paused(mpv.is_paused());
                    }
                    // A live stream never reports a duration: without this the
                    // previous file's length stayed, and seeks used it.
                    let duration = mpv.get_duration();
                    let duration = if duration.is_finite() {
                        duration.max(0.0)
                    } else {
                        0.0
                    };
                    self.duration_secs = duration;
                    if !tv {
                        self.controls
                            .emit(VideoControlsBarInput::SetDuration(playback_time(duration)));
                    }
                    self.controls
                        .emit(VideoControlsBarInput::SetDurationSecs(duration));
                }
                self.feed_edit_duration(self.duration_secs);
                self.feed_cut_duration(self.duration_secs);
                self.hdr_hint.set_visible(false);
                self.refresh_panel_of_file();
                self.sync_screen_inhibit(root);
                self.shuffle_when_listed();
                self.controls.emit(VideoControlsBarInput::SetHasMedia(true));
                self.osd_buttons.set_has_media(true, &self.settings);
                // Hand the loaded *path* to the controls bar so the seek-hover
                // preview can render thumbnail frames (local files only). The
                // `FileLoaded` payload is the media title, not the path: read
                // the real path from mpv (`path` property).
                let current_file = self
                    .mpv
                    .borrow()
                    .as_ref()
                    .and_then(|mpv| mpv.get_current_file());
                // Only a page yt-dlp resolved has qualities to choose from.
                let from_web_page = self
                    .mpv
                    .borrow()
                    .as_ref()
                    .is_some_and(|mpv| mpv.plays_web_page());
                super::actions::set_action_enabled(
                    &self.win_actions,
                    "ytdl-quality",
                    from_web_page,
                );
                self.resume_reopened(current_file.as_deref());
                // The decoder describes the frames only once it has some.
                if let Some(path) = current_file.clone() {
                    glib::timeout_add_local_once(Duration::from_millis(1500), move || {
                        super::send_to_shell(VideoShellInput::SuggestHdr(path));
                    });
                }
                let preview_path = current_file.and_then(file_on_disk);
                if let Some(path) = &preview_path {
                    crate::recent::add_recent_async("video", path.clone());
                }
                self.controls
                    .emit(VideoControlsBarInput::SetCurrentFile(preview_path));
                self.hide_welcome_screen();
                // First frame: drop the idle gradient and show the video
                // surfaces again, then let the OSD auto-hide.
                self.idle_bg.hide();
                self.osd.is_welcome_visible.set(false);
                self.osd.show_and_schedule_hide();
                self.refresh_now_playing(root);
                // Resize the window to the video's aspect (no letterbox bars).
                self.aspect_snap.snap_on_load();
                self.subtitle_lift.apply();
                self.tv_follow_loaded();
                self.tv_catch_up_loaded();
                self.offer_tv_file();
            }
            PlayerEvent::Buffering(buffering) => {
                self.buffering = buffering;
                self.show_waiting();
            }
            PlayerEvent::TracksChanged(tracks) => {
                self.controls.emit(VideoControlsBarInput::SetTracks(tracks));
                self.refresh_speech_steps();
                self.tv_follow_tracks();
            }
            PlayerEvent::ChaptersChanged(chapters) => {
                self.controls
                    .emit(VideoControlsBarInput::SetChapters(chapters));
            }
            PlayerEvent::Seeked(position) => {
                self.cut_seek_landed(position);
            }
            PlayerEvent::RateChanged(_) => {
                super::send_to_shell(VideoShellInput::SpeedChanged);
            }
            PlayerEvent::VolumeChanged(volume) if !tv => {
                self.controls.emit(VideoControlsBarInput::SetVolume(volume));
                let settings = self.settings.clone();
                self.volume_save
                    .arm(big_media_runtime::settings::VOLUME_SAVE_DELAY, move || {
                        settings.put_video_volume_percent(volume);
                    });
            }
            PlayerEvent::MuteChanged(muted) if !tv => {
                self.controls.emit(VideoControlsBarInput::SetMuted(muted));
            }
            PlayerEvent::MetadataChanged(_) => self.refresh_now_playing(root),
            PlayerEvent::ScreenshotFinished { result, .. } => match result {
                crate::player::mpv_backend::ScreenshotResult::Saved {
                    path,
                    durability_confirmed,
                } => {
                    crate::video::ui::menu_dialogs::show_screenshot_result(
                        &self.notice,
                        path,
                        durability_confirmed,
                    );
                }
                crate::player::mpv_backend::ScreenshotResult::Failed(error) => {
                    self.notify(
                        &crate::video::ui::menu_dialogs::screenshot_not_saved_message(&error),
                    );
                }
                crate::player::mpv_backend::ScreenshotResult::Cancelled => {}
            },
            PlayerEvent::ScreenshotTimedOut { .. } => {
                self.notify(&i18n("The screenshot took too long and was not saved"));
            }
            // mpv quit on its own (idle mode "close player" at the end of the
            // playlist): close the window instead of leaving a dead player.
            PlayerEvent::Shutdown => {
                if let Some(root) = root {
                    root.close();
                }
            }
            // Only an error gets a notice, so the user gets feedback instead
            // of a silent blank screen; every other reason is a normal end.
            // The TV plays on its own while the local player idles.
            PlayerEvent::Idle => {
                self.set_opening(false);
                self.settle_renamed_entries();
                if !tv {
                    if self.edit.active.get() {
                        self.leave_edit();
                    }
                    self.leave_cut();
                    self.reveal_pending_welcome();
                    if let Some(root) = root {
                        root.set_title(Some(&i18n("Big Video Player")));
                    }
                }
            }
            PlayerEvent::EndFile(reason) => {
                self.playing = false;
                self.sync_screen_inhibit(root);
                // Held on the last frame, mpv is not paused, yet Play is what
                // the button offers. Leaving that frame for another file also
                // ends this one: `FileLoaded` then clears the mark.
                self.ended |= self
                    .mpv
                    .borrow()
                    .as_ref()
                    .is_some_and(|mpv| mpv.eof_reached());
                if self.ended {
                    self.end_cut_playback();
                    if !tv {
                        self.show_paused(true);
                    }
                }
                match reason {
                    EndReason::Error => {
                        self.notify(&if self.opening {
                            unreachable_text()
                        } else {
                            unplayable_text()
                        });
                        self.set_opening(false);
                        self.reveal_pending_welcome();
                    }
                    EndReason::AudioOutputFailed => {
                        self.notify(&EndReason::audio_output_failed_notice());
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn refresh_speech_steps(&self) {
        if let Some(mpv) = self.mpv.borrow().as_ref() {
            self.speech_steps.refresh(mpv);
        }
    }

    /// Hold or release the screen-awake inhibitor for the "Keep the Screen On"
    /// preference: during playback, always, or never.
    pub(super) fn sync_screen_inhibit(&mut self, root: Option<&adw::ApplicationWindow>) {
        let wanted = match self.settings.get_string(keys::STOP_SCREENSAVER).as_str() {
            "always" => true,
            "no" => false,
            _ => self.playing,
        };
        let Some(app) = root
            .and_then(GtkWindowExt::application)
            .or_else(|| gtk::gio::Application::default().and_downcast::<gtk::Application>())
        else {
            return;
        };
        match (wanted, self.screen_inhibit) {
            (true, None) => {
                let cookie = app.inhibit(
                    root.map(Cast::upcast_ref::<gtk::Window>),
                    gtk::ApplicationInhibitFlags::IDLE,
                    Some(&i18n("Playing video")),
                );
                // 0 means the desktop refused; retry on the next event.
                self.screen_inhibit = (cookie != 0).then_some(cookie);
            }
            (false, Some(cookie)) => {
                app.uninhibit(cookie);
                self.screen_inhibit = None;
            }
            _ => {}
        }
    }

    /// Set the window title to the playing media's title and re-light the
    /// sidebar row whose path matches the loaded file.
    fn refresh_now_playing(&mut self, root: Option<&adw::ApplicationWindow>) {
        let mpv_ref = self.mpv.borrow();
        let Some(mpv) = mpv_ref.as_ref() else {
            return;
        };
        if let (Some(root), Some(title)) = (root, mpv.get_media_title().filter(|t| !t.is_empty())) {
            root.set_title(Some(&title));
        }
        let current = mpv
            .get_current_file()
            .map(|path| self.stored_urls.stored_url(&path).to_owned());
        drop(mpv_ref);
        self.playlist
            .emit(VideoBrowserSidebarInput::SetCurrentFile(current));
    }

    /// Open `paths` with folder-scan / playlist semantics:
    ///   • single playlist file (`.m3u`/`.pls`) → parse it into the playlist;
    ///   • single media file → scan its folder flat, start at that file;
    ///   • multiple → keep the media ones, in the order given (the file
    ///     manager's own, or the order they were picked).
    /// The resulting list replaces the mpv playlist; the first entry plays.
    ///
    /// The folder scan / playlist-file parse are blocking disk I/O, so they run
    /// off the GTK main loop; the resolved list is dispatched back as
    /// [`VideoShellInput::PlaylistResolved`] and applied in [`Self::apply_open`].
    pub(super) fn open_files(&mut self, paths: &[String], sender: &ComponentSender<VideoShell>) {
        if paths.is_empty() {
            return;
        }
        // A scan of a slow folder must not replace a file opened after it.
        self.open_generation += 1;
        let generation = self.open_generation;
        let paths = paths.to_vec();
        let sender = sender.clone();
        // The folder plays in the order the sidebar lists it.
        let sort = (
            self.settings.get_string(keys::PLAYLIST_SORT),
            self.settings.get_bool(keys::PLAYLIST_SORT_DESC),
        );
        let providers = self.iptv.model().providers();
        gtk::glib::spawn_future_local(async move {
            let resolved = gtk::gio::spawn_blocking(move || {
                resolve_open_files(paths, &sort).map(|list| with_played_channels(list, &providers))
            })
            .await
            .ok()
            .flatten();
            // Nothing playable still answers, so a launch that skipped the
            // welcome screen can bring it back.
            let _ = sender
                .input_sender()
                .send(VideoShellInput::PlaylistResolved {
                    list: resolved.unwrap_or_default(),
                    generation,
                });
        });
    }

    /// Apply a resolved open request on the main thread: load the playlist into
    /// mpv and push the listing to the sidebar.
    pub(super) fn apply_open(&mut self, list: OpenedList) {
        if let Some(reason) = list.refusal() {
            self.notify(&reason);
            self.reveal_pending_welcome();
            return;
        }
        if let Some(notice) = crate::media::iptv::left_out_notice(list.truncated, list.skipped) {
            self.notify(&notice);
        }
        if self.report_missing_engine() {
            self.reveal_pending_welcome();
            return;
        }
        for (stored, played) in list.channels {
            self.stored_urls.insert(stored, played);
        }
        // A played channel URL comes back from the TV.
        let entries: Vec<String> = list
            .entries
            .iter()
            .map(|entry| self.stored_urls.stored_url(entry).to_owned())
            .collect();
        let (entries, start) = each_once(entries, list.start);
        self.load_playlist(&entries, start, list.source);
        self.playlist.emit(VideoBrowserSidebarInput::SetPlaylist {
            paths: entries,
            folder: list.folder,
        });
    }

    /// Load a resolved playlist into mpv in natural order and start at `start`,
    /// then shuffle it when that setting is on. No-op until mpv is live.
    /// `playlist_paths` keeps the natural order to recognize the same list
    /// again; mpv indices always come from mpv's live order, which shuffle
    /// changes. Pushes the new queue to the sidebar; an external open also
    /// sends the folder listing.
    fn load_playlist(&mut self, entries: &[String], start: usize, source: TargetSource) {
        // An open still being resolved must not replace this list.
        self.open_generation += 1;
        self.stored_urls.take_renamed(None);
        // mpv starts its video output only with a render context in place.
        if let Some(start_video) = self.video_start.take() {
            start_video();
        }
        let Some(mpv) = self.mpv.borrow().clone() else {
            self.report_missing_engine();
            return;
        };
        let Some(chosen) = entries.get(start).or(entries.first()) else {
            return;
        };
        let start = start.min(entries.len() - 1);
        let played: Vec<String> = entries
            .iter()
            .map(|entry| self.stored_urls.played_url(entry).to_owned())
            .collect();
        let listed = chosen;
        let chosen = self.stored_urls.played_url(listed).to_owned();
        // The chosen file plays first and the rest of the folder goes around
        // it. mpv reads the lists on a thread of its own, so a jump by index
        // queued after them could run before they are in and leave the first
        // file playing; an insert at 0 and an append land right whenever
        // they run.
        if chosen == *listed {
            mpv.load_file(&chosen, source);
        } else {
            mpv.load_channel(&chosen, source, "", true);
        }
        self.set_opening(is_remote_uri(&chosen));
        mpv.load_files_at(&played[..start], source, Some(0));
        mpv.load_files_append(&played[start + 1..], source);
        if !self.hand_to_tv(&mpv) {
            mpv.play();
        }
        self.playlist_paths = entries.to_vec();
        // Shuffle once the chosen file plays with the whole list in place,
        // which may come after the file has loaded.
        self.shuffle_on_load = self
            .settings
            .get_bool(keys::PLAYLIST_SHUFFLE)
            .then_some((chosen, entries.len()));
        self.playlist.emit(VideoBrowserSidebarInput::SetQueue(
            self.playlist_paths.clone(),
        ));
    }

    /// Store the repeat mode (`no`, `file` or `playlist`) and hand it to mpv.
    pub(super) fn set_loop_mode(&self, mode: &str) {
        let _ = self.settings.put_string(keys::LOOP_MODE, mode);
        if let Some(mpv) = self.mpv.borrow().as_ref() {
            mpv.set_loop_mode(mode);
        }
    }

    /// Store shuffle and hand it to mpv.
    pub(super) fn set_shuffle(&self, shuffle: bool) {
        let _ = self.settings.put_bool(keys::PLAYLIST_SHUFFLE, shuffle);
        if let Some(mpv) = self.mpv.borrow().as_ref() {
            mpv.playlist_shuffle(shuffle);
        }
    }

    /// Seek to `secs`: on the TV while it has the controls, else locally.
    pub(super) fn seek_to(&self, secs: f64) {
        if self.tv.attached().is_some() {
            self.tv.seek_to(secs);
        } else if let Some(mpv) = self.mpv.borrow().as_ref() {
            mpv.seek_absolute(secs);
        }
    }

    /// Shuffle a freshly opened list once mpv plays its chosen file with every
    /// entry in: the entries around it arrive later than the file loads.
    fn shuffle_when_listed(&mut self) {
        let Some((path, count)) = &self.shuffle_on_load else {
            return;
        };
        let mpv_ref = self.mpv.borrow();
        let Some(mpv) = mpv_ref.as_ref() else {
            return;
        };
        if mpv.get_current_file().as_ref() != Some(path) {
            // Another file plays: the open this shuffle was for is over.
            drop(mpv_ref);
            self.shuffle_on_load = None;
            return;
        }
        if usize::try_from(mpv.get_playlist_count()).ok() == Some(*count) {
            mpv.playlist_shuffle(true);
            drop(mpv_ref);
            self.shuffle_on_load = None;
        }
    }

    /// Whether the address asked for is still being opened, which a slow
    /// server can make last.
    fn set_opening(&mut self, opening: bool) {
        self.opening = opening;
        self.show_waiting();
    }

    fn show_waiting(&self) {
        self.waiting_overlay
            .set_visible(self.opening || self.buffering);
    }

    /// Open the playing web page again in the quality just chosen, going on
    /// from the same point.
    pub(super) fn reopen_web_page(&mut self) {
        let Some(mpv) = self.mpv.borrow().clone() else {
            return;
        };
        let Some(page) = mpv.get_current_file() else {
            return;
        };
        // A live one has no point to go back to.
        self.reopened_at = (self.duration_secs > 0.0).then(|| (page, mpv.get_position()));
        self.set_opening(true);
        mpv.playlist_play_index(mpv.get_playlist_pos());
    }

    fn resume_reopened(&mut self, loaded: Option<&str>) {
        if let Some((page, position)) = self.reopened_at.take()
            && loaded == Some(page.as_str())
            && let Some(mpv) = self.mpv.borrow().as_ref()
        {
            mpv.seek_absolute(position);
        }
    }

    /// Hide the welcome screen while a file plays; it comes back when mpv has
    /// nothing left to play.
    fn hide_welcome_screen(&self) {
        self.welcome_overlay.set_visible(false);
    }

    /// Show the welcome screen when no file plays: after a launch with files
    /// none of which played, or once the playlist ended with "Show the start
    /// screen". A black window with nothing to do would be left otherwise.
    fn reveal_pending_welcome(&self) {
        // A list that fails to open while a video plays leaves that video on.
        if self.welcome_overlay.is_visible() || self.current_file().is_some() {
            return;
        }
        self.welcome_overlay.set_visible(true);
        self.idle_bg.show();
        self.controls
            .emit(VideoControlsBarInput::SetHasMedia(false));
        self.osd_buttons.set_has_media(false, &self.settings);
        self.osd.is_welcome_visible.set(true);
        self.osd.show_and_schedule_hide();
    }

    /// Drive mpv from a folder-browser-sidebar intent.
    pub(super) fn on_playlist(
        &mut self,
        out: VideoBrowserSidebarOutput,
        sender: &ComponentSender<VideoShell>,
    ) {
        match out {
            VideoBrowserSidebarOutput::PlayFromList { paths, start } => {
                // Same list already loaded → jump in place; else reload mpv.
                if is_same_playlist(&paths, &self.playlist_paths) {
                    if let Some(path) = paths.get(start) {
                        self.jump_to(path);
                    }
                } else {
                    self.load_playlist(&paths, start, TargetSource::Person);
                }
            }
            VideoBrowserSidebarOutput::OpenPlaylist(path) => self.open_files(&[path], sender),
            VideoBrowserSidebarOutput::Enqueue(paths) => self.enqueue_paths(&paths),
            VideoBrowserSidebarOutput::PlayNext { path, now } => self.play_next(path, now),
            VideoBrowserSidebarOutput::MoveEntry { path, to } => self.move_entry(&path, to),
            VideoBrowserSidebarOutput::ShowTab(mode) => self.show_sidebar_mode(mode),
            VideoBrowserSidebarOutput::TurnedTo(mode) => {
                self.sidebar_mode.set(mode);
                self.press_sidebar_button(self.playlist_panel.shows().then_some(mode));
            }
            VideoBrowserSidebarOutput::RemoveEntry(path) => self.remove_playlist_entry(&path),
            VideoBrowserSidebarOutput::Clear => {
                if let Some(mpv) = self.mpv.borrow().as_ref() {
                    mpv.playlist_clear();
                }
                self.playlist_paths.clear();
            }
            VideoBrowserSidebarOutput::SendToConverter(paths) => self.send_to_converter(&paths),
            VideoBrowserSidebarOutput::TrashFiles(paths) => self.trash_files(paths, sender),
            VideoBrowserSidebarOutput::Renamed(renames) => self.rename_entries(&renames),
            VideoBrowserSidebarOutput::Notify(msg) => self.notify(&msg),
            VideoBrowserSidebarOutput::SetLoopMode(mode) => self.set_loop_mode(&mode),
            VideoBrowserSidebarOutput::SetShuffle(shuffle) => self.set_shuffle(shuffle),
        }
    }

    /// Play the listed `path`, an entry of mpv's playlist too.
    fn jump_to(&mut self, path: &str) {
        self.open_generation += 1;
        let Some(mpv) = self.mpv.borrow().clone() else {
            return;
        };
        if self.stored_urls.is_renamed(path) && self.current_file().as_deref() == Some(path) {
            mpv.seek_absolute(0.0);
            mpv.play();
            return;
        }
        let played = self.stored_urls.played_url(path).to_owned();
        if let Some(index) = playlist_index_of(&mpv.get_playlist_paths(), &played) {
            self.hand_to_tv(&mpv);
            self.set_opening(is_remote_uri(&played));
            mpv.playlist_play_index(index as i64);
        }
    }

    /// Show Play or Pause on whichever play button is on screen.
    fn show_paused(&self, paused: bool) {
        self.controls.emit(VideoControlsBarInput::SetPaused(paused));
        self.cut.set_paused(paused);
    }

    /// Tell the person something, in the row above the content.
    pub(crate) fn notify(&self, message: &str) {
        self.notice.show(message);
    }

    /// Say again why nothing can play when mpv failed to start; true then.
    pub(crate) fn report_missing_engine(&self) -> bool {
        let Some(failure) = &self.engine_failure else {
            return false;
        };
        self.notify(failure);
        true
    }

    /// Hand mpv the ending chosen in Preferences. Only with a file loaded and
    /// not held at its end: `idle=no` makes mpv quit on an empty playlist, and
    /// a held file would end at once.
    fn follow_ending(&self, mpv: &MpvBackend) {
        mpv.follow_keep_open(&self.settings.get_string(keys::KEEP_OPEN));
        mpv.set_idle(&self.settings.get_string(keys::IDLE_MODE));
    }

    /// Whether a video is open here or on the TV; see [`Self::holds_file`].
    pub(crate) fn holds_media(&self, needed: &str) -> bool {
        self.tv.attached().is_some() || self.holds_file(needed)
    }

    /// Whether a video is open here; when none is, say `needed`, or why
    /// nothing can play.
    pub(super) fn holds_file(&self, needed: &str) -> bool {
        let holds = self
            .mpv
            .borrow()
            .as_ref()
            .is_some_and(|mpv| mpv.get_current_file().is_some());
        if !holds && !self.report_missing_engine() {
            self.notify(needed);
        }
        holds
    }

    /// Queue the chosen files in the video converter (an already-running
    /// instance enqueues them).
    fn send_to_converter(&self, paths: &[String]) {
        if !paths.is_empty()
            && let Some(failure) =
                converter_handoff::open(converter_handoff::VIDEO_CONVERTER, paths, &[])
        {
            self.notify(&failure);
        }
    }

    /// Move files to the trash, drop the trashed ones from the queue, refresh
    /// the browser, and offer an Undo that restores them, all off the main thread.
    fn trash_files(&mut self, paths: Vec<String>, sender: &ComponentSender<VideoShell>) {
        let notice = self.notice.clone();
        let pl_sender = self.playlist.sender().clone();
        let shell = sender.input_sender().clone();
        big_media_components::player_chrome::spawn_blocking_result(
            move || {
                use big_media_runtime::media::playlist;
                let total = paths.len();
                let trashed: Vec<String> = paths
                    .into_iter()
                    .filter(|p| {
                        playlist::trash_file(&big_media_engines::url::media_path(p))
                            .inspect_err(|error| {
                                log::warn!(
                                    "moving {} to the trash failed: {error}",
                                    crate::video::redaction::redact_path(p)
                                );
                            })
                            .is_ok()
                    })
                    .collect();
                (trashed, total)
            },
            move |(trashed, total): (Vec<String>, usize)| {
                if trashed.is_empty() {
                    notice.show(&i18n("Could not move to trash"));
                    return;
                }
                let _ = shell.send(VideoShellInput::Trashed(trashed.clone()));
                let _ = pl_sender.send(VideoBrowserSidebarInput::RefreshFolder);
                let title = trashed_notice(trashed.len(), total);
                let restore_sender = pl_sender.clone();
                let restore_notice = notice.clone();
                notice.show_action(&title, &i18n("Undo"), move || {
                    let to_restore = trashed;
                    big_media_components::player_chrome::spawn_blocking_result(
                        move || {
                            use big_media_runtime::media::playlist;
                            let mut failed = 0_u64;
                            for path in &to_restore {
                                if let Err(error) =
                                    playlist::restore_from_trash(&big_media_engines::url::media_path(
                                        path,
                                    ))
                                {
                                    log::warn!(
                                        "restoring {} from the trash failed: {error}",
                                        crate::video::redaction::redact_path(path)
                                    );
                                    failed += 1;
                                }
                            }
                            failed
                        },
                        move |failed| {
                            let _ = restore_sender.send(VideoBrowserSidebarInput::RefreshFolder);
                            if failed > 0 {
                                restore_notice.show(
                                    &ni18n(
                                        "{} file could not be restored. Restore it from the trash.",
                                        "{} files could not be restored. Restore them from the trash.",
                                        failed,
                                    )
                                    .replace("{}", &failed.to_string()),
                                );
                            }
                        },
                    );
                });
            },
        );
    }

    /// Append paths to the mpv playlist without disrupting playback; if nothing
    /// is loaded yet, start them. Pushes the updated queue back to the sidebar
    /// (which reveals Playlist mode).
    fn enqueue_paths(&mut self, paths: &[String]) {
        let mut seen: std::collections::HashSet<&str> =
            self.playlist_paths.iter().map(String::as_str).collect();
        let paths: Vec<String> = paths
            .iter()
            .filter(|path| seen.insert(path.as_str()))
            .cloned()
            .collect();
        let paths = paths.as_slice();
        if paths.is_empty() {
            return;
        }
        if self.holds_nothing() {
            self.load_playlist(paths, 0, TargetSource::Person);
            return;
        }
        let Some(mpv) = self.mpv.borrow().clone() else {
            return;
        };
        let played: Vec<String> = paths
            .iter()
            .map(|path| self.stored_urls.played_url(path).to_owned())
            .collect();
        mpv.load_files_append(&played, TargetSource::Person);
        self.playlist_paths.extend_from_slice(paths);
        self.playlist.emit(VideoBrowserSidebarInput::SetQueue(
            self.playlist_paths.clone(),
        ));
    }

    /// No list and no file: a video can play on after its list was cleared.
    fn holds_nothing(&self) -> bool {
        self.playlist_paths.is_empty() && self.current_file().is_none()
    }

    /// The listing moved `path` to position `to`: follow in mpv, by the entry
    /// that now comes after it, so a shuffled mpv order is kept too.
    fn move_entry(&mut self, path: &str, to: usize) {
        let Some(from) = playlist_index_of(&self.playlist_paths, path) else {
            return;
        };
        let entry = self.playlist_paths.remove(from);
        let to = to.min(self.playlist_paths.len());
        self.playlist_paths.insert(to, entry);
        let Some(mpv) = self.mpv.borrow().clone() else {
            return;
        };
        let order = mpv.get_playlist_paths();
        let Some(mpv_from) = playlist_index_of(&order, self.stored_urls.played_url(path)) else {
            return;
        };
        let before = self
            .playlist_paths
            .get(to + 1)
            .and_then(|next| playlist_index_of(&order, self.stored_urls.played_url(next)))
            .unwrap_or(order.len());
        mpv.playlist_move(mpv_from as i64, before as i64);
    }

    /// Dropped on the playlist: the videos among `paths` join its end.
    pub(super) fn enqueue_files(&mut self, paths: &[String]) {
        let media: Vec<String> = paths
            .iter()
            .filter(|path| crate::media::playlist::is_media_file(path))
            .cloned()
            .collect();
        self.enqueue_paths(&media);
    }

    /// Put `path` right after the playing entry, in mpv and in the listing,
    /// moving it there if it is in the list already, and start it when `now`.
    /// The rest of the list stays as it was.
    fn play_next(&mut self, path: String, now: bool) {
        if self.holds_nothing() {
            self.load_playlist(std::slice::from_ref(&path), 0, TargetSource::Person);
        } else {
            let Some(mpv) = self.mpv.borrow().clone() else {
                return;
            };
            let order = mpv.get_playlist_paths();
            let current = mpv.get_playlist_pos().max(0);
            let played = self.stored_urls.played_url(&path);
            let from = if let Some(index) = playlist_index_of(&order, played) {
                index as i64
            } else {
                mpv.load_file_append(played, TargetSource::Person);
                order.len() as i64
            };
            // mpv inserts before `to`: that is right after the playing one.
            if from != current {
                mpv.playlist_move(from, current + 1);
            }
            // Moved up from before the playing one, the playing one slid up.
            if now {
                self.open_generation += 1;
                let target = if from <= current {
                    current
                } else {
                    current + 1
                };
                self.hand_to_tv(&mpv);
                mpv.playlist_play_index(target);
            }
            // The listing: out of where it was, in after the playing one. The
            // playing one itself stays put, as in mpv.
            if from != current {
                let playing = order.get(current as usize).cloned();
                self.playlist_paths.retain(|entry| *entry != path);
                let at = playing
                    .and_then(|playing| {
                        playlist_index_of(
                            &self.playlist_paths,
                            self.stored_urls.stored_url(&playing),
                        )
                    })
                    .map_or(self.playlist_paths.len(), |index| index + 1);
                self.playlist_paths.insert(at, path);
            }
        }
        self.playlist.emit(VideoBrowserSidebarInput::SetQueue(
            self.playlist_paths.clone(),
        ));
    }

    /// Files moved to the trash: out of mpv's playlist and the sidebar's
    /// queue, which, unlike a removal from the sidebar, still lists them.
    pub(super) fn remove_trashed(&mut self, paths: &[String]) {
        for path in paths {
            self.remove_playlist_entry(path);
        }
        self.playlist.emit(VideoBrowserSidebarInput::SetQueue(
            self.playlist_paths.clone(),
        ));
    }

    /// Files renamed or moved on disk: the queue follows them. mpv keeps the
    /// entry it has open playing, the file stays readable under its old
    /// name until closed, and [`Self::settle_renamed_entries`] swaps it once
    /// another plays; the others are swapped in place.
    fn rename_entries(&mut self, renames: &[(String, String)]) {
        let mpv = self.mpv.borrow().clone();
        let playing = mpv.as_ref().map_or(-1, |mpv| mpv.get_playlist_pos());
        let mut changed = false;
        for (from, to) in renames {
            if let Some(i) = playlist_index_of(&self.playlist_paths, from) {
                self.playlist_paths[i].clone_from(to);
                changed = true;
            }
            if let Some(mpv) = &mpv
                && let Some(index) =
                    playlist_index_of(&mpv.get_playlist_paths(), self.stored_urls.played_url(from))
            {
                if index as i64 == playing {
                    self.stored_urls.rename_playing(from, to.clone());
                    self.edit.follow_rename(from, to);
                    self.cut.follow_rename(from, to);
                    self.controls
                        .emit(VideoControlsBarInput::SetCurrentFile(Some(to.clone())));
                    self.playlist
                        .emit(VideoBrowserSidebarInput::SetCurrentFile(Some(to.clone())));
                } else {
                    swap_entry(mpv, index, to);
                }
            }
        }
        if changed {
            self.playlist.emit(VideoBrowserSidebarInput::SetQueue(
                self.playlist_paths.clone(),
            ));
        }
    }

    /// Another file plays, or none: give mpv the new names of the files renamed
    /// while they played, to open them by when their turn comes again.
    fn settle_renamed_entries(&mut self) {
        let Some(mpv) = self.mpv.borrow().clone() else {
            return;
        };
        let playing = mpv.get_current_file();
        for (old, new) in self.stored_urls.take_renamed(playing.as_deref()) {
            if let Some(index) = playlist_index_of(&mpv.get_playlist_paths(), &old) {
                swap_entry(&mpv, index, &new);
            }
        }
    }

    /// Remove `path` from the mpv playlist and the one kept here. No-op if the
    /// listing has since diverged from mpv.
    fn remove_playlist_entry(&mut self, path: &str) {
        if let Some(i) = playlist_index_of(&self.playlist_paths, path) {
            if let Some(mpv) = self.mpv.borrow().as_ref()
                && let Some(index) =
                    playlist_index_of(&mpv.get_playlist_paths(), self.stored_urls.played_url(path))
            {
                mpv.playlist_remove(index as i64);
            }
            self.playlist_paths.remove(i);
        }
    }

    /// Route an IPTV browser intent: play the selected channel URL through the
    /// existing playback path (replaces the playlist with the single stream).
    pub(super) fn on_iptv(&mut self, out: VideoIptvBrowserOutput) {
        match out {
            VideoIptvBrowserOutput::ChannelChosen => {
                self.open_generation += 1;
                self.channel_generation = self.open_generation;
            }
            VideoIptvBrowserOutput::PlayChannel {
                urls,
                title,
                origin,
            } => {
                if self.channel_generation == self.open_generation {
                    self.play_stream(urls, &title, TargetSource::List(origin));
                }
            }
        }
    }

    /// Play one stream under its own name: an IPTV channel. It replaces the
    /// playlist, like opening a URL, and nothing on disk is resolved for it.
    /// The playlist, which Save writes to a file, lists the stored URL; a
    /// channel without one stays out of it.
    pub(super) fn play_stream(&mut self, urls: ChannelUrls, title: &str, source: TargetSource) {
        // A folder scan still running must not replace the channel.
        self.open_generation += 1;
        self.stored_urls.take_renamed(None);
        if let Some(start_video) = self.video_start.take() {
            start_video();
        }
        let Some(mpv) = self.mpv.borrow().clone() else {
            self.report_missing_engine();
            return;
        };
        self.set_opening(is_remote_uri(&urls.played));
        let holds_login = urls.stored.as_deref() != Some(&urls.played);
        mpv.load_channel(&urls.played, source, title, holds_login);
        if !self.hand_to_tv(&mpv) {
            mpv.play();
        }
        self.shuffle_on_load = None;
        self.playlist_paths.clear();
        match urls.stored {
            Some(stored) => {
                self.playlist_paths.push(stored.clone());
                self.stored_urls.insert(stored, urls.played);
            }
            None => self.stored_urls.insert_unlisted(urls.played, source),
        }
        self.playlist.emit(VideoBrowserSidebarInput::SetQueue(
            self.playlist_paths.clone(),
        ));
        self.playlist.emit(VideoBrowserSidebarInput::SetPlaylist {
            paths: self.playlist_paths.clone(),
            folder: None,
        });
    }

    /// Drive mpv from a controls-bar intent.
    pub(super) fn on_controls(
        &mut self,
        out: VideoControlsBarOutput,
        root: Option<&adw::ApplicationWindow>,
    ) {
        if let VideoControlsBarOutput::ToggleFullscreen = out {
            if let Some(root) = root {
                let _ = toggle_surface_fullscreened(root);
            }
            return;
        }
        if let VideoControlsBarOutput::GotoTimeClicked = out {
            if let Some(root) = root {
                self.show_goto_time_dialog(root);
            }
            return;
        }
        if let Some(state) = self.tv.attached() {
            match out {
                VideoControlsBarOutput::TogglePlay => self.tv.toggle_pause(),
                VideoControlsBarOutput::SeekChanged(frac) => {
                    self.tv.seek_to(frac * state.duration);
                }
                VideoControlsBarOutput::Next => {
                    self.tv_skip(true, state.receiver_id);
                }
                VideoControlsBarOutput::Previous => {
                    self.tv_skip(false, state.receiver_id);
                }
                _ => {}
            }
            return;
        }
        let mpv_ref = self.mpv.borrow();
        let Some(mpv) = mpv_ref.as_ref() else {
            return;
        };
        match out {
            VideoControlsBarOutput::TogglePlay => toggle_play(mpv),
            // mpv's own commands end the list past either end of it.
            VideoControlsBarOutput::Next => {
                if self.playlist_neighbors(mpv).1 {
                    mpv.playlist_next();
                }
            }
            VideoControlsBarOutput::Previous => {
                if self.playlist_neighbors(mpv).0 {
                    mpv.playlist_prev();
                } else {
                    mpv.seek_absolute(0.0);
                }
            }
            VideoControlsBarOutput::SeekChanged(frac) => {
                if let Some(target) = seek_target_secs(frac, self.duration_secs) {
                    mpv.seek_absolute(target);
                }
            }
            // Handled before the mpv borrow above (early return).
            VideoControlsBarOutput::ToggleFullscreen | VideoControlsBarOutput::GotoTimeClicked => {}
        }
    }
}

/// The loaded `path` when it is a file here: only then does the seek bar
/// preview it and Recent list it, where an address could show a password.
fn file_on_disk(path: String) -> Option<String> {
    (!is_remote_uri(&path)).then_some(path)
}

/// Name mpv's playlist entry at `index`, not the one it plays, `path`.
fn swap_entry(mpv: &MpvBackend, index: usize, path: &str) {
    mpv.playlist_insert_at(path, index as i64);
    mpv.playlist_remove(index as i64 + 1);
}

/// What a move of `total` files to the trash did, `trashed` of them, one or
/// more, being there.
fn trashed_notice(trashed: usize, total: usize) -> String {
    let failed = total - trashed;
    if failed > 0 {
        // One plural form agrees with one number, so the message counts in the total.
        return ni18n(
            "Could not move {failed} of {total} file to trash",
            "Could not move {failed} of {total} files to trash",
            total as u64,
        )
        .replace("{failed}", &failed.to_string())
        .replace("{total}", &total.to_string());
    }
    ni18n(
        "{} file moved to trash",
        "{} files moved to trash",
        trashed as u64,
    )
    .replace("{}", &trashed.to_string())
}

/// Play or pause; held at the end of a file, Play starts over.
pub(super) fn toggle_play(mpv: &MpvBackend) {
    if mpv.eof_reached() {
        play_from_end(mpv);
    } else {
        mpv.toggle_pause();
    }
}

pub(super) fn play(mpv: &MpvBackend) {
    if mpv.eof_reached() {
        play_from_end(mpv);
    } else {
        mpv.play();
    }
}

/// Play once mpv holds the end of a file: the next file when the player stops
/// after each one and there is a next, else this file from its start.
fn play_from_end(mpv: &MpvBackend) {
    let has_next = mpv.get_playlist_pos() + 1 < mpv.get_playlist_count();
    if has_next && mpv.stops_after_each() {
        mpv.playlist_next();
    } else {
        mpv.seek_absolute(0.0);
    }
    mpv.play();
}

/// Seek-bar fraction for `pos` within a clip of `duration` seconds, clamped to
/// `[0, 1]`. `None` when the duration is still unknown (zero or negative), so
/// the caller leaves the seek bar untouched.
pub(super) fn seek_fraction(pos: f64, duration: f64) -> Option<f64> {
    if duration > 0.0 {
        Some((pos / duration).clamp(0.0, 1.0))
    } else {
        None
    }
}

/// Absolute seek target (seconds) for a `[0,1]` seek-bar `frac`, or `None` while
/// the duration is unknown (so the caller leaves mpv alone).
pub(super) fn seek_target_secs(frac: f64, duration: f64) -> Option<f64> {
    (duration > 0.0).then_some(frac * duration)
}

/// Whether the incoming list is the one already loaded into mpv (jump in place
/// instead of reloading).
fn is_same_playlist(incoming: &[String], loaded: &[String]) -> bool {
    incoming == loaded
}

/// `entries` with each file once, and where the one at `start` is among them:
/// the queue is keyed by path, so removing or playing a second copy would act
/// on the first.
fn each_once(mut entries: Vec<String>, start: usize) -> (Vec<String>, usize) {
    let chosen = entries.get(start).cloned();
    let mut seen = std::collections::HashSet::new();
    entries.retain(|entry| seen.insert(entry.clone()));
    let start = chosen
        .and_then(|chosen| playlist_index_of(&entries, &chosen))
        .unwrap_or(0);
    (entries, start)
}

/// Index of `target` within the tracked mpv playlist, if present.
fn playlist_index_of(paths: &[String], target: &str) -> Option<usize> {
    paths.iter().position(|p| p.as_str() == target)
}

#[cfg(test)]
mod tests;
