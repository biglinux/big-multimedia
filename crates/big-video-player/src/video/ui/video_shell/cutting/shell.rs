//! Shell-side cutting (`impl VideoShell`): enter and leave the screen, mark at
//! the live mpv position, show the result and save it.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use adw::prelude::*;
use big_media_convert::{Cancel, Cut, Error, VideoCut};
use big_relm4_components::task::spawn_blocking_result;
use relm4::{ComponentController, ComponentSender};

use super::super::VideoShell;
use super::super::edit::clock::step_frames;
use super::super::edit::save_plan::{SaveTarget, left_out};
use super::super::edit::shell::apply_video_inset;
use super::super::edit::{Edge, EditAction};
use super::closer::SoundSource;
use super::edge_control::EdgeStep;
use super::marks::GoOn;
use super::save_dialog::{SaveDialog, SaveRequest};
use super::saving::{Change, Saving, adjust_for, takeable};
use super::tray::{Doing, outcome_title, outcome_words};
use super::{CutAction, ProgressSteps};
use crate::i18n::i18n;
use crate::player::mpv_backend::TrackStream;
use crate::video::ui::filters::job_shader_effects;
use crate::video::ui::video_controls_bar::{VideoControlsBarInput, VideoControlsBarOutput};

/// Seconds played up to an end being adjusted.
const BEFORE_END: f64 = 3.0;
/// The end of a piece this near, in seconds, gets a timer of its own: mpv's
/// position is told only ten times a second.
const NEAR: f64 = 0.15;

impl VideoShell {
    /// Act on what the person did on the cutting screen.
    pub(in crate::video::ui::video_shell) fn on_cut(
        &mut self,
        action: CutAction,
        root: Option<&adw::ApplicationWindow>,
        sender: &ComponentSender<Self>,
    ) {
        match action {
            // Saving goes on after the screen is left.
            CutAction::Write { cut, wanted } => self.write_cut(*cut, wanted),
            CutAction::CancelSaving => {
                if let Some(Saving::Writing { cancel, .. }) = &self.cut.saving {
                    cancel.cancel();
                }
            }
            CutAction::SavingProgress(now) => {
                if let Some(Saving::Writing { fraction, .. }) = &mut self.cut.saving {
                    *fraction = now;
                }
                self.show_saving();
            }
            CutAction::SavingEnded(ended) => self.cut_saved(ended),
            CutAction::DialogClosed => {
                self.cut.dialog = None;
                if !self.cut.is_writing() {
                    self.cut.saving = None;
                    self.cut.request = None;
                }
                self.cut.show_header();
            }
            CutAction::OpenSaved(path) => {
                self.close_save_dialog();
                self.open_files(&[path.to_string_lossy().into_owned()], sender);
            }
            CutAction::HandOver { changes } => self.hand_over(changes, sender),
            CutAction::Toggle if self.edit.active.get() => self.leave_edit(),
            CutAction::Toggle if !self.cut.active.get() => self.enter_cut(sender),
            _ if !self.cut.active.get() => {}
            CutAction::Toggle | CutAction::Leave => self.leave_cut(),
            CutAction::OpenEditor => {
                self.leave_cut();
                self.edit
                    .take_marks(self.cut.marks.parts(), self.cut.marks.mode());
                self.on_edit(EditAction::Toggle, root, sender);
            }
            CutAction::Save => self.present_cut_save(root),
            CutAction::Relayout => self.relayout_cut(),
            CutAction::TogglePlay => {
                self.on_controls(VideoControlsBarOutput::TogglePlay, root);
            }
            CutAction::Reached => self.feed_cut_position(self.edit_position()),
            CutAction::Seek(time) => self.seek_cut(time),
            action => {
                let may_hide_strip = !matches!(action, CutAction::MoveEdge { .. });
                let at = self.change_marks(action);
                if self.cut.active.get() {
                    self.cut.show(at);
                    if may_hide_strip {
                        self.fit_tray();
                    }
                }
            }
        }
    }

