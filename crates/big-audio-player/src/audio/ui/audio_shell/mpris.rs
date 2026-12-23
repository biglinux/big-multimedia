use super::*;
use big_media_app::mpris::LoopStatus;

impl AudioShell {
    pub(super) fn handle_mpris_command(
        &mut self,
        command: MprisCommand,
        sender: &ComponentSender<Self>,
    ) {
        // Revalidate track-bound commands here, after the D-Bus -> GTK hop.
        let state = self
            .mpris_state
            .snapshot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let current_id = self
            .mpris_state
            .track_id
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match command {
            MprisCommand::Raise => {
                if let Some(window) = self.window() {
                    window.present();
                }
            }
            MprisCommand::Quit => {
                // A quit asked for ends the player; a plain close only hides
                // it to the tray.
                if let Some(window) = self.window() {
                    crate::settings::saving::quit_window(&window);
                }
            }
            MprisCommand::Next | MprisCommand::Previous => {
                if (matches!(command, MprisCommand::Next) && !state.can_next)
                    || (matches!(command, MprisCommand::Previous) && !state.can_prev)
                {
                    return;
                }
                let status = state.status;
                let moved = if matches!(command, MprisCommand::Previous) {
                    self.step_backward()
                } else {
                    self.skip_forward()
                };
                if moved {
                    self.play_current_as(status);
                    self.sync_current_to_panels();
                }
            }
            MprisCommand::Play | MprisCommand::PlayPause => {
                let tuning_in = self.is_stream && self.radio_retry.is_waiting();
                // The toggle reads Pause while a dropped station is tried
                // again, and Play once a pause held the try back.
                let paused = self.mpv.as_ref().is_some_and(|mpv| mpv.is_paused());
                if tuning_in && !paused && matches!(command, MprisCommand::PlayPause) {
                    self.handle_mpris_command(MprisCommand::Stop, sender);
                    return;
                }
                if state.status == PlaybackStatus::Stopped || tuning_in {
                    if self.is_stream && !self.current_file.is_empty() {
                        self.radio_retry.reset();
                        self.mpris_state.invalidate();
                        if let Some(mpv) = &self.mpv {
                            mpv.load_file_with_audio_profile(
                                &self.current_file,
                                TargetSource::List(ListOrigin::Network),
                                AudioCacheProfile::Radio,
                            );
                            mpv.play();
                        }
                    } else {
                        self.play_current();
                    }
                } else if let Some(mpv) = &self.mpv {
                    // Trim mode waits at the end of the song.
                    if mpv.eof_reached() {
                        mpv.seek_absolute(0.0);
                        mpv.play();
                    } else if matches!(command, MprisCommand::PlayPause) {
                        mpv.toggle_pause();
                    } else {
                        mpv.play();
                    }
                }
            }
            MprisCommand::Pause => {
                if let Some(mpv) = &self.mpv {
                    mpv.pause();
                }
            }
            MprisCommand::Stop => {
                self.stop_radio_recording();
                self.radio_retry.stop();
                if self.beside_queue.take().is_some() {
                    if self.queue.is_empty() {
                        self.current_file.clear();
                    }
                    self.now_playing_gen = self.now_playing_gen.wrapping_add(1);
                    self.sync_now_playing_card();
                }
                self.is_playing = false;
                self.duration_secs = 0.0;
                self.mpris_state.invalidate();
                *self
                    .mpris_state
                    .status
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = PlaybackStatus::Stopped;
                self.sync_now_playing();
                *self
                    .mpris_state
                    .position
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = 0.0;
                *self
                    .mpris_state
                    .duration
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = 0.0;
                // A TV that has the transport plays on and keeps showing.
                if self.tv.attached().is_none() {
                    self.show_paused(true);
                    self.playback_bar
                        .emit(AudioPlaybackBarInput::SetPosition("0:00".into()));
                    self.playback_bar
                        .emit(AudioPlaybackBarInput::SetDuration(0.0));
                    self.playback_bar
                        .emit(AudioPlaybackBarInput::SetSeekValue(0.0));
                }
                if let Some(mpv) = &self.mpv {
                    mpv.stop();
                }
            }
            MprisCommand::Seek {
                track_id,
                offset_us,
            } => {
                if current_id.as_deref() != Some(track_id.as_str()) || !state.can_seek {
                    return;
                }
                let target = state.position_secs + offset_us as f64 / 1_000_000.0;
                if state.duration_secs > 0.0 && target > state.duration_secs {
                    if state.can_next {
                        self.handle_mpris_command(MprisCommand::Next, sender);
                    }
                } else if let Some(mpv) = &self.mpv {
                    mpv.seek_absolute_async(target.max(0.0));
                }
            }
            MprisCommand::SetPosition {
                track_id,
                position_us,
            } => {
                if current_id.as_deref() != Some(track_id.as_str())
                    || !state.can_seek
                    || position_us < 0
                {
                    return;
                }
                let target = position_us as f64 / 1_000_000.0;
                if state.duration_secs > 0.0 && target > state.duration_secs {
                    return;
                }
                if let Some(mpv) = &self.mpv {
                    mpv.seek_absolute_async(target);
                }
            }
            MprisCommand::OpenUri(path) => {
                self.cancel_pending_opens();
                self.leave_podcast_mode();
                self.snapshot_queue();
                self.queue
                    .set_tracks(vec![Track::new_external_path(path.clone())]);
                self.play_current();
                self.commit_queue();
                Self::load_external_metadata(vec![path], sender);
            }
            MprisCommand::SetVolume(volume) => {
                if let Some(mpv) = &self.mpv {
                    let volume_max = f64::from(self.settings.volume_max_percent());
                    mpv.set_volume((volume * 100.0).clamp(0.0, volume_max));
                }
            }
            // Through the bar's speed control, which shows it and answers
            // with SpeedChanged.
            MprisCommand::SetRate(rate) => {
                self.playback_bar
                    .emit(AudioPlaybackBarInput::SetSpeed(rate));
            }
            MprisCommand::SetLoopStatus(mode) => {
                self.queue.set_repeat(match mode {
                    LoopStatus::Track => RepeatMode::One,
                    LoopStatus::Playlist => RepeatMode::All,
                    LoopStatus::None => RepeatMode::None,
                });
                self.playback_bar
                    .emit(AudioPlaybackBarInput::SetRepeat(self.queue.repeat()));
            }
            MprisCommand::SetShuffle(shuffle) => {
                self.queue.set_shuffle(shuffle);
                self.playback_bar
                    .emit(AudioPlaybackBarInput::SetShuffleActive(shuffle));
            }
        }
    }

