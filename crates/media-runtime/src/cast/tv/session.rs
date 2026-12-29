//! What a player keeps of the session it started on a TV, beside its
//! [`TvLink`]: the last report, the item it sends next, the catch-up after
//! "Play the TV's Here", and playing along with the TV.

use std::rc::Rc;

use big_media_data::settings::Settings;

use super::{TvLink, TvMedia, saved_height};
use crate::cast::daemon::{PlaybackStart, State, TvTracks};
use crate::player::mpv_backend::MpvBackend;

/// What the player shows after its [`TvLink`] reported a change.
#[derive(Debug)]
pub enum TvChange {
    /// A TV plays the session this player started.
    Playing(State),
    /// The TV moves to another item.
    Switching,
    /// The item played to its end on the TV while the controls drove it.
    Ended(State),
    /// The TV stopped, at the reported position, while the controls drove it.
    Stopped(State),
    /// The session ended after "Use the Player", or none was known.
    Gone,
}

/// One per player, built with the player's [`TvLink`].
pub struct TvSession {
    pub(super) link: Rc<TvLink>,
    settings: Settings,
    /// Sound only: sent as audio, with no frame height.
    audio: bool,
    /// The session's last report, for its sound level and whether it ended.
    pub(super) last: Option<State>,
    was_released: bool,
    /// The receiver that gets the next item the player loads.
    follow: Option<String>,
    /// Seek to the TV's point once its item loads in the player.
    catch_up: bool,
    /// The last change is the first to show the TV playing what a start
    /// sent, which holds the tracks of when the start was asked.
    started: bool,
    /// Playing along with the TV: the mute the player had before.
    here: Option<bool>,
    /// What the desktop's media controls were last told, and when.
    pub(super) announced: Option<(std::time::Instant, super::TvPlayback)>,
}

impl TvSession {
    pub fn new(link: Rc<TvLink>, settings: Settings, audio: bool) -> Self {
        Self {
            link,
            settings,
            audio,
            last: None,
            was_released: false,
            follow: None,
            catch_up: false,
            started: false,
            here: None,
            announced: None,
        }
    }

    /// Read the link after it reported a change.
    pub fn changed(&mut self) -> TvChange {
        let playing = self.link.playing();
        let switching = self.link.switching();
        self.started = playing.is_some() && self.link.take_started();
        let was_released = std::mem::replace(&mut self.was_released, self.link.released());
        let last = match &playing {
            Some(state) => self.last.replace(state.clone()),
            None if switching => None,
            None => self.last.take(),
        };
        change(playing, switching, was_released, last)
    }

    /// Send `source` to `receiver` in place of what it plays, from `seconds`
    /// with the sound of `replaced`, titled as mpv names it, paused when
    /// `paused`. The player pauses so the two do not play over each other.
    pub fn send(
        &self,
        receiver: String,
        mpv: &MpvBackend,
        source: String,
        seconds: f64,
        replaced: Option<&State>,
        paused: bool,
    ) {
        mpv.pause();
        // Sound alone sends no picture size, and no lyrics file as subtitles.
        let (height, tracks, subtitle_style) = if self.audio {
            (0, TvTracks::default(), glib::VariantDict::new(None).end())
        } else {
            (
                saved_height(&self.settings),
                TvTracks::of(mpv),
                crate::cast::daemon::tv_subtitle_style(&self.settings),
            )
        };
        self.link.switch_to(
            receiver,
            TvMedia {
                source,
                title: mpv.get_media_title().unwrap_or_default(),
                audio: self.audio,
                format: mpv.get_file_format(),
                start: PlaybackStart {
                    paused,
                    ..PlaybackStart::with_tv_sound(seconds, replaced, height)
                },
                tracks,
                subtitle_style,
            },
        );
    }

    /// The TV that gets what the person plays: the one the controls drive, or
    /// that is moving to another item.
    pub fn receiver(&self) -> Option<String> {
        if self.link.switching() {
            return self.last.as_ref().map(|state| state.receiver_id.clone());
        }
        self.link.attached().map(|state| state.receiver_id)
    }

    /// The next item the player loads goes to `receiver`: after Next,
    /// Previous, another choice, or the end of one on the TV.
    pub fn follow_next(&mut self, receiver: String) {
        self.follow = Some(receiver);
    }

