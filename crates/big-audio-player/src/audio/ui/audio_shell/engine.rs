use super::playback::volume_indicator;
use super::*;

/// How far the loaded song is from counting as a play: half of it has to go
/// by, so one resumed in its second half was counted before.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum PlayCount {
    #[default]
    Loaded,
    InFirstHalf,
    Counted,
}

impl PlayCount {
    /// Whether the song at `position` counts now; once until it loads again.
    fn counts_at(&mut self, position: f64, duration: f64) -> bool {
        match self {
            Self::Loaded if position < duration / 2.0 => *self = Self::InFirstHalf,
            Self::InFirstHalf if position >= duration / 2.0 => {
                *self = Self::Counted;
                return true;
            }
            Self::Loaded | Self::InFirstHalf | Self::Counted => {}
        }
        false
    }
}

impl AudioShell {
    /// Add a play to the song in the library, off the main loop.
    fn count_play(&self) {
        let Some(db) = self.db.clone() else {
            return;
        };
        let path = self.current_file.clone();
        gio::spawn_blocking(move || {
            let counted = db
                .lock()
                .map_err(|_| "the library is locked".to_owned())
                .and_then(|conn| queries::count_play(&conn, &path).map_err(|e| e.to_string()));
            if let Err(error) = counted {
                log::warn!("a play was not counted: {error}");
            }
        });
    }

