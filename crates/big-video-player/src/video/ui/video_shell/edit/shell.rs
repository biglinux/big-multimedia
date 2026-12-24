//! Shell-side edit glue (`impl VideoShell`): enter and leave edit mode, mark
//! at the live mpv position, open the tools and hand the parts to the
//! converter.

use std::rc::Rc;

use adw::prelude::*;
use relm4::{Component, ComponentController, ComponentSender};

use crate::i18n::i18n;
use crate::player::mpv_backend::TrackStream;
use crate::video::ui::filters::{VideoFiltersDialog, VideoFiltersDialogInit};
use crate::video::ui::media_adjust;
use crate::video::ui::video_controls_bar::VideoControlsBarInput;
use big_media_convert::can_find_speech;
use big_media_runtime::converter_handoff::{self, JobAdjust, JobRange, JobSource, VideoJob};
use big_media_runtime::settings::keys;

use super::super::adjustments::Adjustment;
use super::super::{VideoShell, VideoShellInput};
use super::bar::BarState;
use super::clock::step_frames;
use super::cuts_page::{CutsPage, CutsView, SilenceView};
use super::parts::Edge;
use super::save_dialog::{SaveRequest, present_save_dialog};
use super::save_plan::{SaveTarget, job_adjust, left_out};
use super::tools::{CardPlace, purpose_note};
use super::{EditAction, SilenceState, Tool};

/// Between a tool's card and the rail, and between the card and the
/// window's edge.
const CARD_GAP: i32 = 8;

/// The least height of a tool's card: its head and two rows of its page.
/// Where the window leaves it less, and its page wants more, the strip and
/// the times row fold away.
const CARD_LEAST_HEIGHT: i32 = 170;

impl VideoShell {
    /// Act on what the person did in edit mode.
    pub(in crate::video::ui::video_shell) fn on_edit(
        &mut self,
        action: EditAction,
        root: Option<&adw::ApplicationWindow>,
        sender: &ComponentSender<Self>,
    ) {
        match action {
            EditAction::Toggle if self.edit.active.get() => self.leave_edit(),
            EditAction::Toggle => self.enter_edit(sender),
            EditAction::Escape if self.edit.tool.is_some() => self.put_tool_away(),
            EditAction::Escape if self.edit.cuts.is_some() => self.close_cuts(),
            EditAction::Escape if self.edit.parts.pending().is_some() => {
                self.edit.parts.give_up();
            }
            EditAction::Leave | EditAction::Escape => self.leave_edit(),
            // The playlist moved on while the dialog was open: the ranges
            // belong to the file before.
            EditAction::Handoff { file, .. } if file != self.current_file() => {
                self.notify(&i18n("The video changed before saving; nothing was sent"));
            }
            EditAction::Handoff {
                program, ranges, ..
            } => {
                if program == converter_handoff::VIDEO_CONVERTER {
                    if let Some(mpv) = self.mpv.borrow().clone() {
                        let colors = self.video_transform.source_colors();
                        let adjust = job_adjust(
                            &self.player_changes(),
                            (colors != "auto").then_some(colors),
                            crate::video::ui::filters::job_shader_effects(
                                &mpv,
                                &self.render_profile(),
                            ),
                            self.edit.stabilize.get(),
                        );
                        self.hand_video_job(&ranges, adjust, sender);
                    }
                } else {
                    self.hand_sound(&ranges, sender);
                }
                self.leave_edit();
            }
            // Left: the controls bar shrinking back to its own height.
            EditAction::Relayout if !self.edit.active.get() => {
                self.subtitle_lift.apply();
                return;
            }
            _ if !self.edit.active.get() => {}
            EditAction::Tool(tool) => self.open_tool(tool, sender),
            EditAction::Cuts { silences } => self.toggle_cuts(silences, sender),
            EditAction::CloseCard if self.edit.tool.is_some() => self.put_tool_away(),
            EditAction::CloseCard => self.close_cuts(),
            EditAction::SetPauseLength(seconds) => self.edit.pause_length = seconds,
            EditAction::SetVoiceSensitivity(level) => self.edit.voice_sensitivity = level,
            EditAction::DetectSilences => self.detect_silences(),
            EditAction::CancelSilences => self.cancel_silences(),
            EditAction::SilenceProgress(fraction) => {
                if let SilenceState::Searching {
                    fraction: shown, ..
                } = &mut self.edit.silence
                {
                    *shown = fraction;
                }
            }
            EditAction::SilencesFound(result) => self.silences_found(result),
            EditAction::Save => self.present_save(root, sender),
            EditAction::Seek(time) => {
                self.seek_edit(time);
                return;
            }
            EditAction::Relayout => {
                self.relayout_edit();
                return;
            }
            action => self.change_parts(action),
        }
        self.show_edit();
    }