    /// An item loaded in the player: after [`Self::follow_next`], send it to
    /// the TV from its start.
    pub fn send_loaded(&mut self, mpv: &MpvBackend, source: Option<String>) {
        let (Some(receiver), Some(source)) = (self.follow.take(), source) else {
            return;
        };
        self.send(receiver, mpv, source, 0.0, self.last.as_ref(), false);
    }

    /// Seek to the TV's point once its item loads in the player.
    pub fn start_catch_up(&mut self) {
        self.catch_up = true;
    }

    /// Whether the item that loaded is the one to catch up with.
    pub fn take_catch_up(&mut self) -> bool {
        std::mem::take(&mut self.catch_up)
    }

    /// Whether the last change is the first to show the TV playing what a
    /// start sent.
    pub fn started(&self) -> bool {
        self.started
    }

    /// Whether the player is loading the TV's file to catch up with it.
    pub fn catching_up(&self) -> bool {
        self.catch_up
    }

    /// Whether the player plays along with the TV.
    pub fn here(&self) -> bool {
        self.here.is_some()
    }

    /// Play along with the TV. A player with pictures starts silent: the TV
    /// carries the sound, and both at once would echo, a TV being a second or
    /// more behind.
    pub fn start_here(&mut self, mpv: &MpvBackend) {
        self.here = Some(mpv.get_mute());
        if !self.audio {
            mpv.set_mute(true);
        }
    }

    /// Stop playing along, giving the player the mute it had before; false
    /// when it was not.
    pub fn stop_here(&mut self, mpv: &MpvBackend) -> bool {
        let Some(muted) = self.here.take() else {
            return false;
        };
        mpv.set_mute(muted);
        true
    }
}

/// What a report means: `playing` and `switching` from the link, whether the
/// player was released at the report before, and the session's last state.
fn change(
    playing: Option<State>,
    switching: bool,
    was_released: bool,
    last: Option<State>,
) -> TvChange {
    match (playing, last) {
        (Some(state), _) => TvChange::Playing(state),
        (None, _) if switching => TvChange::Switching,
        (None, Some(last)) if !was_released && last.reached_end() => TvChange::Ended(last),
        (None, Some(last)) if !was_released => TvChange::Stopped(last),
        (None, _) => TvChange::Gone,
    }
}

/// Keep `mpv`, which holds what the TV plays, where the TV is: paused with it,
/// and back on its point when more than a second and a half apart.
pub fn keep_in_step(mpv: &MpvBackend, state: &State) {
    let mut position = mpv.get_position();
    if (position - state.position).abs() > 1.5 {
        mpv.seek_absolute(state.position);
        position = state.position;
    }
    // Held short of the end: mpv reaching it first would move the player on
    // to the next item before the TV is done.
    let at_end = state.duration > 0.0 && position >= state.duration - 2.0;
    if state.paused || at_end {
        if !mpv.is_paused() {
            mpv.pause();
        }
    } else if mpv.is_paused() {
        mpv.play();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(position: f64) -> State {
        State {
            position,
            duration: 100.0,
            ..State::default()
        }
    }

    /// Oracle: the card's documented journeys; an item ends within its last
    /// 3 seconds ([`State::reached_end`]).
    #[test]
    fn report_reads_as_change() {
        let rows = [
            (
                "plays",
                change(Some(at(5.0)), false, false, None),
                "playing",
            ),
            (
                "plays released",
                change(Some(at(5.0)), false, true, Some(at(4.0))),
                "playing",
            ),
            ("next item", change(None, true, false, None), "switching"),
            ("ended", change(None, false, false, Some(at(98.0))), "ended"),
            (
                "stopped",
                change(None, false, false, Some(at(50.0))),
                "stopped",
            ),
            (
                "ended released",
                change(None, false, true, Some(at(99.0))),
                "gone",
            ),
            ("never known", change(None, false, false, None), "gone"),
        ];
        for (case, change, expected) in rows {
            let actual = match change {
                TvChange::Playing(_) => "playing",
                TvChange::Switching => "switching",
                TvChange::Ended(_) => "ended",
                TvChange::Stopped(_) => "stopped",
                TvChange::Gone => "gone",
            };
            assert_eq!(actual, expected, "{case}");
        }
    }
}
