//! The player while a TV plays what it sent: the strip above the transport,
//! the transport showing and driving the TV, the queue following it there,
//! "Listen Here Too", which plays the track here as well, and "Use the
//! Player", which leaves the TV playing and gives the transport back to mpv.

// kept: the rules both players share are `TvSession`'s; the video player's
// copies of what stays here move mpv's playlist and the controls over the video.

use super::playback::volume_indicator;
use super::*;
use crate::cast::daemon::State;
use big_media_runtime::cast::tv::{TvCardAction, TvChange, TvCommand, keep_in_step};

impl AudioShell {
    pub(super) fn on_tv_card(&mut self, action: TvCardAction) {
        match action {
            TvCardAction::Stop => self.tv.stop(),
            TvCardAction::ToggleRelease => self.toggle_tv_release(),
            TvCardAction::Replace => self.replace_tv(),
            TvCardAction::Follow => {
                self.follow_tv();
            }
            TvCardAction::Here => self.toggle_tv_here(),
        }
    }

    /// Whether the player holds the track the TV plays.
    fn holds_the_tvs(&self) -> bool {
        self.tv.source().as_deref() == Some(self.current_file.as_str())
    }

    pub(super) fn on_tv_changed(&mut self) {
        if let Some(failure) = self.tv.take_failure() {
            self.notify(&failure);
        }
        match self.tv_session.changed() {
            TvChange::Playing(state) => {
                if self.tv.released() {
                    self.tv_card.show_released(&state, !self.holds_the_tvs());
                } else if self.tv_session.here() {
                    self.tv_card.show_synced(&state);
                    self.keep_up_with_tv(&state);
                    self.show_tv_in_transport(&state);
                } else {
                    self.tv_card.show(Some(&state));
                    self.show_tv_in_transport(&state);
                }
            }
            TvChange::Switching => self.tv_card.show(None),
            // The track ended on the TV: the next one goes there.
            TvChange::Ended(last) if self.tv_skip(true, last.receiver_id.clone()) => {
                self.tv_card.show(None);
            }
            TvChange::Ended(last) | TvChange::Stopped(last) => {
                self.stop_here();
                self.tv_card.hide();
                self.follow_tv_position(&last);
                self.show_mpv_in_transport();
            }
            TvChange::Gone => {
                self.stop_here();
                self.tv_card.hide();
            }
        }
        if let Some(position) = self.tv_session.take_jump() {
            self.mpris.emit_seeked(position);
        }
    }

    /// A command from the desktop, for the TV while it has the transport.
    pub(super) fn on_media_control(
        &mut self,
        command: MprisCommand,
        sender: &ComponentSender<Self>,
    ) {
        let track_id = self
            .mpris_state
            .track_id
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match self.tv_session.command(command, track_id.as_deref()) {
            TvCommand::Done => {}
            TvCommand::Skip {
                forward: true,
                receiver,
            } => {
                self.without_repeat_one(|shell| shell.tv_skip(true, receiver));
            }
            TvCommand::Skip { receiver, .. } => {
                self.tv_skip(false, receiver);
            }
            TvCommand::Player(command) => self.handle_mpris_command(command, sender),
        }
    }

    /// "Listen Here Too" and back: the player plays the TV's track in step
    /// with it, with its own sound and volume beside the TV's, or stops and
    /// waits with the sound it had.
    fn toggle_tv_here(&mut self) {
        let Some(mpv) = self.mpv.clone() else {
            return;
        };
        if self.tv_session.here() {
            self.stop_here();
            mpv.pause();
        } else {
            self.tv_session.start_here(&mpv);
            self.playback_bar
                .emit(AudioPlaybackBarInput::ShowPcVolume(Some((
                    mpv.get_volume(),
                    mpv.get_mute(),
                ))));
            // The TV's track first; it catches up once loaded.
            if !self.holds_the_tvs() {
                if !self.follow_tv() {
                    self.stop_here();
                }
                return;
            }
        }
        self.on_tv_changed();
    }

