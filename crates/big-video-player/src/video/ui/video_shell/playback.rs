//! What mpv says while it plays, shown on the window, and what the controls bar
//! asks of it.

use big_media_components::surface::toggle_surface_fullscreened;

use super::playlist_edits::file_on_disk;
use super::*;

fn unreachable_text() -> String {
    i18n("Could not open this address or disc. Check that it can be reached, then try again.")
}

fn no_channel_text() -> String {
    i18n("Could not play this TV channel. It may be off the air.")
}

pub(in crate::video::ui) fn unplayable_text() -> String {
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
                self.show_duration(dur, tv);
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
            PlayerEvent::FileLoaded => {
                self.set_opening(false);
                // The next file of a folder loads at once, before the failure
                // of the last one was read.
                for failure in [no_channel_text(), unreachable_text(), unplayable_text()] {
                    self.notice.withdraw_soon(&failure);
                }
                self.settle_renamed_entries();
                self.show_cut_file();
                let mpv = self.mpv.borrow().clone();
                if let Some(mpv) = mpv {
                    self.follow_ending(&mpv);
                    self.video_transform.reset_for_new_file(&mpv);
                    // `EndFile` cleared `playing`, but mpv keeps playing into
                    // the next file without a pause change to report it.
                    self.playing = !mpv.is_paused();
                    if std::mem::take(&mut self.ended) && !tv {
                        self.show_paused(mpv.is_paused());
                    }
                    // A live stream never reports a duration: without this the
                    // previous file's length stayed, and seeks used it.
                    self.show_duration(super::mpris::finite(mpv.get_duration()), tv);
                }
                self.feed_cut_duration(self.duration_secs);
                self.hdr_hint.set_visible(false);
                self.refresh_panel_of_file();
                self.sync_screen_inhibit(root);
                self.shuffle_when_listed();
                self.controls.emit(VideoControlsBarInput::SetHasMedia(true));
                self.osd_buttons.set_has_media(true, &self.settings);
                // Hand the loaded *path* to the controls bar so the seek-hover
                // preview can render thumbnail frames (local files only).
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
                    big_media_runtime::recent::add_recent_async("video", path.clone());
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
                    .arm(big_media_runtime::saving::VOLUME_SAVE_DELAY, move || {
                        settings.put_video_volume_percent(volume);
                    });
            }
            PlayerEvent::MuteChanged(muted) if !tv => {
                self.controls.emit(VideoControlsBarInput::SetMuted(muted));
            }
            PlayerEvent::MetadataChanged(_) => self.refresh_now_playing(root),
            PlayerEvent::ScreenshotFinished(result) => match result {
                big_media_runtime::player::mpv_backend::ScreenshotResult::Saved {
                    path,
                    durability_confirmed,
                } => {
                    crate::video::ui::menu_dialogs::show_screenshot_result(
                        &self.notice,
                        path,
                        durability_confirmed,
                    );
                }
                big_media_runtime::player::mpv_backend::ScreenshotResult::Failed(error) => {
                    self.notify(
                        &crate::video::ui::menu_dialogs::screenshot_not_saved_message(&error),
                    );
                }
                big_media_runtime::player::mpv_backend::ScreenshotResult::Cancelled => {}
            },
            PlayerEvent::ScreenshotTimedOut => {
                self.notify(&i18n("The screenshot took too long and was not saved"));
            }
            // mpv quit on its own (idle mode "close player" at the end of the
            // playlist): close the window instead of leaving a dead player.
            PlayerEvent::Shutdown => {
                if let Some(root) = root {
                    root.close();
                }
            }
            // The TV plays on its own while the local player idles.
            PlayerEvent::Idle => {
                self.set_opening(false);
                self.settle_renamed_entries();
                if !tv {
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
                // Only an error gets a notice, so the user gets feedback instead
                // of a silent blank screen; every other reason is a normal end.
                match reason {
                    EndReason::Error => {
                        if self.channel_generation == self.open_generation {
                            self.notice.show_action(
                                &no_channel_text(),
                                &i18n("TV Channels"),
                                || super::send_to_shell(VideoShellInput::ShowIptvBrowser),
                            );
                        } else {
                            self.notify(&if self.opening {
                                unreachable_text()
                            } else {
                                unplayable_text()
                            });
                        }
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

    /// Take the length of what plays; the bar's text stays the TV's while `tv`.
    fn show_duration(&mut self, seconds: f64, tv: bool) {
        self.duration_secs = seconds;
        if !tv {
            self.controls
                .emit(VideoControlsBarInput::SetDuration(playback_time(seconds)));
        }
        self.controls
            .emit(VideoControlsBarInput::SetDurationSecs(seconds));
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

    /// Hide the welcome screen while a file plays; it comes back when mpv has
    /// nothing left to play.
    fn hide_welcome_screen(&self) {
        self.start_screen.root.set_visible(false);
    }

    /// Show the welcome screen when no file plays: after a launch with files
    /// none of which played, or once the playlist ended with "Show the start
    /// screen". A black window with nothing to do would be left otherwise.
    pub(super) fn reveal_pending_welcome(&self) {
        // A list that fails to open while a video plays leaves that video on.
        if self.start_screen.root.is_visible() || self.current_file().is_some() {
            return;
        }
        self.start_screen.root.set_visible(true);
        self.idle_bg.show();
        self.controls
            .emit(VideoControlsBarInput::SetHasMedia(false));
        self.osd_buttons.set_has_media(false, &self.settings);
        self.osd.is_welcome_visible.set(true);
        self.osd.show_and_schedule_hide();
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

    /// What the bar under the video asks for.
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

/// Play or pause; held at the end of a file, Play starts over.
pub(in crate::video::ui) fn toggle_play(mpv: &MpvBackend) {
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

#[cfg(test)]
mod tests {
    use super::{seek_fraction, seek_target_secs};

    #[test]
    fn seek_fraction_none_without_known_duration() {
        assert_eq!(seek_fraction(5.0, 0.0), None);
        assert_eq!(seek_fraction(5.0, -1.0), None);
    }

    #[test]
    fn seek_fraction_maps_and_clamps() {
        assert_eq!(seek_fraction(0.0, 100.0), Some(0.0));
        assert_eq!(seek_fraction(50.0, 100.0), Some(0.5));
        assert_eq!(seek_fraction(100.0, 100.0), Some(1.0));
        // Position past the end clamps to 1.0; before start clamps to 0.0.
        assert_eq!(seek_fraction(150.0, 100.0), Some(1.0));
        assert_eq!(seek_fraction(-10.0, 100.0), Some(0.0));
    }

    #[test]
    fn seek_target_none_until_duration_known() {
        assert_eq!(seek_target_secs(0.5, 0.0), None);
        assert_eq!(seek_target_secs(0.5, -1.0), None);
    }

    #[test]
    fn seek_target_scales_fraction_by_duration() {
        assert_eq!(seek_target_secs(0.0, 200.0), Some(0.0));
        assert_eq!(seek_target_secs(0.25, 200.0), Some(50.0));
        assert_eq!(seek_target_secs(1.0, 200.0), Some(200.0));
    }
}