    /// Change the marks or what is being done with them. Returns where the
    /// playhead is, or is on its way to.
    fn change_marks(&mut self, action: CutAction) -> f64 {
        let position = self.edit_position();
        match action {
            CutAction::Escape => match self.cut.doing {
                Doing::Watching => self.stop_watching(),
                Doing::Adjusting(_) => self.stop_adjusting(),
                Doing::Marking if self.cut.marks.parts().pending().is_some() => {
                    self.cut.marks.give_up();
                }
                Doing::Marking => self.leave_cut(),
            },
            CutAction::Point(time) => {
                self.seek_cut(time);
                if self.cut.doing == Doing::Marking {
                    let parts = self.cut.marks.parts().list();
                    let under = parts
                        .iter()
                        .find(|part| (part.start..=part.end).contains(&time))
                        .map(|part| part.id);
                    if let Some(id) = under {
                        self.cut.marks.choose(id);
                    }
                }
                return time;
            }
            CutAction::Frame { forward } => {
                self.cut.play_until = None;
                if let Some(mpv) = self.mpv.borrow().as_ref() {
                    if forward {
                        mpv.frame_step();
                    } else {
                        mpv.frame_back_step();
                    }
                }
            }
            CutAction::Begin | CutAction::Finish | CutAction::Mark => {
                self.cut.doing = Doing::Marking;
                self.cut.play_until = None;
                let is_begun = self.cut.marks.parts().pending().is_some();
                match action {
                    CutAction::Mark if is_begun => self.cut.marks.finish(position),
                    CutAction::Finish => self.cut.marks.finish(position),
                    _ => self.cut.marks.begin(position),
                }
            }
            CutAction::GiveUp => self.cut.marks.give_up(),
            CutAction::SetMode(mode) => self.cut.marks.set_mode(mode),
            CutAction::Undo => self.cut.marks.undo(),
            CutAction::Redo => self.cut.marks.redo(),
            CutAction::Unmark => {
                if let Some(part) = self.cut.marks.parts().selected() {
                    self.cut.marks.unmark(part.id);
                }
            }
            CutAction::PlayPart => {
                if let Some(part) = self.cut.marks.parts().selected() {
                    self.play_from(part.start, Some(part.end));
                    return part.start;
                }
            }
            CutAction::Watch => {
                if let Some(outcome) = self.cut.marks.outcome() {
                    self.cut.doing = Doing::Watching;
                    self.play_from(outcome.start(), None);
                    return outcome.start();
                }
            }
            CutAction::StopWatching => self.stop_watching(),
            CutAction::Joint { forward } => {
                let outcome = self.cut.marks.outcome();
                if let Some(at) = outcome.and_then(|it| it.beside_joint(position, forward)) {
                    self.play_from(at, None);
                    return at;
                }
            }
            action => return self.change_edge(action).unwrap_or(position),
        }
        position
    }

    /// Place an end of a part. Returns where it is when the playhead goes
    /// there.
    fn change_edge(&mut self, action: CutAction) -> Option<f64> {
        let chosen = self.cut.marks.parts().selected();
        let held = match self.cut.doing {
            Doing::Adjusting(edge) => chosen.map(|part| (part.id, edge)),
            _ => None,
        };
        let (id, edge, time) = match action {
            CutAction::MoveEdge { id, edge, time } => (id, edge, Some(time)),
            CutAction::StepEdge { id, edge, step } => (id, edge, self.stepped(id, edge, step)),
            CutAction::Adjust { id, edge } => (id, edge, None),
            CutAction::AdjustChosen => (chosen?.id, Edge::Start, None),
            CutAction::AdjustEnd(edge) => (held?.0, edge, None),
            CutAction::StepHeld(step) => {
                let (id, edge) = held?;
                (id, edge, self.stepped(id, edge, step))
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
                self.play_from(from, Some(part.end));
                return Some(from);
            }
            CutAction::Done => {
                self.stop_adjusting();
                return None;
            }
            _ => return None,
        };
        self.cut.marks.choose(id);
        let at = match time {
            Some(time) => self.cut.marks.move_edge(id, edge, time)?,
            None => self.cut.marks.edge(id, edge)?,
        };
        if self.cut.doing != Doing::Adjusting(edge) {
            self.cut.doing = Doing::Adjusting(edge);
            self.pause_cut();
        }
        self.seek_cut(at);
        if matches!(action, CutAction::Adjust { .. } | CutAction::AdjustChosen) {
            // Shown once the marks are; the focus waits for it.
            let tray = self.cut.tray.closer.downgrade();
            gtk::glib::idle_add_local_once(move || {
                if let Some(closer) = tray.upgrade() {
                    closer.grab_focus();
                }
            });
        }
        Some(at)
    }