    fn change_parts(&mut self, action: EditAction) {
        let position = self.edit_position();
        let parts = &mut self.edit.parts;
        match action {
            EditAction::NewCut => parts.begin(position),
            EditAction::FinishCut => parts.finish(position),
            EditAction::GiveUpCut => parts.give_up(),
            EditAction::DragCut { start, end } => {
                parts.begin(start);
                parts.finish(end);
            }
            EditAction::RemovePart(id) => parts.remove(id),
            EditAction::Select(id) => parts.select(id),
            EditAction::MoveEdge { id, edge, time } => parts.move_edge(id, edge, time),
            EditAction::SetMode(mode) => self.edit.mode = mode,
            EditAction::PlayPart(id) => {
                if let Some(part) = parts.list().iter().find(|cut| cut.id == id).copied()
                    && let Some(mpv) = self.mpv.borrow().as_ref()
                {
                    parts.select(id);
                    mpv.seek_absolute(part.start);
                    mpv.play();
                    self.edit.play_until = Some(part.end);
                }
            }
            EditAction::StepEdge { id, edge, frames } => {
                let fps = self
                    .mpv
                    .borrow()
                    .as_ref()
                    .map_or(0.0, |mpv| mpv.estimated_fps());
                if let Some(part) = parts.list().iter().find(|cut| cut.id == id).copied() {
                    parts.select(id);
                    let from = edge_time(part.start, part.end, edge);
                    let time = step_frames(from, frames, fps, parts.duration());
                    parts.move_edge(id, edge, time);
                    self.seek_edit(time);
                }
            }
            EditAction::TypeEdge { id, edge, time } => {
                parts.select(id);
                parts.move_edge(id, edge, time);
                self.seek_edit(time);
            }
            EditAction::Toggle
            | EditAction::Leave
            | EditAction::Escape
            | EditAction::Seek(_)
            | EditAction::Relayout
            | EditAction::Tool(_)
            | EditAction::Cuts { .. }
            | EditAction::CloseCard
            | EditAction::SetPauseLength(_)
            | EditAction::SetVoiceSensitivity(_)
            | EditAction::DetectSilences
            | EditAction::CancelSilences
            | EditAction::SilenceProgress(_)
            | EditAction::SilencesFound(_)
            | EditAction::Save
            | EditAction::Handoff { .. } => {}
        }
    }

    fn enter_edit(&mut self, sender: &ComponentSender<Self>) {
        let Some(path) = self.current_local_input() else {
            self.notify(&i18n("Open a video file on this computer to edit it"));
            return;
        };
        let duration = self.edit_duration();
        if duration <= 0.0 {
            self.notify(&i18n("This video has no length to edit"));
            return;
        }
        self.leave_cut();
        self.close_panel(sender);
        self.playlist_panel.hide();
        self.edit.active.set(true);
        self.bars_pinned.set(true);
        if let Some(mpv) = self.mpv.borrow().as_ref() {
            mpv.hold_at_end(true);
        }
        self.edit.parts.set_duration(duration);
        self.controls.emit(VideoControlsBarInput::SetEditMode(true));
        if let Some(header) = &self.edit.header {
            header.set_editing(true);
        }
        self.edit.rail.root.set_visible(true);
        self.edit
            .bar
            .strip
            .set_file(Some(big_media_engines::url::path_text(&path).into_owned()));
        self.osd.show_and_schedule_hide();
        self.relayout_edit();
        self.show_edit();
        if let Some(header) = &self.edit.header {
            let mut targets = header.buttons().to_vec();
            targets.push(self.edit.bar.step_button().clone().upcast());
            super::fly_in::fly_in(
                &self.main_overlay,
                &self.controls.model().edit_button(),
                targets,
            );
        }
    }

