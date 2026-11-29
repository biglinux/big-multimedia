//! Shell-side edit glue (`impl VideoShell`): enter and leave edit mode, mark
//! at the live mpv position, open the tools and hand the parts to the
//! converter.

use adw::prelude::*;
use relm4::{Component, ComponentController, ComponentSender};

use crate::i18n::i18n;
use crate::video::ui::filters::{VideoFiltersDialog, VideoFiltersDialogInit};
use crate::video::ui::media_adjust;
use crate::video::ui::video_controls_bar::VideoControlsBarInput;
use big_media_runtime::converter_handoff::{self, JobRange, JobSource, VideoJob};

use super::super::adjustments::Adjustment;
use super::super::{VideoShell, VideoShellInput};
use super::clock::step_frames;
use super::parts::Edge;
use super::save_dialog::{SaveRequest, present_save_dialog};
use super::save_plan::{SaveTarget, leaves_out};
use super::save_plan::{ToolChoices, job_adjust};
use super::tools::{CardPlace, purpose_note};
use super::{EditAction, Tool};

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
            EditAction::Leave | EditAction::Escape => self.leave_edit(),
            EditAction::Handoff { program, ranges } => {
                if program == converter_handoff::VIDEO_CONVERTER {
                    self.hand_video_job(&ranges);
                } else {
                    self.open_in_converter(program, &ranges);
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
            EditAction::MarkStart => parts.mark_start(position),
            EditAction::MarkEnd => parts.mark_end(position),
            EditAction::AddPart => parts.add_at(position),
            EditAction::RemovePart => parts.remove_selected(),
            EditAction::Select(id) => parts.select(id),
            EditAction::MoveEdge { id, edge, time } => parts.move_edge(id, edge, time),
            EditAction::SetMode(mode) => self.edit.mode = mode,
            EditAction::PlayPart => {
                if let Some(part) = parts.selected()
                    && let Some(mpv) = self.mpv.borrow().as_ref()
                {
                    mpv.seek_absolute(part.start);
                    mpv.play();
                    self.edit.play_until = Some(part.end);
                }
            }
            EditAction::StepEdge { edge, frames } => {
                let fps = self
                    .mpv
                    .borrow()
                    .as_ref()
                    .map_or(0.0, |mpv| mpv.estimated_fps());
                if let Some(part) = parts.selected() {
                    let from = edge_time(part.start, part.end, edge);
                    let time = step_frames(from, frames, fps, parts.duration());
                    parts.move_edge(part.id, edge, time);
                    self.seek_edit(time);
                }
            }
            EditAction::TypeEdge { edge, time } => {
                if let Some(part) = parts.selected() {
                    parts.move_edge(part.id, edge, time);
                    self.seek_edit(time);
                }
            }
            EditAction::Toggle
            | EditAction::Leave
            | EditAction::Escape
            | EditAction::Seek(_)
            | EditAction::Relayout
            | EditAction::Tool(_)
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
        self.close_panel(sender);
        self.playlist_panel.hide();
        self.edit.active.set(true);
        self.edit.parts.set_duration(duration);
        self.edit.bar.fit_row_height();
        self.controls.emit(VideoControlsBarInput::SetEditMode(true));
        if let Some(header) = &self.edit.header {
            header.set_editing(true);
        }
        self.edit.rail.root.set_visible(true);
        self.edit
            .bar
            .strip
            .set_file(Some(path.to_string_lossy().into_owned()));
        self.osd.show_and_schedule_hide();
        self.relayout_edit();
        self.show_edit();
    }

    /// Fit edit mode between the pinned bars: the video inset so its whole
    /// frame shows, the rail in the room left, and the open card by the rail,
    /// with the edit rows folded where it would be too short. The rail fits
    /// the room the unfolded rows leave, so it stays put as they fold.
    fn relayout_edit(&self) {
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
        let (top, bottom) = self.panel_edges();
        let unfolded_bottom = bottom + self.edit.bar.folded_height();
        let height = self.main_overlay.height();
        self.edit.rail.root.set_margin_top(top);
        self.edit.rail.fit(height - top - unfolded_bottom);
        if self.edit.tool.is_some() {
            let place = self.card_place();
            let wanted = self.edit.card.natural_height(place.width);
            self.edit
                .bar
                .fold(height - place.top - unfolded_bottom < wanted.min(CARD_LEAST_HEIGHT));
            self.edit.card.place(place);
        }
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

    fn leave_edit(&mut self) {
        if !self.edit.active.replace(false) {
            self.controls
                .emit(VideoControlsBarInput::SetEditMode(false));
            return;
        }
        self.edit.play_until = None;
        let refocus = self.edit.has_focus();
        self.close_tool();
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
        self.edit
            .bar
            .show(&self.edit.parts, self.edit.mode, position, fps);
        if let Some(header) = &self.edit.header {
            let left_out: Vec<String> = self
                .player_changes()
                .iter()
                .filter(|change| leaves_out(change, SaveTarget::Video))
                .map(Adjustment::label)
                .collect();
            header.set_left_out(&left_out);
        }
    }

    /// Every change from normal the player shows now, read from mpv.
    fn player_changes(&self) -> Vec<Adjustment> {
        self.mpv.borrow().as_ref().map_or_else(Vec::new, |mpv| {
            super::super::adjustments::detect(mpv, &self.settings, &self.video_transform)
        })
    }

    fn seek_edit(&self, time: f64) {
        if let Some(mpv) = self.mpv.borrow().as_ref() {
            mpv.seek_absolute(time);
        }
        self.edit.bar.set_playhead(time);
    }

    /// The live position, read from mpv rather than the last tick so a mark
    /// lands on the frame shown.
    fn edit_position(&self) -> f64 {
        self.mpv
            .borrow()
            .as_ref()
            .map_or(0.0, |mpv| mpv.get_position())
    }

    /// The best known length: mpv's, while the cached one is not in yet.
    fn edit_duration(&self) -> f64 {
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

    pub(in crate::video::ui::video_shell) fn feed_edit_duration(&mut self, duration: f64) {
        if duration > 0.0 {
            self.edit.parts.set_duration(duration);
            if self.edit.active.get() {
                self.show_edit();
            }
        }
    }

    /// Another file loaded: its parts were marked on the previous one.
    pub(in crate::video::ui::video_shell) fn drop_edit_for_new_file(&mut self) {
        self.edit.parts.clear();
        self.edit.mode = super::PartsMode::Keep;
        self.edit.choices.set(ToolChoices::default());
        if self.edit.active.get() {
            self.leave_edit();
        }
    }

    /// Hand the playing file to Big Video Converter as a job keeping `ranges`
    /// (all when empty), with every change the player and the tools made.
    fn hand_video_job(&self, ranges: &[(f64, f64)]) {
        let Some(path) = self.current_local_input() else {
            self.notify(&i18n("Cannot export a network stream"));
            return;
        };
        let Some(mpv) = self.mpv.borrow().clone() else {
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
            duration: self.edit.parts.duration(),
        };
        let ranges = ranges
            .iter()
            .map(|&(start, end)| JobRange { start, end })
            .collect();
        let mut job = VideoJob::new(source, ranges);
        let colors = self.video_transform.source_colors();
        job.adjust = job_adjust(
            &self.player_changes(),
            (colors != "auto").then_some(colors),
            crate::video::ui::filters::job_shader_effects(&mpv),
            self.edit.choices.get(),
        );
        if let Some(failure) = converter_handoff::hand_job(&job) {
            self.notify(&failure);
        }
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
            Tool::Pauses => super::tool_pages::pauses_page(&self.edit.choices),
            Tool::Stabilize => super::tool_pages::stabilize_page(&self.edit.choices),
        };
        page.append(&controls);
        self.edit
            .card
            .open(tool, page.upcast_ref(), &note, self.card_place());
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

    fn present_save(
        &mut self,
        root: Option<&adw::ApplicationWindow>,
        sender: &ComponentSender<Self>,
    ) {
        let Some(root) = root else {
            return;
        };
        self.close_tool();
        let request = SaveRequest {
            parts: self.edit.parts.ranges(),
            mode: self.edit.mode,
            duration: self.edit.parts.duration(),
            recolor: self.video_transform.source_colors() != "auto",
            player_changes: self.player_changes(),
            tools: self.edit.choices.get(),
        };
        let input = sender.input_sender().clone();
        present_save_dialog(root, request, move |plan| {
            let _ = input.send(VideoShellInput::Edit(EditAction::Handoff {
                program: plan.program,
                ranges: plan.ranges,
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