    /// Where an end of part `id` goes with `step`.
    fn stepped(&self, id: u64, edge: Edge, step: EdgeStep) -> Option<f64> {
        let from = self.cut.marks.edge(id, edge)?;
        Some(match step {
            EdgeStep::Seconds(seconds) => from + f64::from(seconds),
            EdgeStep::Frames(frames) => {
                let fps = self
                    .mpv
                    .borrow()
                    .as_ref()
                    .map_or(0.0, |mpv| mpv.estimated_fps());
                step_frames(
                    from,
                    i64::from(frames),
                    fps,
                    self.cut.marks.parts().duration(),
                )
            }
        })
    }

    fn stop_adjusting(&mut self) {
        self.cut.doing = Doing::Marking;
        self.cut.play_until = None;
        if self.cut.tray.has_focus() {
            self.cut.tray.focus_step();
        }
    }

    fn stop_watching(&mut self) {
        self.cut.doing = Doing::Marking;
        self.pause_cut();
        if self.cut.tray.has_focus() {
            self.cut.tray.focus_step();
        }
    }

    fn pause_cut(&mut self) {
        self.cut.play_until = None;
        if let Some(mpv) = self.mpv.borrow().as_ref() {
            mpv.pause();
        }
    }

    fn seek_cut(&mut self, time: f64) {
        self.cut.play_until = None;
        if let Some(mpv) = self.mpv.borrow().as_ref() {
            self.cut.is_seeking = true;
            mpv.seek_absolute(time);
        }
        self.show_cut_position(time);
    }

    fn play_from(&mut self, start: f64, until: Option<f64>) {
        self.seek_cut(start);
        self.cut.play_until = until;
        if let Some(mpv) = self.mpv.borrow().as_ref() {
            mpv.play();
        }
    }

    fn show_cut_position(&self, position: f64) {
        let outcome = (self.cut.doing == Doing::Watching)
            .then(|| self.cut.marks.outcome())
            .flatten();
        self.cut.tray.set_position(position, outcome.as_ref());
    }

    /// A seek ended at `position`: from here on it is of the place asked for.
    pub(in crate::video::ui::video_shell) fn cut_seek_landed(&mut self, position: f64) {
        self.cut.is_seeking = false;
        self.feed_cut_position(position);
    }

    /// Follow playback: the playhead, the end of a part being played, and
    /// what the new video leaves out while it is shown.
    pub(in crate::video::ui::video_shell) fn feed_cut_position(&mut self, position: f64) {
        if !self.cut.active.get() || self.cut.is_seeking {
            return;
        }
        let mut stop = self.cut.play_until;
        if self.cut.doing == Doing::Watching
            && let Some(outcome) = self.cut.marks.outcome()
        {
            match outcome.go_on(position) {
                GoOn::Play => stop = outcome.piece_end(position),
                GoOn::Skip(time) => {
                    self.seek_cut(time);
                    return;
                }
                GoOn::End => {
                    self.end_cut_playback();
                    return;
                }
            }
        } else if stop.is_some_and(|stop| position >= stop) {
            self.pause_cut();
            stop = None;
        }
        self.show_cut_position(position);
        if let Some(stop) = stop {
            self.wait_for_piece_end(stop - position);
        }
    }

    /// Look again when playback should be at the end of a piece, `seconds` of
    /// the video ahead, if that comes before mpv tells its position.
    fn wait_for_piece_end(&self, seconds: f64) {
        let Some(speed) = self.mpv.borrow().as_ref().map(|mpv| mpv.get_speed()) else {
            return;
        };
        let wait = seconds / speed;
        if self.playing && (0.0..NEAR).contains(&wait) {
            let act = Rc::clone(&self.cut.act);
            gtk::glib::timeout_add_local_once(Duration::from_secs_f64(wait), move || {
                act(CutAction::Reached);
            });
        }
    }

    /// The new video, or this one, played to its end.
    pub(in crate::video::ui::video_shell) fn end_cut_playback(&mut self) {
        self.cut.is_seeking = false;
        if !self.cut.active.get() {
            return;
        }
        if self.cut.doing == Doing::Watching {
            self.stop_watching();
            self.cut.show(self.edit_position());
        } else {
            self.cut.play_until = None;
        }
    }