    /// Fit edit mode between the pinned bars: the video inset so its whole
    /// frame shows, the rail in the room left, and the open card by the rail,
    /// with the edit rows folded where it would be too short. The rail fits
    /// the room the unfolded rows leave, so it stays put as they fold.
    fn relayout_edit(&self) {
        self.inset_between_bars();
        let (top, bottom) = self.panel_edges();
        let unfolded_bottom = bottom + self.edit.bar.folded_height();
        let height = self.main_overlay.height();
        self.edit.rail.root.set_margin_top(top);
        self.edit.rail.fit(height - top - unfolded_bottom);
        if self.edit.tool.is_some() || self.edit.cuts.is_some() {
            let place = self.card_place();
            let wanted = self.edit.card.natural_height(place.width);
            self.edit
                .bar
                .fold(height - place.top - unfolded_bottom < wanted.min(CARD_LEAST_HEIGHT));
            self.edit.card.place(place);
        }
    }

    /// Give the video the room between the header and the controls, so its
    /// whole frame shows.
    pub(in crate::video::ui::video_shell) fn inset_between_bars(&self) {
        // The bars themselves, without the fade the gradient look adds.
        let header = self
            .osd
            .header_revealer
            .child()
            .and_then(|bar| bar.first_child())
            .map_or(0, |bar| bar.measure(gtk::Orientation::Vertical, -1).1);
        let controls =
            super::super::osd::controls_bar_height(&self.osd.controls_revealer, &self.settings);
        apply_video_inset(&self.main_overlay, header, controls);
        self.subtitle_lift.apply();
    }

    /// Where a tool's card goes: at the window's right edge between the bars,
    /// beside the rail standing in a column, or under it lying in a row.
    fn card_place(&self) -> CardPlace {
        let (top, bottom) = self.panel_edges();
        let rail = &self.edit.rail;
        let width = self.main_overlay.width();
        if rail.root.orientation() == gtk::Orientation::Vertical {
            let end = rail.reach() + CARD_GAP;
            CardPlace {
                top,
                bottom,
                end,
                width: self.edit.card.width().min(width - end - CARD_GAP),
            }
        } else {
            let end = rail.root.margin_end();
            CardPlace {
                top: rail.bottom() + CARD_GAP,
                bottom,
                end,
                width: self.edit.card.width().min(width - end - CARD_GAP),
            }
        }
    }

    pub(in crate::video::ui::video_shell) fn leave_edit(&mut self) {
        if !self.edit.active.replace(false) {
            self.controls
                .emit(VideoControlsBarInput::SetEditMode(false));
            return;
        }
        self.bars_pinned.set(false);
        self.edit.play_until = None;
        self.release_held_end();
        // Its answer would arrive while edit mode is closed and be dropped,
        // leaving Cut Silences searching for good.
        self.cancel_silences();
        let refocus = self.edit.has_focus();
        self.close_tool();
        self.close_cuts();
        self.edit.rail.root.set_visible(false);
        if let Some(header) = &self.edit.header {
            header.set_editing(false);
        }
        self.controls
            .emit(VideoControlsBarInput::SetEditMode(false));
        if refocus {
            self.controls.emit(VideoControlsBarInput::FocusEditButton);
        }
        self.edit.bar.strip.set_file(None);
        apply_video_inset(&self.main_overlay, 0, 0);
        self.osd.show_and_schedule_hide();
    }