    /// Leave "Listen Here Too", giving the player the sound it had.
    fn stop_here(&mut self) {
        if let Some(mpv) = &self.mpv
            && self.tv_session.stop_here(mpv)
        {
            self.playback_bar
                .emit(AudioPlaybackBarInput::ShowPcVolume(None));
        }
    }

    /// Keep the player where the TV is, when it holds the TV's track.
    fn keep_up_with_tv(&self, state: &State) {
        if let Some(mpv) = &self.mpv
            && self.holds_the_tvs()
        {
            keep_in_step(mpv, state);
        }
    }

    /// "Use the Player" (the TV plays on, the player picks up where it is) or
    /// "Control the TV" (the transport drives the TV again, the player pauses).
    fn toggle_tv_release(&mut self) {
        if self.tv.released() {
            if let Some(mpv) = &self.mpv {
                mpv.pause();
            }
            self.tv.attach();
            return;
        }
        let Some(state) = self.tv.attached() else {
            return;
        };
        self.follow_tv_position(&state);
        self.stop_here();
        self.tv.release();
        self.show_mpv_in_transport();
        if let Some(mpv) = &self.mpv {
            mpv.play();
        }
    }

    /// "Show This One on the TV": the TV plays the player's track from where
    /// the player is, and the transport drives the TV again.
    fn replace_tv(&mut self) {
        let (Some(state), Some(mpv)) = (self.tv.playing(), &self.mpv) else {
            return;
        };
        self.tv_session.send(
            state.receiver_id.clone(),
            mpv,
            self.current_file.clone(),
            mpv.get_position(),
            Some(&state),
            false,
        );
    }

    /// "Play the TV's Here": play in the player the track the TV plays, at
    /// the TV's point. The TV plays on; the player stays free. False when the
    /// queue does not hold that track.
    fn follow_tv(&mut self) -> bool {
        let Some(source) = self.tv.source() else {
            return false;
        };
        let Some(index) = self
            .queue
            .tracks()
            .iter()
            .position(|track| track.file_path == source)
        else {
            self.notify(&i18n("The TV's track is no longer in the queue."));
            return false;
        };
        self.tv_session.start_catch_up();
        self.queue.jump_to(index);
        self.play_current();
        self.sync_current_to_panels();
        true
    }

    /// The TV's track loaded after "Play the TV's Here": catch up with it.
    pub(super) fn tv_catch_up_loaded(&mut self) {
        if !self.tv_session.take_catch_up() {
            return;
        }
        if let (Some(mpv), Some(state)) = (&self.mpv, self.tv.playing())
            && self.holds_the_tvs()
        {
            mpv.seek_absolute(state.position);
        }
        self.on_tv_changed();
    }

    /// Transport intents while the TV has the transport. False for the ones
    /// that stay the player's (shuffle, repeat, lyrics, …).
    pub(super) fn tv_playback(&mut self, out: &AudioPlaybackBarOutput, state: State) -> bool {
        match out {
            AudioPlaybackBarOutput::TogglePlay => self.tv.toggle_pause(),
            AudioPlaybackBarOutput::SeekChanged(pct) => {
                self.tv.seek_to(pct / 100.0 * state.duration);
            }
            AudioPlaybackBarOutput::Next => {
                self.without_repeat_one(|shell| shell.tv_skip(true, state.receiver_id));
            }
            AudioPlaybackBarOutput::Previous => {
                self.tv_skip(false, state.receiver_id);
            }
            AudioPlaybackBarOutput::VolumeChanged(vol) => {
                self.tv.set_volume(vol / 100.0);
                if state.muted == Some(true) {
                    self.tv.set_muted(false);
                }
                self.playback_bar.emit(volume_indicator(*vol, false));
            }
            AudioPlaybackBarOutput::VolumeMuteToggled => {
                self.tv.set_muted(state.muted != Some(true));
            }
            _ => return false,
        }
        true
    }