    fn enter_cut(&mut self, sender: &ComponentSender<Self>) {
        let Some(path) = self.current_local_input() else {
            self.notify(&i18n("Open a video file on this computer to cut it"));
            return;
        };
        let duration = self.edit_duration();
        if duration <= 0.0 {
            self.notify(&i18n("This video has no length to cut"));
            return;
        }
        self.close_panel(sender);
        self.playlist_panel.hide();
        self.cut.active.set(true);
        self.bars_pinned.set(true);
        let is_paused = self.mpv.borrow().as_ref().is_none_or(|mpv| {
            mpv.hold_at_end(true);
            mpv.is_paused()
        });
        self.cut.show_file(self.current_file());
        self.cut.marks.set_duration(duration);
        self.cut.doing = Doing::Marking;
        self.cut.is_seeking = false;
        if let Some(header) = &self.cut.header {
            header.set_cutting(true);
        }
        self.controls.emit(VideoControlsBarInput::SetCutting(true));
        self.cut.tray.root.set_visible(true);
        self.cut.tray.set_paused(is_paused || self.ended);
        let file = big_media_engines::url::path_text(&path).into_owned();
        self.cut.tray.reel.set_file(Some(file.clone()));
        self.cut
            .tray
            .closer
            .set_source(Some(file), self.playing_sound());
        self.osd.show_and_schedule_hide();
        self.cut.show(self.edit_position());
        self.cut.tray.measure_names();
        self.relayout_cut();
        self.cut.tray.focus_step();
    }

    /// The audio track playing, or the video's first with the sound off.
    fn playing_sound(&self) -> Option<SoundSource> {
        let tracks = self.mpv.borrow().as_ref()?.get_track_list();
        if !tracks.iter().any(|track| track.track_type == "audio") {
            return None;
        }
        let stream = TrackStream::selected(&tracks, "audio").unwrap_or(TrackStream {
            file: None,
            index: 0,
        });
        let path = match &stream.file {
            Some(file) => big_media_engines::url::local_path(file),
            None => self.current_local_input(),
        };
        Some(SoundSource {
            path: path?,
            track: stream.index,
        })
    }

    pub(in crate::video::ui::video_shell) fn leave_cut(&mut self) {
        if !self.cut.active.replace(false) {
            return;
        }
        self.bars_pinned.set(false);
        self.cut.play_until = None;
        self.cut.doing = Doing::Marking;
        self.release_held_end();
        let refocus = self.cut.has_focus();
        if let Some(header) = &self.cut.header {
            header.set_cutting(false);
        }
        self.cut.tray.root.set_visible(false);
        self.cut.tray.reel.set_file(None);
        self.cut.tray.closer.set_source(None, None);
        self.controls.emit(VideoControlsBarInput::SetCutting(false));
        if refocus {
            self.controls.emit(VideoControlsBarInput::FocusEditButton);
        }
        apply_video_inset(&self.main_overlay, 0, 0);
        self.subtitle_lift.apply();
        self.osd.show_and_schedule_hide();
    }

    fn relayout_cut(&self) {
        self.fit_tray();
        self.inset_between_bars();
    }

    fn fit_tray(&self) {
        self.cut
            .tray
            .fit(self.cut.doing, self.main_overlay.height());
    }

    /// The length of the file shown is known, or changed.
    pub(in crate::video::ui::video_shell) fn feed_cut_duration(&mut self, duration: f64) {
        // The next file's length can come before it has loaded.
        if duration > 0.0 && self.cut.file == self.current_file() {
            self.cut.marks.set_duration(duration);
            if self.cut.active.get() {
                self.cut.show(self.edit_position());
            }
        }
    }

    /// A file loaded: the screen closes, and each video keeps its own marks.
    pub(in crate::video::ui::video_shell) fn show_cut_file(&mut self) {
        self.leave_cut();
        self.cut.show_file(self.current_file());
    }

    fn present_cut_save(&mut self, root: Option<&adw::ApplicationWindow>) {
        let Some(root) = root else {
            return;
        };
        if !self.cut.is_writing() {
            let Some(request) = self.cut_save_request() else {
                return;
            };
            self.cut.saving = None;
            self.cut.request = Some(request);
        }
        let Some(request) = self.cut.request.clone() else {
            return;
        };
        self.pause_cut();
        let act = Rc::clone(&self.cut.act);
        let dialog = SaveDialog::present(root, request, &self.cut.act, move || {
            act(CutAction::DialogClosed);
        });
        match &self.cut.saving {
            Some(saving) => dialog.show(saving),
            None => dialog.look_into(),
        }
        self.cut.dialog = Some(dialog);
    }