    fn show_edit(&self) {
        let (position, fps) = self
            .mpv
            .borrow()
            .as_ref()
            .map_or((0.0, 0.0), |mpv| (mpv.get_position(), mpv.estimated_fps()));
        let searching = match &self.edit.silence {
            SilenceState::Searching { fraction, .. } => Some(*fraction),
            _ => None,
        };
        let state = BarState {
            card: self.edit.cuts.as_ref().map(|(_, silences)| *silences),
            searching,
        };
        self.edit
            .bar
            .show(&self.edit.parts, self.edit.mode, position, fps, &state);
        if let Some((page, silences)) = &self.edit.cuts {
            page.show(&self.cuts_view(*silences));
        }
        self.show_left_out();
    }

    /// Say in the editor's header what a saved video leaves out.
    pub(in crate::video::ui::video_shell) fn show_left_out(&self) {
        if self.edit.active.get()
            && let Some(header) = &self.edit.header
        {
            header.set_left_out(&left_out(
                &self.player_changes(),
                &self.player_only_sound(),
                SaveTarget::Video,
            ));
        }
    }

    /// Every change from normal the player shows now, read from mpv.
    pub(in crate::video::ui::video_shell) fn player_changes(&self) -> Vec<Adjustment> {
        self.mpv.borrow().as_ref().map_or_else(Vec::new, |mpv| {
            super::super::adjustments::detect(mpv, &self.settings, &self.video_transform)
        })
    }

    pub(in crate::video::ui::video_shell) fn player_only_sound(&self) -> Vec<String> {
        self.mpv.borrow().as_ref().map_or_else(Vec::new, |mpv| {
            super::super::adjustments::player_only_sound(
                self.settings.noise_strength() > 0.0
                    && big_media_runtime::audio_effects::has_noise_reduction_backend(),
                self.settings.get_bool(keys::AUDIO_NORMALIZE),
                mpv.get_volume(),
            )
        })
    }

    pub(in crate::video::ui::video_shell) fn render_profile(&self) -> String {
        self.settings.get_string(keys::RENDER_PROFILE)
    }

    fn seek_edit(&self, time: f64) {
        if let Some(mpv) = self.mpv.borrow().as_ref() {
            mpv.seek_absolute(time);
        }
        self.edit.bar.set_playhead(time);
    }

    /// The live position, read from mpv rather than the last tick so a mark
    /// lands on the frame shown.
    pub(in crate::video::ui::video_shell) fn edit_position(&self) -> f64 {
        self.mpv
            .borrow()
            .as_ref()
            .map_or(0.0, |mpv| mpv.get_position())
    }

    /// The best known length: mpv's, while the cached one is not in yet.
    pub(in crate::video::ui::video_shell) fn edit_duration(&self) -> f64 {
        if self.duration_secs > 0.0 {
            self.duration_secs
        } else {
            self.mpv
                .borrow()
                .as_ref()
                .map_or(0.0, |mpv| mpv.get_duration())
        }
    }

    /// Follow playback: the playhead on the edit bar, and the end of a part
    /// being played.
    pub(in crate::video::ui::video_shell) fn feed_edit_position(&mut self, position: f64) {
        if !self.edit.active.get() {
            if !self.bars_pinned.get() {
                self.release_held_end();
            }
            return;
        }
        self.edit.bar.set_playhead(position);
        if let Some(end) = self.edit.play_until
            && position >= end
        {
            self.edit.play_until = None;
            if let Some(mpv) = self.mpv.borrow().as_ref() {
                mpv.pause();
            }
        }
    }

    /// Outside edit mode mpv goes on to the next video again. Released on the
    /// last frame it would go there at once, away from the video just edited.
    pub(in crate::video::ui::video_shell) fn release_held_end(&self) {
        if let Some(mpv) = self.mpv.borrow().as_ref()
            && mpv.holds_at_end()
            && !mpv.eof_reached()
        {
            mpv.hold_at_end(false);
        }
    }