    /// How what the person chose loads: playing here, or held for the TV that
    /// has the transport, which then gets it.
    pub(super) fn status_for_chosen(&mut self) -> PlaybackStatus {
        // "Listen Here Too" opens the TV's own track.
        if self.tv_session.catching_up() {
            return PlaybackStatus::Playing;
        }
        let Some(receiver) = self.tv_session.receiver() else {
            return PlaybackStatus::Playing;
        };
        self.tv_session.follow_next(receiver);
        PlaybackStatus::Paused
    }

    /// Move the queue and send the track that loads to `receiver`. False
    /// when there is nowhere to go, or while the TV still moves to the last
    /// one: that switch would drop this one's.
    fn tv_skip(&mut self, forward: bool, receiver: String) -> bool {
        if self.tv.switching() {
            return false;
        }
        // The hand-over is the loaded track's, and only while the TV plays it.
        let moved = if forward && self.holds_the_tvs() {
            self.step_forward()
        } else if forward {
            self.queue.advance().is_some()
        } else {
            self.step_backward()
        };
        if !moved {
            return false;
        }
        self.tv_session.follow_next(receiver);
        self.play_current_as(PlaybackStatus::Paused);
        self.sync_current_to_panels();
        true
    }

    /// A track loaded after Next/Previous or the end of one: the TV follows.
    pub(super) fn tv_follow_loaded(&mut self) {
        if let Some(mpv) = &self.mpv {
            self.tv_session
                .send_loaded(mpv, Some(self.current_file.clone()));
        }
    }

    /// Seek the player to where the TV is, if it plays the same track.
    fn follow_tv_position(&self, state: &State) {
        if let Some(mpv) = &self.mpv
            && self.holds_the_tvs()
        {
            mpv.seek_absolute(state.position);
        }
    }

    fn show_tv_in_transport(&self, state: &State) {
        let bar = self.playback_bar.sender();
        let _ = bar.send(AudioPlaybackBarInput::SetVolumeOfTv(true));
        let _ = bar.send(AudioPlaybackBarInput::SetLive(
            self.holds_the_tvs() && self.is_stream,
        ));
        self.show_paused(state.paused);
        let _ = bar.send(AudioPlaybackBarInput::SetPosition(time::playback_time(
            state.position,
        )));
        let _ = bar.send(AudioPlaybackBarInput::SetDuration(state.duration));
        if state.duration > 0.0 {
            let _ = bar.send(AudioPlaybackBarInput::SetSeekValue(
                state.position / state.duration * 100.0,
            ));
        }
        if let Some(volume) = state.volume {
            let percent = volume * 100.0;
            let _ = bar.send(AudioPlaybackBarInput::SetVolumeValue(percent));
            let _ = bar.send(volume_indicator(percent, state.muted == Some(true)));
        }
    }

    /// Give the transport back what mpv says, after the TV had it.
    fn show_mpv_in_transport(&self) {
        let Some(mpv) = &self.mpv else {
            return;
        };
        let bar = self.playback_bar.sender();
        let _ = bar.send(AudioPlaybackBarInput::SetVolumeOfTv(false));
        let _ = bar.send(AudioPlaybackBarInput::SetLive(self.is_stream));
        let position = mpv.get_position();
        let volume = mpv.get_volume();
        self.show_paused(mpv.is_paused());
        let _ = bar.send(AudioPlaybackBarInput::SetPosition(time::playback_time(
            position,
        )));
        let _ = bar.send(AudioPlaybackBarInput::SetDuration(self.duration_secs));
        if self.duration_secs > 0.0 {
            let _ = bar.send(AudioPlaybackBarInput::SetSeekValue(
                position / self.duration_secs * 100.0,
            ));
        }
        let _ = bar.send(AudioPlaybackBarInput::SetVolumeValue(volume));
        let _ = bar.send(volume_indicator(volume, mpv.get_mute()));
    }
}