    fn cut_save_request(&self) -> Option<SaveRequest> {
        let marks = &self.cut.marks;
        let (outcome, path) = (marks.outcome()?, self.current_local_input()?);
        let shown = self.player_changes();
        let effects = self.mpv.borrow().as_ref().map_or((None, None), |mpv| {
            job_shader_effects(mpv, &self.render_profile())
        });
        Some(SaveRequest {
            path,
            kept: marks
                .kept()
                .into_iter()
                .map(|(start, stop)| Cut { start, stop })
                .collect(),
            mode: marks.mode(),
            title: outcome_title(&outcome),
            words: outcome_words(marks.mode(), marks.parts().list().len()),
            player_only: left_out(&shown, &self.player_only_sound(), SaveTarget::Video),
            changes: takeable(shown, effects),
        })
    }

    fn close_save_dialog(&mut self) {
        if let Some(dialog) = self.cut.dialog.take() {
            dialog.close();
        }
    }

    /// Hand the marked video to the converter, which makes it again.
    fn hand_over(&mut self, changes: Vec<Change>, sender: &ComponentSender<Self>) {
        let request = self.cut.request.clone();
        self.close_save_dialog();
        let Some(request) = request else {
            return;
        };
        if self.current_local_input().as_ref() != Some(&request.path) {
            self.notify(&i18n("The video changed before saving; nothing was sent"));
            return;
        }
        let ranges: Vec<(f64, f64)> = request
            .kept
            .iter()
            .map(|part| (part.start, part.stop))
            .collect();
        let adjust = adjust_for(changes, self.video_transform.source_colors());
        self.hand_video_job(&ranges, adjust, sender);
        self.leave_cut();
    }

    /// Save the new video on a worker, which goes on with the dialog, the
    /// screen or the window closed.
    fn write_cut(&mut self, cut: VideoCut, wanted: std::path::PathBuf) {
        if self.cut.is_writing() {
            return;
        }
        if let Some(told) = self.cut.told.take() {
            self.notice.withdraw(&told);
        }
        let cancel = Arc::<Cancel>::default();
        self.cut.saving = Some(Saving::Writing {
            name: wanted
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            fraction: 0.0,
            cancel: Arc::clone(&cancel),
        });
        self.show_saving();
        let (sender, progress) = async_channel::unbounded();
        let act = Rc::clone(&self.cut.act);
        gtk::glib::spawn_future_local(async move {
            while let Ok(fraction) = progress.recv().await {
                act(CutAction::SavingProgress(fraction));
            }
        });
        // The program stays until the file is whole.
        let hold = gio::Application::default().map(|app| app.hold());
        let act = Rc::clone(&self.cut.act);
        spawn_blocking_result(
            move || {
                let steps = ProgressSteps {
                    last: Cell::new(0),
                    sender,
                };
                cut.save(&wanted, &cancel, &|fraction| steps.report(fraction))
            },
            move |saved| {
                let _hold = hold;
                act(CutAction::SavingEnded(saved.map_err(|error| {
                    if error == Error::Cancelled {
                        return None;
                    }
                    log::warn!("the new video was not saved: {error:?}");
                    Some(error.to_string())
                })));
            },
        );
    }

    fn cut_saved(&mut self, ended: Result<std::path::PathBuf, Option<String>>) {
        self.cut.saving = match ended {
            Ok(path) => Some(Saving::Saved(path)),
            Err(Some(message)) => Some(Saving::Failed(message)),
            Err(None) => None,
        };
        if self.cut.dialog.is_some() {
            if self.cut.saving.is_none() {
                self.close_save_dialog();
            }
            self.show_saving();
            return;
        }
        self.cut.request = None;
        self.cut.told = match self.cut.saving.take() {
            Some(Saving::Saved(path)) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                Some(i18n("New video ready: {name}").replace("{name}", &name))
            }
            Some(Saving::Failed(message)) => Some(format!(
                "{}: {message}",
                i18n("The new video was not saved")
            )),
            _ => None,
        };
        if let Some(told) = &self.cut.told {
            self.notify(told);
        }
        self.cut.show_header();
    }

    fn show_saving(&self) {
        if let (Some(dialog), Some(saving)) = (&self.cut.dialog, &self.cut.saving) {
            dialog.show(saving);
        }
        self.cut.show_header();
    }
}