    pub(in crate::video::ui::video_shell) fn feed_edit_duration(&mut self, duration: f64) {
        // The next file's length can come before it has loaded: it would
        // trim the marks of the file still shown.
        if duration > 0.0 && self.edit.file == self.current_file() {
            self.edit.parts.set_duration(duration);
            if self.edit.active.get() {
                self.show_edit();
            }
        }
    }

    /// A file loaded: edit mode ends, and each video keeps its own marks.
    pub(in crate::video::ui::video_shell) fn show_edited_file(&mut self) {
        self.edit.show_file(self.current_file());
        self.cancel_silences();
        self.edit.silence = SilenceState::Ready;
        if self.edit.active.get() {
            self.leave_edit();
        }
    }

    /// Hand the playing file to Big Video Converter as a job keeping `ranges`
    /// (all when empty), made with `adjust`.
    pub(in crate::video::ui::video_shell) fn hand_video_job(
        &self,
        ranges: &[(f64, f64)],
        adjust: JobAdjust,
        sender: &ComponentSender<Self>,
    ) {
        let Some(path) = self.current_local_input() else {
            self.notify(&i18n("Cannot export a network stream"));
            return;
        };
        let size = match std::fs::metadata(&path) {
            Ok(metadata) => metadata.len(),
            Err(error) => {
                log::warn!("could not read {}: {error}", path.display());
                self.notify(&i18n("The video file could not be read"));
                return;
            }
        };
        let source = JobSource {
            path,
            size,
            duration: self.edit_duration(),
        };
        let ranges = ranges
            .iter()
            .map(|&(start, end)| JobRange { start, end })
            .collect();
        let mut job = VideoJob::new(source, ranges);
        job.adjust = adjust;
        // The answer can come when the converter closes, long after this
        // shell: through the input, nothing of the shell is held until then.
        let input = sender.input_sender().clone();
        converter_handoff::hand_job(&job, move |failure| {
            let _ = input.send(VideoShellInput::Notify(failure));
        });
    }

    fn open_tool(&mut self, tool: Option<Tool>, sender: &ComponentSender<Self>) {
        let Some(tool) = tool else {
            self.put_tool_away();
            return;
        };
        let Some(mpv) = self.mpv.borrow().clone() else {
            return;
        };
        self.close_panel(sender);
        self.close_cuts();
        self.edit.effects = None;
        let page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .build();
        if tool == Tool::Picture {
            page.append(&self.color_reading(&mpv));
        }
        let note = purpose_note(tool);
        page.append(&note);
        let controls: gtk::Widget = match tool {
            Tool::Picture => media_adjust::build_picture_section(
                &mpv,
                self.video_paintable().map(|video| video.current_image()),
            ),
            Tool::Borders => media_adjust::build_framing_section(&mpv, &self.video_transform),
            Tool::Effects => {
                let controller = VideoFiltersDialog::builder()
                    .launch(VideoFiltersDialogInit {
                        mpv,
                        settings: self.settings.clone(),
                    })
                    .detach();
                let widget = controller.widget().clone().upcast();
                self.edit.effects = Some(controller);
                widget
            }
            Tool::Sound => big_media_runtime::audio_effects::create_equalizer_content(
                &self.settings,
                Some(mpv),
                Some(std::rc::Rc::new(|| {
                    super::super::send_to_shell(VideoShellInput::RefreshAdjustments);
                })),
            )
            .upcast(),
            Tool::Stabilize => super::tool_pages::stabilize_page(&self.edit.stabilize),
        };
        page.append(&controls);
        self.edit
            .card
            .open(&tool.title(), page.upcast_ref(), &note, self.card_place());
        self.edit.rail.show(Some(tool));
        self.edit.tool = Some(tool);
        self.relayout_edit();
    }

