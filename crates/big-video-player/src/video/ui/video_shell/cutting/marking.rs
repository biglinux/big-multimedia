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
use super::marks::{GoOn, Marks};
use super::sound::SoundSource;
use super::tray::{Doing, Tray};
use big_media_runtime::player::mpv_backend::MpvBackend;

/// The end of a piece this near, in seconds, gets a timer of its own: mpv's
/// position is told only ten times a second.
const NEAR: f64 = 0.15;

pub(in crate::video::ui) struct Marking {
    act: Rc<dyn Fn(CutAction)>,
    pub(in crate::video::ui) marks: Marks,
    pub(in crate::video::ui) doing: Doing,
    pub(in crate::video::ui) tray: Tray,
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
            seeking_to: None,
        }
    }

    /// Show the tray for the video at `path`, which `mpv` plays.
    pub(in crate::video::ui) fn open(&mut self, path: &Path, mpv: Option<&MpvBackend>) {
        self.rest();
        self.tray.root.set_visible(true);
        self.tray.graph.open(path);
        self.hear(path, mpv);
    }

    /// Draw the sound that `mpv` plays of the video at `path`.
    pub(in crate::video::ui) fn hear(&self, path: &Path, mpv: Option<&MpvBackend>) {
        let tracks = mpv.map_or_default(MpvBackend::get_track_list);
        self.tray
            .graph
            .set_sound(SoundSource::playing(path, &tracks));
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

    /// Hide the tray and free its graph.
    pub(in crate::video::ui) fn close(&mut self) {
        self.rest();
        self.tray.root.set_visible(false);
        self.tray.graph.close();
    }

    /// Back to marking, with nothing waited for.
    fn rest(&mut self) {
        self.doing = Doing::Marking;
        self.seeking_to = None;
    }

    /// Show the marks and what is being done with them, playback at `position`.
    pub(in crate::video::ui) fn show(&mut self, position: f64) {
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
                Doing::Marking if self.marks.parts().pending().is_some() => {
                    self.marks.give_up();
                }
                Doing::Marking => return None,
            },
            CutAction::Point(time) => {
                self.seek(time, mpv);
                if self.doing == Doing::Marking {
                    self.marks.choose_at(time);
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
                let is_begun = self.marks.parts().pending().is_some();
                let end = self.end_at(position, mpv);
                match action {
                    CutAction::Mark if is_begun => self.marks.finish(end),
                    CutAction::Finish => self.marks.finish(end),
                    _ => self.marks.begin(position),
                }
            }
            CutAction::BeginAt(time) => {
                self.doing = Doing::Marking;
                self.marks.begin(time);
            }
            CutAction::GiveUp => self.marks.give_up(),
            CutAction::Place(cuts) => {
                self.doing = Doing::Marking;
                self.marks.place(&cuts);
            }
            CutAction::SetMode(mode) => self.marks.set_mode(mode),
            CutAction::Undo => self.marks.undo(),
            CutAction::Redo => self.marks.redo(),
            CutAction::Unmark => {
                if let Some(part) = self.marks.parts().selected() {
                    self.marks.unmark(part.id);
                }
            }
            CutAction::UnmarkAt(index) => {
                let id = self.marks.parts().list().get(index).map(|part| part.id);
                if let Some(id) = id {
                    self.marks.unmark(id);
                }
            }
            CutAction::EditParts => {
                if let Some(mpv) = mpv {
                    mpv.pause();
                }
                self.tray.edit_parts(&self.marks, position, &self.act);
            }
            CutAction::Watch => {
                if let Some(outcome) = self.marks.outcome() {
                    self.doing = Doing::Watching;
                    self.play_from(outcome.start(), mpv);
                    return Some(outcome.start());
                }
            }
            CutAction::StopWatching => self.stop_watching(mpv),
            CutAction::Joint { forward } => {
                let outcome = self.marks.outcome();
                if let Some(at) = outcome.and_then(|it| it.beside_joint(position, forward)) {
                    self.play_from(at, mpv);
                    return Some(at);
                }
            }
            _ => {}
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

    fn back_to_marking(&mut self) {
        self.doing = Doing::Marking;
        if self.tray.has_focus() {
            self.tray.focus_step();
        }
    }

    fn stop_watching(&mut self, mpv: Option<&MpvBackend>) {
        if let Some(mpv) = mpv {
            mpv.pause();
        }
        self.back_to_marking();
    }

    pub(in crate::video::ui) fn seek(&mut self, time: f64, mpv: Option<&MpvBackend>) {
        if let Some(mpv) = mpv {
            self.seeking_to = Some(time);
            mpv.seek_absolute(time);
        }
        self.show_position(time);
    }

    fn play_from(&mut self, start: f64, mpv: Option<&MpvBackend>) {
        self.seek(start, mpv);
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
        let mut stop = None;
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
