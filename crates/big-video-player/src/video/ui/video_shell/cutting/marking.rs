//! Marking parts while the video plays: the marks, what is being done with
//! them, the tray that shows it and where playback goes meanwhile. The cutting
//! screen and the editor's window each have one.

use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use gtk::glib;
use gtk::prelude::*;

use super::CutAction;
use super::clock::step_frames;
use super::closer::SoundSource;
use super::edge_control::EdgeStep;
use super::marks::{GoOn, Marks};
use super::parts::Edge;
use super::tray::{Doing, Tray};
use crate::player::mpv_backend::MpvBackend;

/// Seconds played up to an end being adjusted.
const BEFORE_END: f64 = 3.0;
/// The end of a piece this near, in seconds, gets a timer of its own: mpv's
/// position is told only ten times a second.
const NEAR: f64 = 0.15;

pub(in crate::video::ui) struct Marking {
    act: Rc<dyn Fn(CutAction)>,
    pub(in crate::video::ui) marks: Marks,
    pub(in crate::video::ui) doing: Doing,
    pub(in crate::video::ui) tray: Tray,
    /// Pause when playback reaches this time.
    play_until: Option<f64>,
    /// Where playback was sent and is not yet: until then the position told is
    /// the one it leaves.
    seeking_to: Option<f64>,
}

impl Marking {
    pub(in crate::video::ui) fn new(act: &Rc<dyn Fn(CutAction)>) -> Self {
        Self {
            act: Rc::clone(act),
            marks: Marks::default(),
            doing: Doing::default(),
            tray: Tray::new(act),
            play_until: None,
            seeking_to: None,
        }
    }

    /// Show the tray for the video at `path`, which `mpv` plays.
    pub(in crate::video::ui) fn open(&mut self, path: &Path, mpv: Option<&MpvBackend>) {
        self.rest();
        self.tray.root.set_visible(true);
        let file = big_media_engines::url::path_text(path);
        self.tray.reel.set_file(Some(file.into_owned()));
        self.hear(path, mpv);
    }

    /// Look closer at the sound that `mpv` plays of the video at `path`.
    pub(in crate::video::ui) fn hear(&self, path: &Path, mpv: Option<&MpvBackend>) {
        let file = big_media_engines::url::path_text(path).into_owned();
        let tracks = mpv.map_or_default(MpvBackend::get_track_list);
        let sound = SoundSource::playing(path, &tracks);
        self.tray.closer.set_source(Some(file), sound);
    }

    /// Whether the tray shows a video.
    pub(in crate::video::ui) fn is_open(&self) -> bool {
        self.tray.root.get_visible()
    }

    /// Whether playback is on its way to another place.
    pub(in crate::video::ui) fn is_seeking(&self) -> bool {
        self.seeking_to.is_some()
    }

    /// Where playback is on its way to, or `position`, where it is.
    pub(in crate::video::ui) fn heading_to(&self, position: f64) -> f64 {
        self.seeking_to.unwrap_or(position)
    }

    /// Hide the tray and free its pictures.
    pub(in crate::video::ui) fn close(&mut self) {
        self.rest();
        self.tray.root.set_visible(false);
        self.tray.reel.set_file(None);
        self.tray.closer.set_source(None, None);
    }

    /// Back to marking, with nothing waited for.
    fn rest(&mut self) {
        self.doing = Doing::Marking;
        self.play_until = None;
        self.seeking_to = None;
    }

    /// Show the marks and what is being done with them, playback at `position`.
    pub(in crate::video::ui) fn show(&mut self, position: f64) {
        if matches!(self.doing, Doing::Adjusting(_)) && self.marks.parts().selected().is_none() {
            self.doing = Doing::Marking;
        }
        self.marks.was_too_short(position);
        self.tray.show(&self.marks, self.doing, position);
    }

    /// End a part that was only begun where the playhead is, as the tray shows
    /// it; too short a one is given up. Returns the playhead if there was one.
    pub(in crate::video::ui) fn end_begun(&mut self, mpv: Option<&MpvBackend>) -> Option<f64> {
        self.marks.parts().pending()?;
        let position = self.heading_to(mpv.map_or(0.0, MpvBackend::get_position));
        self.marks.finish(self.end_at(position, mpv));
        if self.marks.parts().pending().is_some() {
            self.marks.give_up();
        }
        Some(position)
    }