    /// The panel's HDR choice, which the converter receives with the video.
    fn color_reading(
        &self,
        mpv: &std::sync::Arc<crate::player::mpv_backend::MpvBackend>,
    ) -> gtk::Box {
        let colors = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .build();
        colors.append(
            &gtk::Label::builder()
                .label(i18n("How to read the colors"))
                .xalign(0.0)
                .css_classes(["heading"])
                .build(),
        );
        colors.append(
            &gtk::Label::builder()
                .label(i18n("Saved with the video"))
                .xalign(0.0)
                .css_classes(["caption", "dimmed"])
                .build(),
        );
        colors.append(&media_adjust::build_hdr_section(mpv, &self.video_transform));
        colors
    }

    fn close_tool(&mut self) {
        self.edit.card.close();
        self.edit.bar.fold(false);
        self.edit.effects = None;
        self.edit.rail.show(None);
        self.edit.tool = None;
    }

    /// Close the open tool; a focus inside its card goes back to the tool's
    /// rail button.
    fn put_tool_away(&mut self) {
        let Some(open) = self.edit.tool else {
            return;
        };
        let focused = self.edit.card.has_focus_within();
        self.close_tool();
        if focused {
            self.edit.rail.focus(open);
        }
    }

    /// Search the sound of the audio track playing for silences; the speech
    /// found replaces the cuts.
    fn detect_silences(&mut self) {
        let tracks = self
            .mpv
            .borrow()
            .as_ref()
            .map_or_else(Vec::new, |mpv| mpv.get_track_list());
        // With the sound turned off, the video's first audio track.
        let stream = TrackStream::selected(&tracks, "audio").unwrap_or(TrackStream {
            file: None,
            index: 0,
        });
        let path = match &stream.file {
            Some(file) => big_media_engines::url::local_path(file),
            None => self.current_local_input(),
        };
        let Some(path) = path else {
            return;
        };
        let duration = self.edit.parts.duration();
        let (progress, done) = (Rc::clone(&self.edit.act), Rc::clone(&self.edit.act));
        let search = super::silences::SilenceSearch::start(
            &path,
            stream.index,
            self.edit.pause_length,
            self.edit.voice_sensitivity,
            duration,
            move |fraction| progress(EditAction::SilenceProgress(fraction)),
            move |result| {
                done(EditAction::SilencesFound(
                    result.map_err(|error| error.to_string()),
                ));
            },
        );
        self.edit.silence = SilenceState::Searching {
            search,
            fraction: 0.0,
            started: std::time::Instant::now(),
        };
    }

    fn cancel_silences(&mut self) {
        if let SilenceState::Searching { search, .. } = &self.edit.silence {
            search.cancel();
            self.edit.silence = SilenceState::Ready;
        }
    }

    /// The search ended: the speech between the pauses found becomes the cuts.
    fn silences_found(&mut self, result: Result<(usize, Vec<(f64, f64)>), String>) {
        if !matches!(self.edit.silence, SilenceState::Searching { .. }) {
            return;
        }
        self.edit.silence = match result {
            Ok((silences, speech)) => {
                self.edit.parts.replace_all(&speech);
                self.edit.mode = super::PartsMode::Keep;
                SilenceState::Found {
                    silences,
                    cuts: self.edit.parts.list().len(),
                }
            }
            Err(message) => SilenceState::Failed(message),
        };
    }

    /// Open the Cuts card, at Cut Silences when `silences`; close it when it
    /// shows that already.
    fn toggle_cuts(&mut self, silences: bool, sender: &ComponentSender<Self>) {
        if self
            .edit
            .cuts
            .as_ref()
            .is_some_and(|(_, shown)| *shown == silences)
        {
            self.close_cuts();
            return;
        }
        if self.edit.tool.is_some() {
            self.close_tool();
        }
        self.close_panel(sender);
        let page = match self.edit.cuts.take() {
            Some((page, _)) => page,
            None => CutsPage::new(&self.edit.act),
        };
        page.show(&self.cuts_view(silences));
        self.edit.card.open(
            &i18n("Cuts"),
            page.root.upcast_ref(),
            page.note(),
            self.card_place(),
        );
        self.edit.cuts = Some((page, silences));
        self.relayout_edit();
    }

