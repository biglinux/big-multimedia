//! Shell-side cutting (`impl VideoShell`): enter and leave the screen, mark at
//! the live mpv position, show the result and save it.

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicI64;

use adw::prelude::*;
use big_media_app::files::file_name;
use big_media_convert::{Cancel, Error, VideoCut};
use big_media_data::i18n::i18n;
use big_media_data::settings::keys;
use big_relm4_components::task::spawn_blocking_result;
use big_video_converter::Edits;
use relm4::{ComponentController, ComponentSender};

use super::super::VideoShell;
use super::super::adjustments::{self, Adjustment};
use super::super::edits::edits_of;
use super::super::osd::controls_bar_height;
use super::save_dialog::{SaveDialog, SaveRequest};
use super::saving::{Change, Saving, edits_for, left_out, takeable, turned};
use super::{CutAction, ProgressSteps};
use crate::video::ui::filters::{ShaderEffects, shader_effects};
use crate::video::ui::marking::pictures::Changed;
use crate::video::ui::marking::tray::outcome_words;
use crate::video::ui::video_controls_bar::{VideoControlsBarInput, VideoControlsBarOutput};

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
            CutAction::HandOver { changes } => self.hand_over(changes),
            CutAction::Toggle if !self.cut.active.get() => self.enter_cut(),
            _ if !self.cut.active.get() => {}
            CutAction::Toggle | CutAction::Leave => self.leave_cut(),
            CutAction::OpenEditor => {
                self.end_begun_part();
                self.edit_playing();
                self.leave_cut();
            }
            CutAction::Save => self.present_cut_save(root),
            CutAction::Relayout => self.relayout_cut(),
            CutAction::TogglePlay => {
                self.on_controls(VideoControlsBarOutput::TogglePlay, root);
            }
            CutAction::Reached => self.feed_cut_position(self.position()),
            CutAction::Seek(time) => {
                let mpv = self.mpv.borrow().clone();
                self.cut.marking.seek(time, mpv.as_deref());
            }
            action => {
                let mpv = self.mpv.borrow().clone();
                let Some(at) = self.cut.marking.change(action, mpv.as_deref()) else {
                    self.leave_cut();
                    return;
                };
                self.cut.show(at);
            }
        }
    }

    /// A seek ended at `position`: from here on it is of the place asked for.
    pub(in crate::video::ui::video_shell) fn cut_seek_landed(&mut self, position: f64) {
        self.cut.marking.seek_landed();
        self.feed_cut_position(position);
    }

    /// Follow playback, at `position`.
    pub(in crate::video::ui::video_shell) fn feed_cut_position(&mut self, position: f64) {
        if self.cut.active.get() {
            let mpv = self.mpv.borrow().clone();
            self.cut
                .marking
                .follow(position, self.playing, mpv.as_deref());
        } else if !self.bars_pinned.get() {
            self.release_held_end();
        }
    }

    /// The new video, or this one, played to its end.
    pub(in crate::video::ui::video_shell) fn end_cut_playback(&mut self) {
        self.cut.marking.seek_landed();
        if self.cut.active.get() {
            let mpv = self.mpv.borrow().clone();
            self.cut
                .marking
                .end_playback(self.position(), mpv.as_deref());
        }
    }

    fn enter_cut(&mut self) {
        if self.current_local_input().is_none() {
            self.notify(&i18n("Open a video file on this computer to cut it"));
            return;
        }
        let Some(path) = self.playing_video() else {
            return;
        };
        let duration = self.duration();
        if duration <= 0.0 {
            self.notify(&i18n("This video has no length to cut"));
            return;
        }
        self.close_panel();
        self.playlist_panel.hide();
        self.cut.active.set(true);
        self.bars_pinned.set(true);
        if let Some(mpv) = &*self.mpv.borrow() {
            mpv.hold_at_end(true);
            mpv.pause();
        }
        self.cut.show_file(self.current_file());
        self.cut.marking.marks.set_duration(duration);
        let mpv = self.mpv.borrow().clone();
        self.cut.marking.open(&path, mpv.as_deref());
        if let Some(header) = &self.cut.header {
            header.set_cutting(true);
        }
        self.controls.emit(VideoControlsBarInput::SetCutting(true));
        self.cut.marking.tray.set_paused(true);
        self.osd.show_and_schedule_hide();
        self.cut.show(self.position());
        self.cut.marking.tray.measure_names();
        self.relayout_cut();
        self.cut.marking.tray.focus_step();
        self.cut.marking.tray.tell_outcome();
    }

    pub(in crate::video::ui::video_shell) fn leave_cut(&mut self) {
        if !self.cut.active.replace(false) {
            return;
        }
        self.bars_pinned.set(false);
        self.release_held_end();
        let refocus = self.cut.has_focus();
        if let Some(header) = &self.cut.header {
            header.set_cutting(false);
        }
        self.cut.marking.close();
        self.controls.emit(VideoControlsBarInput::SetCutting(false));
        if refocus {
            self.controls.emit(VideoControlsBarInput::FocusCutButton);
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
        self.cut.marking.tray.graph.fit(self.main_overlay.height());
    }

    /// The length of the file shown is known, or changed.
    pub(in crate::video::ui::video_shell) fn feed_cut_duration(&mut self, duration: f64) {
        // The next file's length can come before it has loaded.
        if duration > 0.0 && self.cut.file == self.current_file() {
            self.cut.marking.marks.set_duration(duration);
            if self.cut.active.get() {
                self.cut.show(self.position());
            }
        }
    }

    /// A file loaded: the screen closes, and each video keeps its own marks.
    pub(in crate::video::ui::video_shell) fn show_cut_file(&mut self) {
        self.leave_cut();
        let file = self.current_file();
        // What is being written goes on; why it failed stays to be read.
        if self.cut.file != file && !matches!(self.cut.saving, Some(Saving::Failed(_))) {
            self.close_save_dialog();
        }
        self.cut.show_file(file);
    }

    fn present_cut_save(&mut self, root: Option<&adw::ApplicationWindow>) {
        let Some(root) = root else {
            return;
        };
        if !self.cut.is_writing() {
            self.end_begun_part();
            let Some(request) = self.cut_save_request() else {
                return;
            };
            self.cut.saving = None;
            self.cut.request = Some(request);
        }
        let Some(request) = self.cut.request.clone() else {
            return;
        };
        if let Some(mpv) = &*self.mpv.borrow() {
            mpv.pause();
        }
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

    /// What is saved is what the tray shows, a part without its end included.
    fn end_begun_part(&mut self) {
        let mpv = self.mpv.borrow().clone();
        if let Some(at) = self.cut.marking.end_begun(mpv.as_deref()) {
            self.cut.show(at);
        }
    }

    fn cut_save_request(&self) -> Option<SaveRequest> {
        let marks = &self.cut.marking.marks;
        let (new_video, path) = (self.cut.new_video()?, self.current_local_input()?);
        let shown = self.player_changes();
        Some(SaveRequest {
            path,
            kept: marks.edits().cuts,
            mode: marks.mode(),
            seconds: new_video.seconds(),
            words: outcome_words(marks.mode(), marks.parts().list().len()),
            player_only: left_out(&shown, self.player_only_sound()),
            turn: turned(&shown),
            changes: takeable(shown, self.shown_effects()),
        })
    }

    /// The effects mpv runs on the GPU that a new video takes.
    fn shown_effects(&self) -> ShaderEffects {
        self.mpv.borrow().as_ref().map_or((None, None), |mpv| {
            shader_effects(mpv, &self.settings.get_string(keys::RENDER_PROFILE))
        })
    }

    /// The player changes the video differently: offer to save that, and have
    /// the small pictures follow.
    pub(in crate::video::ui::video_shell) fn show_new_look(&mut self) {
        let shown = &self.adjustments;
        let (width, height, file_turn) = self.source_frame();
        let edits = edits_of(shown, (None, None), false, (width, height, file_turn));
        let is_lying = file_turn.rem_euclid(180) != 0;
        let (across, down) = if is_lying {
            (height, width)
        } else {
            (width, height)
        };
        let pixels = |count| u32::try_from(count).unwrap_or_default();
        let changed = Changed::by(&edits, (pixels(across), pixels(down)));
        let changed = Some(changed).filter(Changed::is_any);
        self.controls
            .emit(VideoControlsBarInput::SetChanged(changed));
        self.cut.marking.tray.show_changed(changed);
        self.cut.changes_video =
            turned(shown).is_some() || !takeable(shown.clone(), self.shown_effects()).is_empty();
        self.cut.show_header();
    }

    fn close_save_dialog(&mut self) {
        if let Some(dialog) = self.cut.dialog.take() {
            dialog.close();
        }
    }

    /// Hand the marked video to the converter, which makes it again.
    fn hand_over(&mut self, changes: Vec<Change>) {
        let request = self.cut.request.clone();
        self.close_save_dialog();
        let Some(request) = request else {
            return;
        };
        if self.current_local_input().as_ref() != Some(&request.path) {
            self.notify(&i18n("The video changed before saving; nothing was sent"));
            return;
        }
        self.open_in_converter(Edits {
            cuts: request.kept,
            ..edits_for(changes, self.source_frame())
        });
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
            name: file_name(&wanted),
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
                    last: AtomicI64::new(0),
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
                Some(i18n("New video ready: {name}").replace("{name}", &file_name(&path)))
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

    /// Give the video the room between the header and the controls, so its
    /// whole frame shows.
    fn inset_between_bars(&self) {
        // The bars themselves, without the fade the gradient look adds.
        let header = self
            .osd
            .header_revealer
            .child()
            .and_then(|bar| bar.first_child())
            .map_or(0, |bar| bar.measure(gtk::Orientation::Vertical, -1).1);
        let controls = controls_bar_height(&self.osd.controls_revealer, &self.settings);
        apply_video_inset(&self.main_overlay, header, controls);
        self.subtitle_lift.apply();
    }

    /// Every change from normal the player shows now, read from mpv.
    fn player_changes(&self) -> Vec<Adjustment> {
        self.mpv.borrow().as_ref().map_or_else(Vec::new, |mpv| {
            adjustments::detect(mpv, &self.settings, &self.video_transform)
        })
    }

    fn player_only_sound(&self) -> Vec<String> {
        self.mpv.borrow().as_ref().map_or_else(Vec::new, |mpv| {
            adjustments::player_only_sound(
                self.settings.noise_strength() > 0.0
                    && big_media_runtime::audio_effects::has_noise_reduction_backend(),
                self.settings.get_bool(keys::AUDIO_NORMALIZE),
                mpv.get_volume(),
            )
        })
    }

    /// The live position, read from mpv rather than the last tick so a mark
    /// lands on the frame shown.
    fn position(&self) -> f64 {
        self.mpv
            .borrow()
            .as_ref()
            .map_or(0.0, |mpv| mpv.get_position())
    }

    /// The best known length: mpv's, while the cached one is not in yet.
    fn duration(&self) -> f64 {
        if self.duration_secs > 0.0 {
            self.duration_secs
        } else {
            self.mpv
                .borrow()
                .as_ref()
                .map_or(0.0, |mpv| mpv.get_duration())
        }
    }

    /// Outside the cutting screen mpv goes on to the next video again. Released on the
    /// last frame it would go there at once, away from the video just cut.
    fn release_held_end(&self) {
        if let Some(mpv) = self.mpv.borrow().as_ref()
            && mpv.holds_at_end()
            && !mpv.eof_reached()
        {
            mpv.hold_at_end(false);
        }
    }
}

/// Inset the video layers (GraphicsOffload / GLArea / software Picture) of
/// `overlay` by `top`/`bottom` margins so the full frame shows clear of the
/// pinned bars; `(0, 0)` restores edge-to-edge. The OSD bars + welcome /
/// buffering boxes are left untouched.
fn apply_video_inset(overlay: &gtk::Overlay, top: i32, bottom: i32) {
    for widget in big_gtk_kit::widget_tree::children(overlay) {
        if widget.is::<gtk::GLArea>()
            || widget.is::<gtk::Picture>()
            || widget.is::<gtk::GraphicsOffload>()
        {
            widget.set_margin_top(top.max(0));
            widget.set_margin_bottom(bottom.max(0));
        }
    }
}