    /// Change the marks or what is being done with them. Returns where the
    /// playhead is, or is on its way to; nothing when Escape finds no step to
    /// go back from.
    pub(in crate::video::ui) fn change(
        &mut self,
        action: CutAction,
        mpv: Option<&MpvBackend>,
    ) -> Option<f64> {
        let position = self.heading_to(mpv.map_or(0.0, MpvBackend::get_position));
        match action {
            CutAction::Escape => match self.doing {
                Doing::Watching => self.stop_watching(mpv),
                Doing::Adjusting(_) => self.stop_adjusting(),
                Doing::Marking if self.marks.parts().pending().is_some() => {
                    self.marks.give_up();
                }
                Doing::Marking => return None,
            },
            CutAction::Point { time, reach } => {
                self.seek(time, mpv);
                if self.doing == Doing::Marking {
                    self.marks.choose_near(time, reach);
                }
                return Some(time);
            }
            CutAction::SeekBy(seconds) => {
                let duration = self.marks.parts().duration();
                let time = (position + seconds).clamp(0.0, duration);
                self.seek(time, mpv);
                self.tray.tell_time();
                return Some(time);
            }
            CutAction::Neighbor { forward } => {
                if let Some(start) = self.marks.choose_beside(position, forward) {
                    self.seek(start, mpv);
                    self.tray.tell_time();
                    return Some(start);
                }
            }
            CutAction::Frame { forward } => {
                self.play_until = None;
                self.tray.tell_time();
                if let Some(mpv) = mpv {
                    if forward {
                        mpv.frame_step();
                    } else {
                        mpv.frame_back_step();
                    }
                }
            }
            CutAction::Begin | CutAction::Finish | CutAction::Mark => {
                self.doing = Doing::Marking;
                self.play_until = None;
                let is_begun = self.marks.parts().pending().is_some();
                let end = self.end_at(position, mpv);
                match action {
                    CutAction::Mark if is_begun => self.marks.finish(end),
                    CutAction::Finish => self.marks.finish(end),
                    _ => self.marks.begin(position),
                }
            }
            CutAction::GiveUp => self.marks.give_up(),
            CutAction::SetMode(mode) => self.marks.set_mode(mode),
            CutAction::Undo => self.marks.undo(),
            CutAction::Redo => self.marks.redo(),
            CutAction::Unmark => {
                if let Some(part) = self.marks.parts().selected() {
                    self.marks.unmark(part.id);
                }
            }
            CutAction::PlayPart => {
                if let Some(part) = self.marks.parts().selected() {
                    self.play_from(part.start, Some(part.end), mpv);
                    return Some(part.start);
                }
            }
            CutAction::Watch => {
                if let Some(outcome) = self.marks.outcome() {
                    self.doing = Doing::Watching;
                    self.play_from(outcome.start(), None, mpv);
                    return Some(outcome.start());
                }
            }
            CutAction::StopWatching => self.stop_watching(mpv),
            CutAction::Joint { forward } => {
                let outcome = self.marks.outcome();
                if let Some(at) = outcome.and_then(|it| it.beside_joint(position, forward)) {
                    self.play_from(at, None, mpv);
                    return Some(at);
                }
            }
            action => return Some(self.change_edge(action, mpv).unwrap_or(position)),
        }
        Some(position)
    }

    /// Where a part that ends with the playhead at `position` does: the last
    /// picture of the video begins before its end, and belongs to the part.
    fn end_at(&self, position: f64, mpv: Option<&MpvBackend>) -> f64 {
        let Some(mpv) = mpv else {
            return position;
        };
        let duration = self.marks.parts().duration();
        let next = step_frames(position, 1, mpv.estimated_fps(), duration);
        if next >= duration || mpv.eof_reached() {
            duration
        } else {
            position
        }
    }

    /// Place an end of a part. Returns where it is when the playhead goes
    /// there.
    fn change_edge(&mut self, action: CutAction, mpv: Option<&MpvBackend>) -> Option<f64> {
        let chosen = self.marks.parts().selected();
        let held = match self.doing {
            Doing::Adjusting(edge) => chosen.map(|part| (part.id, edge)),
            _ => None,
        };
        let (id, edge, time) = match action {
            CutAction::MoveEdge { id, edge, time } => (id, edge, Some(time)),
            CutAction::StepEdge { id, edge, step } => (id, edge, self.stepped(id, edge, step, mpv)),
            CutAction::Adjust { id, edge } => (id, edge, None),
            CutAction::AdjustChosen => (chosen?.id, Edge::Start, None),
            CutAction::AdjustEnd(edge) => (held?.0, edge, None),
            CutAction::StepHeld(step) => {
                let (id, edge) = held?;
                self.tray.tell_time();
                (id, edge, self.stepped(id, edge, step, mpv))
            }
            CutAction::PlaceHeld(time) => {
                let (id, edge) = held?;
                (id, edge, Some(time))
            }
            CutAction::PlayEdge => {
                let (part, (_, edge)) = (chosen?, held?);
                let from = match edge {
                    Edge::Start => part.start,
                    Edge::End => part.start.max(part.end - BEFORE_END),
                };
                self.play_from(from, Some(part.end), mpv);
                return Some(from);
            }
            CutAction::Done => {
                self.stop_adjusting();
                return None;
            }
            _ => return None,
        };
        self.marks.choose(id);
        let at = match time {
            Some(time) => self.marks.move_edge(id, edge, time)?,
            None => self.marks.edge(id, edge)?,
        };
        if self.doing != Doing::Adjusting(edge) {
            self.doing = Doing::Adjusting(edge);
            self.pause(mpv);
        }
        self.seek(at, mpv);
        if matches!(action, CutAction::Adjust { .. } | CutAction::AdjustChosen) {
            // Shown once the marks are; the focus waits for it.
            let closer = self.tray.closer.downgrade();
            glib::idle_add_local_once(move || {
                if let Some(closer) = closer.upgrade() {
                    closer.grab_focus();
                }
            });
        }
        Some(at)
    }