    pub(super) fn handle_player_event(
        &mut self,
        event: PlayerEvent,
        sender: &ComponentSender<Self>,
    ) {
        // While the TV has the transport it shows the TV, not the paused mpv.
        let tv = self.tv.attached().is_some();
        match event {
            // Moving on would take the song away from the cuts being marked.
            PlayerEvent::EndFile(EndReason::Eof) if self.trim_active => self.hold_trimmed_end(),
            // Radio streams never auto-advance the music queue.
            PlayerEvent::EndFile(EndReason::Eof) if !self.is_stream => {
                if self.step_forward() {
                    self.play_current();
                    self.sync_current_to_panels();
                } else {
                    self.handle_mpris_command(MprisCommand::Stop, sender);
                }
            }
            PlayerEvent::MixingInto(path) => {
                self.skip_mixes = false;
                if self.skip_forward() {
                    // The queue may have changed since mpv took its next song.
                    if self
                        .queue
                        .current()
                        .is_some_and(|song| song.file_path == path)
                    {
                        self.show_opened_by_mpv();
                    } else {
                        self.play_current();
                    }
                    self.sync_current_to_panels();
                } else {
                    self.handle_mpris_command(MprisCommand::Stop, sender);
                }
            }
            // Skip a track that could not be opened, but stop once every
            // queued track failed in a row or the queue would come back to the
            // same one (repeat-one, a single track).
            // Every file would fail the same way, so nothing is skipped.
            PlayerEvent::EndFile(EndReason::AudioOutputFailed) => {
                self.failed_loads = 0;
                self.notify(&EndReason::audio_output_failed_notice());
                self.handle_mpris_command(MprisCommand::Stop, sender);
            }
            PlayerEvent::EndFile(EndReason::Error) if !self.is_stream => {
                self.failed_loads += 1;
                report_unplayed(self.current_file.clone(), sender);
                let failed = self.queue.current_index();
                // A track beside the queue is no entry of it: the one after it
                // gets its turn, whatever failed before.
                let next = if self.beside_queue.is_some() {
                    self.failed_loads = 0;
                    self.step_forward()
                } else {
                    self.failed_loads < self.queue.len()
                        && self.queue.advance().is_some()
                        && self.queue.current_index() != failed
                };
                if next {
                    self.play_current();
                    self.sync_current_to_panels();
                } else {
                    self.failed_loads = 0;
                    self.handle_mpris_command(MprisCommand::Stop, sender);
                    self.show_playing_tags(sender);
                }
            }
            PlayerEvent::PauseChanged(paused) => {
                let mut status = self
                    .mpris_state
                    .status
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                // A pause-property echo after Stop does not resume playback.
                if *status != PlaybackStatus::Stopped {
                    *status = if paused {
                        PlaybackStatus::Paused
                    } else {
                        PlaybackStatus::Playing
                    };
                }
                self.is_playing = *status == PlaybackStatus::Playing;
                drop(status);
                if self.is_playing {
                    self.notice
                        .withdraw(&big_media_runtime::sleep_timer::paused_text());
                }
                if !tv {
                    self.show_paused(!self.is_playing);
                }
                self.sync_now_playing();
            }
            PlayerEvent::PositionChanged(secs) => {
                if self.is_playing
                    && !self.is_stream
                    && !self.trim_active
                    && self.play_count.counts_at(secs, self.duration_secs)
                {
                    self.count_play();
                }
                *self
                    .mpris_state
                    .position
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = secs;

                if !tv {
                    self.playback_bar.emit(AudioPlaybackBarInput::SetPosition(
                        time::playback_time(secs),
                    ));
                }
                if !tv && self.duration_secs > 0.0 {
                    self.playback_bar.emit(AudioPlaybackBarInput::SetSeekValue(
                        secs / self.duration_secs * 100.0,
                    ));
                }
                self.feed_trim_playhead(secs);
                self.follow_song_mix(secs);
            }
            PlayerEvent::DurationChanged(secs) => {
                self.duration_secs = secs;
                *self
                    .mpris_state
                    .duration
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = secs;
                if !tv {
                    self.playback_bar
                        .emit(AudioPlaybackBarInput::SetDuration(secs));
                }
                self.feed_trim_duration(secs);
            }
            // The PC's own volume shows only while it plays along with the TV.
            PlayerEvent::VolumeChanged(_) | PlayerEvent::MuteChanged(_)
                if tv && !self.tv_session.here() => {}
            PlayerEvent::VolumeChanged(vol) => {
                *self
                    .mpris_state
                    .volume
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = vol;
                let settings = self.settings.clone();
                self.volume_save
                    .arm(big_media_runtime::settings::VOLUME_SAVE_DELAY, move || {
                        settings.put_audio_volume_percent(vol);
                    });
                let muted = self.mpv.as_ref().is_some_and(|mpv| mpv.get_mute());
                if tv {
                    self.playback_bar
                        .emit(AudioPlaybackBarInput::ShowPcVolume(Some((vol, muted))));
                } else {
                    self.playback_bar.emit(volume_indicator(vol, muted));
                    self.playback_bar
                        .emit(AudioPlaybackBarInput::SetVolumeValue(vol));
                }
            }
            PlayerEvent::MuteChanged(muted) => {
                let vol = *self
                    .mpris_state
                    .volume
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if tv {
                    self.playback_bar
                        .emit(AudioPlaybackBarInput::ShowPcVolume(Some((vol, muted))));
                } else {
                    self.playback_bar.emit(volume_indicator(vol, muted));
                }
            }
            PlayerEvent::FileLoaded(_) => {
                self.failed_loads = 0;
                self.play_count = PlayCount::Loaded;
                if self.is_stream {
                    self.radio_retry.connected(std::time::Instant::now());
                }
                self.withdraw_station_notices();
                for text in unplayed_texts(&self.current_file) {
                    self.notice.withdraw(&text);
                }
                if !self.mpv.as_ref().is_none_or(|mpv| mpv.is_paused()) {
                    self.notice
                        .withdraw(&big_media_runtime::sleep_timer::paused_text());
                }
                self.mpris_state.selected();
                let paused = self.mpv.as_ref().is_none_or(|mpv| mpv.is_paused());
                self.is_playing = !paused;
                if !tv {
                    self.show_paused(paused);
                }
                *self
                    .mpris_state
                    .status
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = if paused {
                    PlaybackStatus::Paused
                } else {
                    PlaybackStatus::Playing
                };
                self.mpris_state.seekable.store(
                    self.mpv.as_ref().is_some_and(|mpv| mpv.is_seekable()),
                    Ordering::Relaxed,
                );
                self.show_trimmed_file();
                self.now_playing_gen = self.now_playing_gen.wrapping_add(1);
                self.sync_now_playing();
                if !self.is_stream {
                    self.save_queue_position();
                }
                self.sync_now_playing_card();
                self.fetch_lyrics_for_current(sender);
                self.push_mpris_metadata(sender);
                self.tv_follow_loaded();
                self.tv_catch_up_loaded();
            }
            PlayerEvent::MetadataChanged(mut tags) if self.is_stream => {
                let song = tags.remove("song").unwrap_or_default().trim().to_owned();
                if song != self.radio_station_name && song != self.radio_song {
                    self.radio_song = song;
                    self.sync_now_playing_card();
                }
            }
            PlayerEvent::Seeked(position) if position.is_finite() && position >= 0.0 => {
                *self
                    .mpris_state
                    .position
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = position;
                if self.tv.attached().is_none() {
                    self.mpris.emit_seeked(position);
                }
            }
            PlayerEvent::RateChanged(rate) if rate.is_finite() && rate > 0.0 => {
                *self
                    .mpris_state
                    .rate
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = rate;
            }
            PlayerEvent::EndFile(EndReason::Eof | EndReason::Error) if self.is_stream => {
                self.radio_dropped(sender);
            }
            PlayerEvent::Shutdown => {
                self.mpris_state.invalidate();
                *self
                    .mpris_state
                    .status
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = PlaybackStatus::Stopped;
            }
            _ => {}
        }
    }
}

