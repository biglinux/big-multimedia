//! MPRIS2 for the video player: mirror mpv state into the snapshot the D-Bus
//! service polls, and turn bus commands into mpv calls.

use super::*;
use big_media_app::mpris::{
    CommandCallback, LoopStatus, Mpris, MprisCommand, PlaybackStatus, PlayerState, StateCallback,
};
use big_media_runtime::cast::tv::{TvCommand, TvPlayback};
use std::sync::{Mutex, PoisonError};

/// Start the service. Commands cross a `Send` channel because the shell's own
/// input type carries GTK objects and cannot leave the main thread.
pub(super) fn build_mpris_service(
    sender: &ComponentSender<VideoShell>,
    state: &Arc<Mutex<PlayerState>>,
    tv: &Arc<Mutex<Option<TvPlayback>>>,
    settings: &Settings,
) -> Mpris {
    let (command_tx, command_rx) = relm4::channel::<MprisCommand>();
    let input = sender.input_sender().clone();
    glib::spawn_future_local(async move {
        // Ends when the service (and with it `command_tx`) is dropped.
        while let Some(command) = command_rx.recv().await {
            if input.send(VideoShellInput::Mpris(command)).is_err() {
                break;
            }
        }
    });
    let command_cb: CommandCallback = Box::new(move |command| command_tx.emit(command));
    let state = state.clone();
    let tv = tv.clone();
    let settings = settings.clone();
    let state_cb: StateCallback = Box::new(move || {
        let mut snapshot = state.lock().unwrap_or_else(PoisonError::into_inner).clone();
        // The settings are the source of truth: every path that changes repeat
        // or shuffle (boot, Preferences, playlist menu, MPRIS) applies them to mpv.
        snapshot.loop_status = match settings.get_string(keys::LOOP_MODE).as_str() {
            "file" => LoopStatus::Track,
            "playlist" => LoopStatus::Playlist,
            _ => LoopStatus::None,
        };
        snapshot.shuffle = settings.get_bool(keys::PLAYLIST_SHUFFLE);
        if let Some(tv) = &*tv.lock().unwrap_or_else(PoisonError::into_inner) {
            tv.apply_to(&mut snapshot);
        }
        snapshot
    });
    Mpris::new(
        "org.mpris.MediaPlayer2.BigVideoPlayer",
        crate::config::video::APP_ID,
        command_cb,
        state_cb,
        false,
    )
}

fn finite(value: f64) -> f64 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

impl VideoShell {
    /// Mirror one mpv event into the MPRIS snapshot. True when the desktop has a
    /// change to be told of, which a position alone is not.
    pub(super) fn mirror_mpris(&mut self, event: &PlayerEvent) -> bool {
        let mpris = &self.mpris;
        let mpv = self.mpv.borrow().clone();
        let mut state = self
            .mpris_state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match event {
            PlayerEvent::FileLoaded(_) => {
                self.mpris_track_seq += 1;
                state.track_id = Some(format!(
                    "/br/com/biglinux/VideoPlayer/Track/{}",
                    self.mpris_track_seq
                ));
                state.position_secs = 0.0;
                state.can_play = true;
                state.can_pause = true;
                if let Some(mpv) = mpv {
                    state.title = mpv.get_media_title().unwrap_or_default();
                    state.duration_secs = finite(mpv.get_duration());
                    state.status = if mpv.is_paused() {
                        PlaybackStatus::Paused
                    } else {
                        PlaybackStatus::Playing
                    };
                    state.can_seek = mpv.is_seekable();
                    (state.can_prev, state.can_next) = self.playlist_neighbors(&mpv);
                    state.volume_pct = finite(mpv.get_volume());
                    state.rate = mpv.get_speed();
                }
            }
            PlayerEvent::MetadataChanged(_) => {
                if let Some(title) = mpv.and_then(|mpv| mpv.get_media_title()) {
                    state.title = title;
                }
            }
            PlayerEvent::PositionChanged(position) => {
                state.position_secs = finite(*position);
                // The folder around an opened file, and any queue change,
                // lands after its `FileLoaded`.
                let neighbors = mpv.map(|mpv| self.playlist_neighbors(&mpv));
                let known = (state.can_prev, state.can_next);
                (state.can_prev, state.can_next) = neighbors.unwrap_or(known);
                // Away from the last frame it was held at, by a seek or Play.
                let resumed = self.playing && state.status == PlaybackStatus::Paused;
                if resumed {
                    state.status = PlaybackStatus::Playing;
                }
                return resumed || (state.can_prev, state.can_next) != known;
            }
            PlayerEvent::DurationChanged(duration) => state.duration_secs = finite(*duration),
            PlayerEvent::PauseChanged(paused) if state.track_id.is_some() => {
                state.status = if *paused || self.ended {
                    PlaybackStatus::Paused
                } else {
                    PlaybackStatus::Playing
                };
            }
            PlayerEvent::VolumeChanged(volume) => state.volume_pct = finite(*volume),
            PlayerEvent::RateChanged(rate) => state.rate = *rate,
            PlayerEvent::Seeked(position) => {
                state.position_secs = finite(*position);
                if self.tv.attached().is_none() {
                    mpris.emit_seeked(state.position_secs);
                }
            }
            // Held on its last frame, the file is still there to play again. One
            // that gives way to the next stays as it is until that loads.
            PlayerEvent::EndFile(_) if self.holds_last_frame(mpv.as_deref()) => {
                state.status = PlaybackStatus::Paused;
            }
            // Nothing is left to resume, so nothing is offered until a file loads
            // again.
            PlayerEvent::Idle => {
                *state = PlayerState {
                    volume_pct: state.volume_pct,
                    rate: state.rate,
                    ..PlayerState::default()
                };
            }
            _ => {}
        }
        true
    }

