//! The desktop's media controls while the player's own drive a TV: they show
//! the TV and command it, not the mpv that waits behind it.

use std::time::{Duration, Instant};

use big_media_app::mpris::{MprisCommand, PlaybackStatus, PlayerState};

use super::{TvSession, seek_target};
use crate::cast::daemon::State;

/// Farther than this from where the last report was heading, the TV was moved.
const JUMP_SECS: f64 = 2.0;

/// What the TV does, over what the player says of its own mpv.
#[derive(Clone, Debug, PartialEq)]
pub struct TvPlayback {
    paused: bool,
    position: f64,
    /// `None` until the TV that moves to another item reports its length.
    duration: Option<f64>,
    can_seek: bool,
    volume: Option<f64>,
}

impl TvPlayback {
    /// Replace what mpv gave `player`; the item and the queue stay its own.
    pub fn apply_to(&self, player: &mut PlayerState) {
        player.status = if self.paused {
            PlaybackStatus::Paused
        } else {
            PlaybackStatus::Playing
        };
        player.position_secs = self.position;
        player.duration_secs = self.duration.unwrap_or(player.duration_secs);
        player.volume_pct = self.volume.map_or(player.volume_pct, |level| level * 100.0);
        player.rate = 1.0;
        player.can_play = true;
        player.can_pause = true;
        player.can_seek = self.can_seek;
    }
}

/// What is left for the player to do with a command from the desktop.
#[derive(Debug, PartialEq)]
pub enum TvCommand {
    /// Nothing: the TV took it, or it no longer applies.
    Done,
    /// Move the queue, and `receiver` to the item that loads.
    Skip { forward: bool, receiver: String },
    /// No TV has the controls, or the command is not about playback.
    Player(MprisCommand),
}

enum Order {
    /// For [`super::TvLink::control`].
    Tv(&'static str, f64),
    Shell(TvCommand),
}

impl TvSession {
    /// What the desktop shows while a TV has the controls; `None` when mpv's
    /// own state is the one to show.
    pub fn playback(&self) -> Option<TvPlayback> {
        if self.link.switching() {
            return Some(TvPlayback {
                paused: false,
                position: 0.0,
                duration: None,
                can_seek: false,
                volume: self.last.as_ref().and_then(|state| state.volume),
            });
        }
        self.link.attached().map(|state| TvPlayback {
            paused: state.paused,
            position: state.position,
            duration: Some(state.duration),
            can_seek: state.can_seek && state.duration > 0.0,
            volume: state.volume,
        })
    }

    /// The position to announce after a report: the desktop counts on from the
    /// last one it was told.
    pub fn take_jump(&mut self) -> Option<f64> {
        let now = Instant::now();
        let shown = self.playback();
        let before = std::mem::replace(
            &mut self.announced,
            shown.as_ref().map(|shown| (now, shown.clone())),
        );
        let shown = shown?;
        let moved = before
            .is_none_or(|(at, before)| jumped(&before, now.duration_since(at), shown.position));
        moved.then_some(shown.position)
    }