    /// Where an end of part `id` goes with `step`.
    fn stepped(
        &self,
        id: u64,
        edge: Edge,
        step: EdgeStep,
        mpv: Option<&MpvBackend>,
    ) -> Option<f64> {
        let from = self.marks.edge(id, edge)?;
        Some(match step {
            EdgeStep::Seconds(seconds) => from + f64::from(seconds),
            EdgeStep::Frames(frames) => step_frames(
                from,
                i64::from(frames),
                mpv.map_or(0.0, MpvBackend::estimated_fps),
                self.marks.parts().duration(),
            ),
        })
    }

    fn stop_adjusting(&mut self) {
        self.doing = Doing::Marking;
        self.play_until = None;
        if self.tray.has_focus() {
            self.tray.focus_step();
        }
    }

    fn stop_watching(&mut self, mpv: Option<&MpvBackend>) {
        self.doing = Doing::Marking;
        self.pause(mpv);
        if self.tray.has_focus() {
            self.tray.focus_step();
        }
    }

    pub(in crate::video::ui) fn pause(&mut self, mpv: Option<&MpvBackend>) {
        self.play_until = None;
        if let Some(mpv) = mpv {
            mpv.pause();
        }
    }

    pub(in crate::video::ui) fn seek(&mut self, time: f64, mpv: Option<&MpvBackend>) {
        self.play_until = None;
        if let Some(mpv) = mpv {
            self.seeking_to = Some(time);
            mpv.seek_absolute(time);
        }
        self.show_position(time);
    }

    fn play_from(&mut self, start: f64, until: Option<f64>, mpv: Option<&MpvBackend>) {
        self.seek(start, mpv);
        self.play_until = until;
        if let Some(mpv) = mpv {
            mpv.play();
        }
    }

    fn show_position(&mut self, position: f64) {
        if self.marks.was_too_short(position) {
            self.show(position);
            return;
        }
        let outcome = (self.doing == Doing::Watching)
            .then(|| self.marks.outcome())
            .flatten();
        self.tray.set_position(position, outcome.as_ref());
    }

    /// A seek ended: from here on the position told is of the place asked for.
    pub(in crate::video::ui) fn seek_landed(&mut self) {
        self.seeking_to = None;
    }

    /// Follow playback: the playhead, the end of a part being played, and
    /// what the new video leaves out while it is shown.
    pub(in crate::video::ui) fn follow(
        &mut self,
        position: f64,
        is_playing: bool,
        mpv: Option<&MpvBackend>,
    ) {
        if self.seeking_to.is_some() {
            return;
        }
        let mut stop = self.play_until;
        if self.doing == Doing::Watching
            && let Some(outcome) = self.marks.outcome()
        {
            match outcome.go_on(position) {
                GoOn::Play => stop = outcome.piece_end(position),
                GoOn::Skip(time) => {
                    self.seek(time, mpv);
                    return;
                }
                GoOn::End => {
                    self.end_playback(position, mpv);
                    return;
                }
            }
        } else if stop.is_some_and(|stop| position >= stop) {
            self.pause(mpv);
            stop = None;
        }
        self.show_position(position);
        if let (true, Some(stop), Some(mpv)) = (is_playing, stop, mpv) {
            self.wait_for_piece_end((stop - position) / mpv.get_speed());
        }
    }

    /// Look again when playback should be at the end of a piece, `seconds`
    /// from here, if that comes before mpv tells its position.
    pub(in crate::video::ui) fn wait_for_piece_end(&self, seconds: f64) {
        if (0.0..NEAR).contains(&seconds) {
            let act = Rc::clone(&self.act);
            glib::timeout_add_local_once(Duration::from_secs_f64(seconds), move || {
                act(CutAction::Reached);
            });
        }
    }

    /// The new video, or this one, played to its end, which is at `position`.
    pub(in crate::video::ui) fn end_playback(&mut self, position: f64, mpv: Option<&MpvBackend>) {
        self.seeking_to = None;
        if self.doing == Doing::Watching {
            self.stop_watching(mpv);
            self.show(position);
        } else {
            self.play_until = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn part_begins_where_playback_heads() {
        gtk::init().expect("GTK");
        let act: Rc<dyn Fn(CutAction)> = Rc::new(|_| {});
        let mut marking = Marking::new(&act);
        marking.marks.set_duration(60.0);
        marking.seeking_to = Some(20.0);
        assert_eq!(marking.change(CutAction::Begin, None), Some(20.0));
        assert_eq!(marking.marks.parts().pending(), Some(20.0));
    }
}