    /// Whether `keep-open` holds the ended file's last frame instead of going
    /// on to the next entry.
    fn holds_last_frame(&self, mpv: Option<&MpvBackend>) -> bool {
        self.ended
            && mpv.is_some_and(|mpv| {
                mpv.holds_at_end()
                    || self.settings.get_string(keys::KEEP_OPEN) == "always"
                    || !self.playlist_neighbors(mpv).1
            })
    }

    /// Whether the playlist has an entry before and after the playing one;
    /// repeat-playlist wraps past the last entry.
    pub(super) fn playlist_neighbors(&self, mpv: &MpvBackend) -> (bool, bool) {
        let (index, count) = (mpv.get_playlist_pos(), mpv.get_playlist_count());
        let wraps = count > 1 && self.settings.get_string(keys::LOOP_MODE) == "playlist";
        (index > 0, wraps || (index >= 0 && index + 1 < count))
    }

    /// A command from the desktop, for the TV while it has the controls.
    pub(super) fn on_media_control(
        &mut self,
        command: MprisCommand,
        sender: &ComponentSender<Self>,
        window: Option<&gtk::Window>,
    ) {
        let track_id = self
            .mpris_state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .track_id
            .clone();
        match self.tv_session.command(command, track_id.as_deref()) {
            TvCommand::Done => {}
            TvCommand::Skip { forward, receiver } => {
                self.tv_skip(forward, receiver);
            }
            TvCommand::Player(command) => self.handle_mpris_command(command, sender, window),
        }
    }

    /// Show the desktop what the TV does, or mpv again.
    pub(super) fn show_tv_in_mpris(&mut self) {
        let position = self.tv_session.take_jump();
        *self.mpris_tv.lock().unwrap_or_else(PoisonError::into_inner) = self.tv_session.playback();
        if let Some(position) = position {
            self.mpris.emit_seeked(position);
        }
    }

    /// Act on a command from the bus, revalidated against the current snapshot.
    fn handle_mpris_command(
        &self,
        command: MprisCommand,
        sender: &ComponentSender<Self>,
        window: Option<&gtk::Window>,
    ) {
        let state = self
            .mpris_state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let current_track =
            |track_id: &str| state.can_seek && state.track_id.as_deref() == Some(track_id);
        match command {
            MprisCommand::Raise => {
                if let Some(window) = window {
                    window.present();
                }
            }
            MprisCommand::Quit => {
                if let Some(window) = window {
                    crate::settings::saving::quit_window(window);
                }
            }
            MprisCommand::OpenUri(target) => {
                let _ = sender
                    .input_sender()
                    .send(VideoShellInput::OpenFiles(vec![target]));
            }
            command => {
                let Some(mpv) = self.mpv.borrow().clone() else {
                    return;
                };
                match command {
                    MprisCommand::Play => super::playback::play(&mpv, &self.settings),
                    MprisCommand::Pause => mpv.pause(),
                    MprisCommand::PlayPause => super::playback::toggle_play(&mpv, &self.settings),
                    MprisCommand::Stop => mpv.stop(),
                    MprisCommand::Next if state.can_next => mpv.playlist_next(),
                    MprisCommand::Previous if state.can_prev => mpv.playlist_prev(),
                    MprisCommand::Seek {
                        track_id,
                        offset_us,
                    } if current_track(&track_id) => {
                        let target = mpv.get_position() + offset_us as f64 / 1_000_000.0;
                        if state.duration_secs > 0.0 && target > state.duration_secs {
                            if state.can_next {
                                mpv.playlist_next();
                            }
                        } else {
                            mpv.seek_absolute(target.max(0.0));
                        }
                    }
                    MprisCommand::SetPosition {
                        track_id,
                        position_us,
                    } if current_track(&track_id) && position_us >= 0 => {
                        let target = position_us as f64 / 1_000_000.0;
                        if state.duration_secs <= 0.0 || target <= state.duration_secs {
                            mpv.seek_absolute(target);
                        }
                    }
                    MprisCommand::SetVolume(volume) => {
                        let volume_max = f64::from(self.settings.volume_max_percent());
                        mpv.set_volume((volume * 100.0).clamp(0.0, volume_max));
                    }
                    MprisCommand::SetRate(rate) => mpv.set_speed(rate),
                    MprisCommand::SetLoopStatus(status) => self.set_loop_mode(match status {
                        LoopStatus::Track => "file",
                        LoopStatus::Playlist => "playlist",
                        LoopStatus::None => "no",
                    }),
                    MprisCommand::SetShuffle(shuffle) => self.set_shuffle(shuffle),
                    // The rest failed validation.
                    _ => {}
                }
            }
        }
    }
}