    /// Send `command` to the TV that has the controls. `track_id` is the item
    /// the desktop shows: a seek meant for an earlier one is dropped.
    pub fn command(&self, command: MprisCommand, track_id: Option<&str>) -> TvCommand {
        let state = self.link.attached();
        if state.is_none() && !self.link.switching() {
            return TvCommand::Player(command);
        }
        match order(state.as_ref(), command, track_id) {
            Order::Tv(command, value) => {
                self.link.control(command, value);
                TvCommand::Done
            }
            Order::Shell(left) => left,
        }
    }
}

fn jumped(before: &TvPlayback, elapsed: Duration, position: f64) -> bool {
    let run = if before.paused {
        0.0
    } else {
        elapsed.as_secs_f64()
    };
    (position - before.position - run).abs() > JUMP_SECS
}

/// `state` is `None` while the TV moves to another item and takes no command.
fn order(state: Option<&State>, command: MprisCommand, track_id: Option<&str>) -> Order {
    let done = Order::Shell(TvCommand::Done);
    let skip = |forward| {
        state.map_or(TvCommand::Done, |state| TvCommand::Skip {
            forward,
            receiver: state.receiver_id.clone(),
        })
    };
    let paused = state.map(|state| state.paused);
    match command {
        MprisCommand::Next => Order::Shell(skip(true)),
        MprisCommand::Previous => Order::Shell(skip(false)),
        MprisCommand::Play | MprisCommand::PlayPause if paused == Some(true) => {
            Order::Tv("play", 0.0)
        }
        MprisCommand::Pause | MprisCommand::PlayPause if paused == Some(false) => {
            Order::Tv("pause", 0.0)
        }
        MprisCommand::Stop if state.is_some() => Order::Tv("stop", 0.0),
        MprisCommand::Seek {
            track_id: meant,
            offset_us,
        } => match state {
            Some(state) if track_id == Some(meant.as_str()) => {
                let target = state.position + offset_us as f64 / 1_000_000.0;
                match seek_target(state, target) {
                    // MPRIS2: past the end acts like Next.
                    Some(_) if target > state.duration => Order::Shell(skip(true)),
                    Some(target) => Order::Tv("seek-to", target),
                    None => done,
                }
            }
            _ => done,
        },
        MprisCommand::SetPosition {
            track_id: meant,
            position_us,
        } => {
            let target = position_us as f64 / 1_000_000.0;
            match state {
                // MPRIS2: a position outside the item does nothing.
                Some(state)
                    if track_id == Some(meant.as_str())
                        && seek_target(state, target) == Some(target) =>
                {
                    Order::Tv("seek-to", target)
                }
                _ => done,
            }
        }
        MprisCommand::SetVolume(level) if state.is_some() => {
            Order::Tv("volume", level.clamp(0.0, 1.0))
        }
        MprisCommand::Play
        | MprisCommand::Pause
        | MprisCommand::PlayPause
        | MprisCommand::Stop
        | MprisCommand::SetVolume(_) => done,
        command @ (MprisCommand::Raise
        | MprisCommand::Quit
        | MprisCommand::OpenUri(_)
        | MprisCommand::SetRate(_)
        | MprisCommand::SetShuffle(_)
        | MprisCommand::SetLoopStatus(_)) => Order::Shell(TvCommand::Player(command)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on_tv(paused: bool) -> State {
        State {
            receiver_id: "tv".into(),
            paused,
            position: 50.0,
            duration: 100.0,
            can_seek: true,
            ..State::default()
        }
    }

    fn ask(state: Option<&State>, command: MprisCommand) -> String {
        match order(state, command, Some("shown")) {
            Order::Tv(command, value) => format!("{command} {value}"),
            Order::Shell(TvCommand::Done) => "done".into(),
            Order::Shell(TvCommand::Skip { forward, receiver }) => {
                format!("skip {forward} {receiver}")
            }
            Order::Shell(TvCommand::Player(_)) => "player".into(),
        }
    }

    fn seek(track: &str, secs: i64) -> MprisCommand {
        MprisCommand::Seek {
            track_id: track.into(),
            offset_us: secs * 1_000_000,
        }
    }

    fn set_position(track: &str, secs: i64) -> MprisCommand {
        MprisCommand::SetPosition {
            track_id: track.into(),
            position_us: secs * 1_000_000,
        }
    }

    /// Oracle: the MPRIS2 Player interface.
    #[test]
    fn commands_reach_the_tv() {
        let (playing, paused) = (on_tv(false), on_tv(true));
        let rows = [
            (&playing, MprisCommand::PlayPause, "pause 0"),
            (&paused, MprisCommand::PlayPause, "play 0"),
            (&playing, MprisCommand::Play, "done"),
            (&paused, MprisCommand::Pause, "done"),
            (&playing, MprisCommand::Stop, "stop 0"),
            (&playing, MprisCommand::Next, "skip true tv"),
            (&playing, MprisCommand::Previous, "skip false tv"),
            (&playing, seek("shown", 10), "seek-to 60"),
            (&playing, seek("shown", -80), "seek-to 0"),
            (&playing, seek("shown", 80), "skip true tv"),
            (&playing, seek("earlier", 10), "done"),
            (&playing, set_position("shown", 30), "seek-to 30"),
            (&playing, set_position("shown", 130), "done"),
            (&playing, set_position("shown", -1), "done"),
            (&playing, set_position("earlier", 30), "done"),
            (&playing, MprisCommand::SetVolume(1.5), "volume 1"),
            (&playing, MprisCommand::Raise, "player"),
            (&playing, MprisCommand::SetShuffle(true), "player"),
        ];
        for (state, command, expected) in rows {
            assert_eq!(ask(Some(state), command.clone()), expected, "{command:?}");
        }
    }

    #[test]
    fn moving_tv_takes_no_playback_command() {
        for command in [
            MprisCommand::Play,
            MprisCommand::PlayPause,
            MprisCommand::Stop,
            MprisCommand::Next,
            seek("shown", 10),
            MprisCommand::SetVolume(0.5),
        ] {
            assert_eq!(ask(None, command.clone()), "done", "{command:?}");
        }
    }

    #[test]
    fn desktop_is_told_of_a_jump_only() {
        let shown = |paused| TvPlayback {
            paused,
            position: 50.0,
            duration: Some(100.0),
            can_seek: true,
            volume: None,
        };
        let five = Duration::from_secs(5);
        assert!(!jumped(&shown(false), five, 55.4));
        assert!(jumped(&shown(false), five, 80.0));
        assert!(jumped(&shown(false), five, 20.0));
        assert!(!jumped(&shown(true), five, 50.0));
        assert!(jumped(&shown(true), five, 55.0));
    }
}