    fn close_cuts(&mut self) {
        if self.edit.cuts.take().is_some() {
            self.edit.card.close();
            self.edit.bar.fold(false);
        }
    }

    fn has_sound(&self) -> bool {
        self.mpv.borrow().as_ref().is_some_and(|mpv| {
            mpv.get_track_list()
                .iter()
                .any(|track| track.track_type == "audio")
        })
    }

    /// What the Cuts card shows now.
    fn cuts_view(&self, silences: bool) -> CutsView<'_> {
        let parts = &self.edit.parts;
        let silence = match &self.edit.silence {
            SilenceState::Searching {
                fraction, started, ..
            } => Some(SilenceView::Searching {
                fraction: *fraction,
                elapsed: started.elapsed(),
            }),
            SilenceState::Found { silences, cuts } => Some(SilenceView::Found {
                silences: *silences,
                cuts: *cuts,
            }),
            SilenceState::Failed(message) => Some(SilenceView::Failed(message.clone())),
            SilenceState::Ready if !silences => None,
            SilenceState::Ready if !self.has_sound() => Some(SilenceView::Unavailable(i18n(
                "This video has no sound, so there are no silences to find.",
            ))),
            SilenceState::Ready if !can_find_speech() => Some(SilenceView::Unavailable(i18n(
                "Finding silences needs the dpdfnet-native package.",
            ))),
            SilenceState::Ready => Some(SilenceView::Ready {
                replaces: !parts.list().is_empty(),
            }),
        };
        CutsView {
            cuts: parts.list(),
            selected: parts.selected().map(|cut| cut.id),
            mode: self.edit.mode,
            duration: parts.duration(),
            silence,
            min_pause: self.edit.pause_length,
            voice_sensitivity: self.edit.voice_sensitivity,
        }
    }

    fn present_save(
        &mut self,
        root: Option<&adw::ApplicationWindow>,
        sender: &ComponentSender<Self>,
    ) {
        let Some(root) = root else {
            return;
        };
        self.close_tool();
        self.close_cuts();
        let request = SaveRequest {
            parts: self.edit.parts.ranges(),
            mode: self.edit.mode,
            duration: self.edit.parts.duration(),
            player_changes: self.player_changes(),
            player_only_sound: self.player_only_sound(),
            stabilize: self.edit.stabilize.get(),
            shader_effects: self.mpv.borrow().as_ref().map_or_else(Vec::new, |mpv| {
                let (deband, sharpness) =
                    crate::video::ui::filters::job_shader_effects(mpv, &self.render_profile());
                let deband = deband.map(|_| i18n("Smooth Gradients"));
                let sharpness = sharpness.map(|_| i18n("Sharpness"));
                deband.into_iter().chain(sharpness).collect()
            }),
        };
        let input = sender.input_sender().clone();
        let file = self.current_file();
        present_save_dialog(root, request, move |plan| {
            let _ = input.send(VideoShellInput::Edit(EditAction::Handoff {
                program: plan.program,
                ranges: plan.ranges,
                file: file.clone(),
            }));
        });
    }
}

fn edge_time(start: f64, end: f64, edge: Edge) -> f64 {
    match edge {
        Edge::Start => start,
        Edge::End => end,
    }
}

/// Inset the video layers (GraphicsOffload / GLArea / software Picture) of
/// `overlay` by `top`/`bottom` margins so the full frame shows clear of the
/// pinned edit bars; `(0, 0)` restores edge-to-edge. The OSD bars + welcome /
/// buffering boxes are left untouched.
pub(in crate::video::ui::video_shell) fn apply_video_inset(
    overlay: &gtk::Overlay,
    top: i32,
    bottom: i32,
) {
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