/// Build the mpv audio backend, apply persisted audio settings, and spawn the
/// event loop that forwards `PlayerEvent`s into the shell. When the engine
/// fails to initialize, the error is the message that tells the person why.
pub(super) fn build_mpv_backend(
    sender: &ComponentSender<AudioShell>,
    settings: &Settings,
) -> Result<Arc<MpvBackend>, String> {
    let (tx, rx) = async_channel::bounded::<PlayerEvent>(64);
    let mpv = match MpvBackend::new_audio_only_with_output(
        tx,
        &settings.get_string(keys::AUDIO_OUTPUT),
    ) {
        Ok(mpv) => mpv,
        Err(e) => {
            log::error!("failed to initialize mpv audio backend: {e}");
            // mpv accepts any audio output name at start, so only the library itself fails here.
            return Err(i18n(
                "The playback engine could not start: {error}. Update or reinstall the mpv package, then reopen the player.",
            )
            .replace("{error}", &e.to_string()));
        }
    };

    mpv.set_replaygain(&settings.get_string(keys::REPLAYGAIN));
    mpv.set_replaygain_preamp(settings.get_double(keys::REPLAYGAIN_PREAMP));
    // The volume limit goes first: `set_volume` clamps to it.
    big_media_runtime::audio_effects::apply_audio_preferences(settings, &mpv);
    mpv.set_volume(settings.audio_volume_percent());
    mpv.set_gapless(settings.get_bool(keys::GAPLESS_AUDIO));
    mpv.set_song_mixes(settings.get_int(keys::CROSSFADE_SECONDS) > 0);
    mpv.set_save_position(settings.get_bool(keys::RESUME_PLAYBACK));

    let input = sender.input_sender().clone();
    glib::spawn_future_local(async move {
        while let Ok(event) = rx.recv().await {
            if input.send(AudioShellInput::Player(event)).is_err() {
                break;
            }
        }
    });

    Ok(Arc::new(mpv))
}

/// That `file` cannot be read, and that it is not there.
fn unplayed_texts(file: &str) -> [String; 2] {
    let path = big_media_engines::url::media_path(file);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    [
        if big_media_engines::url::is_stream_uri(file) {
            i18n("Could not open “{file}”. Check that the address can be reached, then try again.")
        } else {
            i18n("Could not play “{file}”: it may be unsupported or corrupt.")
        },
        i18n(
            "Could not play “{file}”: the file was moved or deleted, or its drive is not connected.",
        ),
    ]
    .map(|text| text.replace("{file}", &name))
}

/// Say why `file` did not play. Its drive may take long to answer.
fn report_unplayed(file: String, sender: &ComponentSender<AudioShell>) {
    let input = sender.input_sender().clone();
    spawn_blocking_result(
        move || {
            let path = big_media_engines::url::media_path(&file);
            let [refused, missing] = unplayed_texts(&file);
            if big_media_engines::url::is_stream_uri(&file) || path.exists() {
                refused
            } else {
                missing
            }
        },
        move |message| {
            let _ = input.send(AudioShellInput::Notify(message));
        },
    );
}

#[cfg(test)]
mod tests {
    use super::PlayCount;

    #[test]
    fn a_play_counts_once_past_half() {
        let counted = |positions: &[f64]| {
            let mut play = PlayCount::default();
            positions
                .iter()
                .filter(|&&position| play.counts_at(position, 100.0))
                .count()
        };
        assert_eq!(counted(&[0.0, 49.0]), 0);
        assert_eq!(counted(&[0.0, 50.0, 10.0, 60.0, 100.0]), 1);
        assert_eq!(counted(&[70.0, 90.0]), 0);
        assert_eq!(counted(&[70.0, 5.0, 60.0]), 1);
    }
}