    /// Publish atomically after a whole GTK message, never partially from a bus
    /// callback. Data acquisition is memory-only; no native call or file I/O.
    pub(super) fn publish_mpris_snapshot(&self) {
        let s = &self.mpris_state;
        let status = *s.status.lock().unwrap_or_else(PoisonError::into_inner);
        let track_id = s
            .track_id
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let present = track_id.is_some();
        let operational = self.mpv.is_some();
        let song_after_outside = self.hands_over_to_current() && !self.queue.is_empty();
        let entry_after_current = self.queue.len() > 1
            && (self.queue.shuffle()
                || self.queue.repeat() == RepeatMode::All
                || self
                    .queue
                    .current_index()
                    .is_some_and(|i| i + 1 < self.queue.len()));
        let can_next = song_after_outside || (!self.is_stream && entry_after_current);
        let (title, artist, album) = if self.is_stream {
            (
                self.radio_station_name.clone(),
                i18n("Radio"),
                String::new(),
            )
        } else if let Some(track) = self.loaded_track() {
            (
                track.display_title().into_owned(),
                track.display_artist().to_owned(),
                track.album.clone().unwrap_or_default(),
            )
        } else {
            (String::new(), String::new(), String::new())
        };
        let mut snapshot = PlayerState {
            status,
            track_id,
            position_secs: finite(*s.position.lock().unwrap_or_else(PoisonError::into_inner)),
            // For a station mpv reports what it has buffered.
            duration_secs: if self.is_stream {
                0.0
            } else {
                finite(*s.duration.lock().unwrap_or_else(PoisonError::into_inner))
            },
            volume_pct: finite(*s.volume.lock().unwrap_or_else(PoisonError::into_inner)),
            rate: *s.rate.lock().unwrap_or_else(PoisonError::into_inner),
            title,
            artist,
            album,
            art_url: s
                .art_url
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
            loop_status: match self.queue.repeat() {
                RepeatMode::None => LoopStatus::None,
                RepeatMode::One => LoopStatus::Track,
                RepeatMode::All => LoopStatus::Playlist,
            },
            shuffle: self.queue.shuffle(),
            can_next: operational && can_next,
            can_prev: operational
                && !self.is_stream
                && (self.queue.len() > 1
                    || (self.beside_queue.is_some() && !self.queue.is_empty())),
            can_play: operational
                && (present
                    || !self.queue.is_empty()
                    || (self.is_stream && !self.current_file.is_empty())),
            can_pause: operational && present,
            can_seek: operational && present && s.seekable.load(Ordering::Relaxed),
        };
        // Between two songs the desktop keeps showing the one that ended.
        let next_song_loads =
            snapshot.status != PlaybackStatus::Stopped && !present && !self.is_stream;
        if let Some(tv) = self.tv_session.playback() {
            tv.apply_to(&mut snapshot);
        }
        *s.snapshot.lock().unwrap_or_else(PoisonError::into_inner) = snapshot;
        if !next_song_loads {
            self.mpris.sync();
        }
    }
}
fn finite(x: f64) -> f64 {
    if x.is_finite() { x.max(0.0) } else { 0.0 }
}

pub(super) fn build_mpris_service(
    sender: &ComponentSender<AudioShell>,
    state: &Arc<SharedMprisState>,
    settings: &Settings,
) -> Mpris {
    let input = sender.input_sender().clone();
    let command_cb: CommandCallback = Box::new(move |command| {
        let _ = input.send(AudioShellInput::MprisCommand(command));
    });
    let state = state.clone();
    let state_cb: StateCallback = Box::new(move || {
        state
            .snapshot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    });
    Mpris::new(
        "org.mpris.MediaPlayer2.BigAudioPlayer",
        crate::config::audio::APP_ID,
        command_cb,
        state_cb,
        settings.get_bool(keys::TASKBAR_PROGRESS),
    )
}
