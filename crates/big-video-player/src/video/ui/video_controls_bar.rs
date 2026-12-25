//! App-local OSD controls bar.
//!
//! Layout:
//!   • seek row: position label · seek scale · duration label
//!   • button row, each button with its name or none:
//!       START  = volume / voice / speed hover popovers (shared builders) ·
//!                audio-track popover button
//!       CENTER = previous · play/pause · next
//!       END    = cut toggle · TV · subtitle popover button · fullscreen
//!
//! In edit mode the shell's edit bar takes the seek row's place.
//!
//! Push-model Component: buttons/scrub emit typed `VideoControlsBarOutput`
//! intents; the shell owns mpv/settings and pushes display state back via
//! `VideoControlsBarInput`. The volume/speed/voice popovers drive mpv
//! directly through callbacks captured at build time (the shell hands the bar a
//! live `mpv` accessor on `FileLoaded`).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use relm4::{Component, ComponentParts, ComponentSender};

use big_media_components::playback::audio_transport::time_label_chars;

use crate::i18n::i18n;
use crate::player::mpv_backend::{MpvBackend, TrackMetadata};
use crate::player::thumbnail::{ThumbnailGenerator, ThumbnailResult};
use crate::settings::Settings;
use crate::video::ui::video_shell::keyboard::{SEEK_LONG_SECS, SEEK_SHORT_SECS};
pub(crate) mod named_buttons;
mod seek_preview;
mod signals;
mod tracks;

mod zones;

use named_buttons::{ButtonFace, ButtonRow};
use seek_preview::{
    build_seek_preview, wire_neighbor_preview, wire_seek_hover, wire_thumb_consumer,
};
use signals::wire_signals;
use zones::{CenterBoxWidgets, StartBoxWidgets, build_center_box, build_end_box, build_start_box};

/// Characters each time label keeps at least, the width of "0:00:00".
const TIME_CHARS: u32 = 7;

/// The rows' distance from the window's sides: libadwaita's header bar
/// padding, so the bar's first and last buttons line up with the header's.
const SIDE_INSET: i32 = 6;

/// Shared, interior-mutable handle to the live mpv backend (set by the shell
/// once the surface realizes; `None` before that). The popover callbacks read
/// it, so each can drive mpv without owning a clone of the backend.
type MpvSlot = Rc<RefCell<Option<Arc<MpvBackend>>>>;

/// Construction parameters for [`VideoControlsBar`].
pub struct VideoControlsBarInit {
    /// Player settings (volume max, stored noise strength, NR dialog).
    pub settings: Settings,
    /// Shared mpv handle the popover callbacks read at call time.
    pub mpv: MpvSlot,
    /// While a TV plays this player's session, volume and mute drive it.
    pub tv: Rc<big_media_runtime::cast::tv::TvLink>,
    /// The edit bar, shown in place of the seek row in edit mode.
    pub edit_content: gtk::Widget,
    /// What takes the place of both rows on the cutting screen.
    pub cut_content: gtk::Widget,
}

/// Display state pushed into the bar by the shell.
#[derive(Debug)]
pub enum VideoControlsBarInput {
    /// A file is open (shows the seek row) or not (the welcome screen).
    SetHasMedia(bool),
    /// Reflect the paused state on the play button icon.
    SetPaused(bool),
    /// Set the elapsed-position label text.
    SetPosition(String),
    /// Set the total-duration label text.
    SetDuration(String),
    /// Set the scrub bar value (`0.0..=1.0`); does not emit a seek intent.
    SetSeekFraction(f64),
    /// Populate the subtitle + audio-track menus from the current mpv tracks.
    SetTracks(Vec<TrackMetadata>),
    /// Set the media duration in seconds (drives the hover-preview time + the
    /// chapter marks, which are placed as `time/duration` fractions).
    SetDurationSecs(f64),
    /// Set the chapter list (`time_secs`, `title`); redraws the seek-bar marks
    /// and feeds the hover preview's chapter-name line.
    SetChapters(Vec<(f64, String)>),
    /// Set the path of the loaded media (so the hover preview can render a
    /// thumbnail frame); `None` clears it (e.g. a remote stream).
    SetCurrentFile(Option<String>),
    /// Edit mode on or off: the edit bar or the seek row, and the Edit button
    /// pressed or not.
    SetEditMode(bool),
    /// The cutting screen on or off: its content, or the seek row and buttons.
    SetCutting(bool),
    /// Give the keyboard focus to the Edit button, where leaving edit mode or
    /// the cutting screen returns a focus it hid.
    FocusEditButton,
    /// Mirror an external mixer volume change (pavucontrol etc.) onto the volume
    /// slider + readout, without pushing the value back to the sound server.
    SetVolume(f64),
    /// Mirror an external mixer mute change onto the volume button icon.
    SetMuted(bool),
    /// Show mpv's speed, set outside the bar (keys, MPRIS, adjustments).
    SetSpeed(f64),
    /// Whose volume the control moves: the TV's while a TV has the controls.
    SetVolumeOfTv(bool),
    /// The Maximum Volume preference changed: the sliders' new top (percent).
    SetMaxVolume(f64),
    /// The PC's own volume (percent) and mute, beside the TV's, while the
    /// player plays along with the TV; `None` hides it.
    ShowPcVolume(Option<(f64, bool)>),
}

/// User intents emitted by the bar for the shell to act on.
#[derive(Debug)]
pub enum VideoControlsBarOutput {
    /// Play/pause toggled.
    TogglePlay,
    /// Skip to the next item.
    Next,
    /// Skip to the previous item.
    Previous,
    /// Scrub bar moved by the user; carries the raw `0.0..=1.0` fraction.
    SeekChanged(f64),
    /// Fullscreen button clicked.
    ToggleFullscreen,
    /// The elapsed-time button was activated → open the "Go to Time" dialog.
    GotoTimeClicked,
}

/// How long after the user moves the seek bar position ticks leave it.
const USER_SEEK_HOLD: std::time::Duration = std::time::Duration::from_millis(400);

/// The Edit button's id among the bar's buttons.
pub(crate) const EDIT: &str = "edit";

/// The bar's start, center and end zones and what goes in them, by id.
#[derive(Clone)]
pub(crate) struct BarButtons {
    pub(crate) zones: [gtk::Box; 3],
    pub(crate) controls: [(&'static str, gtk::Widget); 11],
}

/// App-local OSD controls bar.
pub struct VideoControlsBar {
    position_label: gtk::Inscription,
    duration_label: gtk::Label,
    seek_bar: gtk::Scale,
    play_button: gtk::Button,
    play_face: ButtonFace,
    subtitle_menu_button: gtk::Button,
    subtitle_menu_popover: gtk::Popover,
    audio_track_menu_button: gtk::Button,
    audio_track_menu_popover: gtk::Popover,
    /// Volume slider + button (bottom-left) and the guard that mirrors external
    /// mixer changes onto them without echoing back to the sound server.
    volume: zones::VolumeControl,
    /// The PC's own volume, shown beside the TV's while the player plays along.
    pc_volume: zones::VolumeControl,
    /// The speed control: moving it sets mpv's speed.
    speed_scale: gtk::Scale,
    /// Set while the scale shows mpv's speed, so it is not written back.
    speed_suppress: Rc<Cell<bool>>,
    /// Guard so programmatic scrub updates do not echo as user seek intents.
    suppress_seek: Rc<std::cell::Cell<bool>>,
    /// When the user last moved the seek bar: position ticks leave it alone
    /// for a moment, or a drag would jump back under the pointer.
    user_seek_at: Rc<Cell<Option<std::time::Instant>>>,
    /// For re-applying the button layout when a file opens.
    /// Live mpv handle shared with the popover callbacks (for track menus).
    mpv: MpvSlot,
    /// The hover popovers (volume / speed / voice) built in the start box.
    hover_popovers: Vec<gtk::Popover>,
    /// Bottom OSD button-zone handles used by the Appearance dialog's live
    /// layout editor.
    bar_buttons: BarButtons,
    /// The seek row, or the edit bar in edit mode; hidden without a file and
    /// on the cutting screen.
    top_stack: gtk::Stack,
    button_row: adw::BreakpointBin,
    has_media: bool,
    is_cutting: bool,
    /// Pressed in edit mode; a click asks the shell, which says back.
    edit_button: gtk::ToggleButton,
    /// Set while the shell's answer is shown, so it is not asked again.
    edit_button_syncing: Rc<Cell<bool>>,
    /// Media duration in seconds (hover-preview time + chapter-mark fractions).
    duration_secs: Rc<Cell<f64>>,
    /// Chapter list (`time_secs`, `title`): seek-bar marks + hover chapter name.
    chapters: Rc<RefCell<Vec<(f64, String)>>>,
    /// Path of the loaded local file, for the hover preview; `None` for a
    /// stream, whose ffmpeg seek is too slow to thumbnail.
    current_file: Rc<RefCell<Option<String>>>,
    /// Hover-preview thumbnail generator (ffmpeg-backed, on a worker thread).
    /// Kept alive for the bar's lifetime; dropping it stops the worker.
    thumb_gen: Rc<ThumbnailGenerator>,
    preview_popover: gtk::Popover,
}

impl Drop for VideoControlsBar {
    fn drop(&mut self) {
        // GtkStack disposes pages before Widget::destroy; the preview is not a page.
        if self.preview_popover.parent().is_some() {
            self.preview_popover.unparent();
        }
    }
}

impl Component for VideoControlsBar {
    type Init = VideoControlsBarInit;
    type Input = VideoControlsBarInput;
    type Output = VideoControlsBarOutput;
    type CommandOutput = ();
    type Root = gtk::Box;
    type Widgets = ();

    fn init_root() -> Self::Root {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 4);
        root.add_css_class("osd-controls");
        root
    }

    fn init(
        init: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let suppress_seek = Rc::new(std::cell::Cell::new(false));
        let user_seek_at: Rc<Cell<Option<std::time::Instant>>> = Rc::default();

        let duration_secs = Rc::new(Cell::new(0.0_f64));
        let chapters: Rc<RefCell<Vec<(f64, String)>>> = Rc::new(RefCell::new(Vec::new()));
        let current_file: Rc<RefCell<Option<String>>> = Rc::default();

        // Hover-preview thumbnail worker (ffmpeg-backed). Results stream back on
        // an async channel and paint the preview image while it is visible.
        let (thumb_tx, thumb_rx) = async_channel::bounded::<ThumbnailResult>(1);
        let thumb_gen = Rc::new(ThumbnailGenerator::new(thumb_tx));

        // Seek row: position, scale, duration.
        let seek_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .build();

        // An inscription: its text never resizes the window (see the audio
        // transport's position label for the measured cost of a GtkLabel).
        let position_label = gtk::Inscription::builder()
            .text("0:00")
            .min_chars(TIME_CHARS)
            .nat_chars(TIME_CHARS)
            .xalign(1.0)
            .css_classes(["time-label"])
            .build();
        let position_button = gtk::Button::builder()
            .child(&position_label)
            .css_classes(["flat", "time-label-clickable"])
            .build();
        big_gtk_kit::tooltip::name_control(&position_button, &i18n("Go to Time"));
        position_button.set_cursor_from_name(Some("pointer"));
        // The elapsed-time counter opens the "Go to Time" dialog. Keep it a real
        // button so AT-SPI and keyboard users have the same path as pointer users.
        {
            let sender = sender.clone();
            position_button.connect_clicked(move |_| {
                let _ = sender.output(VideoControlsBarOutput::GotoTimeClicked);
            });
        }
        seek_row.append(&position_button);

        let seek_adj = gtk::Adjustment::new(0.0, 0.0, 1.0, 0.01, 0.1, 0.0);
        let seek_bar = big_gtk_kit::slider::build(
            gtk::Scale::builder()
                .adjustment(&seek_adj)
                .hexpand(true)
                .draw_value(false)
                .css_classes(["seek-scale"]),
        );
        seek_bar.update_property(&[gtk::accessible::Property::Label(&i18n("Seek position"))]);

        seek_row.append(&seek_bar);

        let duration_label = gtk::Label::builder()
            .label("0:00")
            .width_chars(TIME_CHARS.cast_signed())
            .xalign(0.0)
            .css_classes(["time-label"])
            .build();
        seek_row.append(&duration_label);
        let top_stack = gtk::Stack::builder()
            .margin_start(SIDE_INSET)
            .margin_end(SIDE_INSET)
            // Each row's own width: a homogeneous stack would hold the seek row
            // to the edit row's, wider than a narrow window.
            .hhomogeneous(false)
            .vhomogeneous(false)
            .interpolate_size(true)
            .transition_type(gtk::StackTransitionType::Crossfade)
            .build();
        top_stack.add_named(&seek_row, Some("seek"));
        top_stack.add_named(&init.edit_content, Some("edit"));
        top_stack.set_visible_child_name("seek");
        root.append(&top_stack);

        // Hover preview: thumbnail frame, time and chapter at the cursor.
        let (preview_popover, preview_thumb, preview_label) =
            build_seek_preview(seek_bar.upcast_ref());
        wire_seek_hover(
            seek_bar.upcast_ref(),
            &preview_popover,
            &preview_thumb,
            &preview_label,
            &duration_secs,
            &chapters,
            &current_file,
            &thumb_gen,
            &init.settings,
        );
        wire_thumb_consumer(thumb_rx, &preview_thumb, &thumb_gen);

        let StartBoxWidgets {
            start_box,
            volume_zone,
            speed_box,
            voice_box,
            speed_scale,
            speed_suppress,
            hover_popovers,
            volume,
            pc_volume,
        } = build_start_box(&init.settings, &init.mpv, &init.tv);

        let CenterBoxWidgets {
            center_box,
            previous_button,
            play_button,
            play_face,
            next_button,
        } = build_center_box();
        wire_neighbor_preview(&previous_button, &init.mpv, -1);
        wire_neighbor_preview(&next_button, &init.mpv, 1);

        let end_widgets = build_end_box();
        let edit_button_syncing = Rc::new(Cell::new(false));
        end_widgets.edit_button.connect_toggled({
            let syncing = edit_button_syncing.clone();
            move |button| {
                if syncing.get() {
                    return;
                }
                syncing.set(true);
                button.set_active(!button.is_active());
                syncing.set(false);
                let _ = button.activate_action("win.cut", None);
            }
        });
        let zones = [start_box, center_box, end_widgets.end_box];
        let button_row = ButtonRow::new(zones.clone());
        let bar_buttons = BarButtons {
            zones,
            controls: [
                ("volume", volume_zone.upcast::<gtk::Widget>()),
                ("speed", speed_box.upcast()),
                ("voice", voice_box.upcast()),
                ("prev", previous_button.clone().upcast()),
                ("play", play_button.clone().upcast()),
                ("next", next_button.clone().upcast()),
                (EDIT, end_widgets.edit_button.clone().upcast()),
                (
                    "subtitle",
                    end_widgets.subtitle_menu_button.clone().upcast(),
                ),
                (
                    "audio-track",
                    end_widgets.audio_track_menu_button.clone().upcast(),
                ),
                ("tv", end_widgets.tv_button.clone().upcast()),
                ("fullscreen", end_widgets.fullscreen_button.clone().upcast()),
            ],
        };

        let responsive = adw::BreakpointBin::builder()
            .width_request(320)
            .height_request(36)
            .margin_start(SIDE_INSET)
            .margin_end(SIDE_INSET)
            .child(&button_row)
            .build();
        // The largest custom buttons do not fit below this width: the
        // stylesheet caps them under the class.
        let capped = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            960.0,
            adw::LengthUnit::Px,
        ));
        capped.add_setter(
            &button_row,
            "css-classes",
            Some(&["narrow-controls"].to_value()),
        );
        big_gtk_kit::breakpoint::add(&responsive, capped);
        root.append(&responsive);
        root.append(&init.cut_content);

        wire_signals(
            &sender,
            &seek_bar,
            &previous_button,
            &play_button,
            &next_button,
            &end_widgets.fullscreen_button,
            &suppress_seek,
            &user_seek_at,
        );

        let model = Self {
            top_stack,
            button_row: responsive,
            has_media: false,
            is_cutting: false,
            edit_button: end_widgets.edit_button,
            edit_button_syncing,
            position_label,
            duration_label,
            seek_bar,
            play_button,
            play_face,
            subtitle_menu_button: end_widgets.subtitle_menu_button,
            subtitle_menu_popover: end_widgets.subtitle_menu_popover,
            audio_track_menu_button: end_widgets.audio_track_menu_button,
            audio_track_menu_popover: end_widgets.audio_track_menu_popover,
            volume,
            pc_volume,
            speed_scale,
            speed_suppress,
            suppress_seek,
            user_seek_at,
            mpv: init.mpv,
            hover_popovers,
            bar_buttons,
            duration_secs,
            chapters,
            current_file,
            thumb_gen,
            preview_popover,
        };
        model.top_stack.set_visible(false);

        ComponentParts { model, widgets: () }
    }

    fn update(&mut self, message: Self::Input, _sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            VideoControlsBarInput::SetHasMedia(on) => {
                self.has_media = on;
                self.show_rows();
            }
            VideoControlsBarInput::SetCutting(on) => {
                self.is_cutting = on;
                self.show_rows();
            }
            VideoControlsBarInput::SetPaused(paused) => {
                let (icon, action) = if paused {
                    ("media-playback-start-symbolic", i18n("Play"))
                } else {
                    ("media-playback-pause-symbolic", i18n("Pause"))
                };
                self.play_face.set_icon(icon);
                self.play_face.set_name(&action);
                big_gtk_kit::tooltip::name_control(&self.play_button, &action);
            }
            VideoControlsBarInput::SetPosition(text) => self.position_label.set_text(Some(&text)),
            VideoControlsBarInput::SetDuration(text) => {
                let chars = time_label_chars(&text).max(TIME_CHARS);
                self.position_label.set_min_chars(chars);
                self.position_label.set_nat_chars(chars);
                self.duration_label.set_width_chars(chars.cast_signed());
                self.duration_label.set_label(&text);
            }
            VideoControlsBarInput::SetSeekFraction(value) => {
                // Skip moves under half a pixel: each one re-snapshots the bar.
                let width = f64::from(self.seek_bar.width());
                let user_seeking = self
                    .user_seek_at
                    .get()
                    .is_some_and(|at| at.elapsed() < USER_SEEK_HOLD);
                // Unallocated (hidden) bars draw nothing: keep them current.
                let moved = width == 0.0 || ((value - self.seek_bar.value()) * width).abs() >= 0.5;
                if moved && !user_seeking {
                    self.suppress_seek.set(true);
                    self.seek_bar.set_value(value);
                    self.suppress_seek.set(false);
                }
            }
            VideoControlsBarInput::SetTracks(tracks) => self.populate_track_menus(&tracks),
            VideoControlsBarInput::SetDurationSecs(secs) => {
                self.duration_secs.set(secs);
                // The arrows move the focused bar as they move the video.
                let share = |seconds: f64| {
                    if secs > 0.0 {
                        (seconds / secs).min(1.0)
                    } else {
                        0.0
                    }
                };
                self.seek_bar
                    .set_increments(share(SEEK_SHORT_SECS), share(SEEK_LONG_SECS));
                self.render_chapter_marks();
            }
            VideoControlsBarInput::SetEditMode(on) => {
                self.top_stack
                    .set_visible_child_name(if on { "edit" } else { "seek" });
                self.edit_button_syncing.set(true);
                self.edit_button.set_active(on);
                self.edit_button_syncing.set(false);
            }
            VideoControlsBarInput::FocusEditButton => {
                self.edit_button.grab_focus();
            }
            VideoControlsBarInput::SetChapters(chapters) => {
                self.chapters.replace(chapters);
                self.render_chapter_marks();
            }
            VideoControlsBarInput::SetCurrentFile(path) => {
                self.thumb_gen.invalidate();
                self.preview_popover.popdown();
                self.current_file.replace(path);
            }
            VideoControlsBarInput::SetVolume(volume) => {
                // Mirror the mixer onto the slider; the guard keeps the scale's
                // handler from pushing the value straight back to the server.
                self.volume.suppress.set(true);
                self.volume.scale.set_value(volume);
                self.volume.suppress.set(false);
            }
            VideoControlsBarInput::SetSpeed(speed) => {
                // Shown only: a queued value written back could undo a newer
                // key press.
                self.speed_suppress.set(true);
                self.speed_scale.set_value(speed);
                self.speed_suppress.set(false);
            }
            VideoControlsBarInput::SetMuted(muted) => {
                self.volume.sound.show(muted, self.volume.scale.value());
            }
            VideoControlsBarInput::ShowPcVolume(pc) => {
                if let Some((volume, muted)) = pc {
                    self.pc_volume.suppress.set(true);
                    self.pc_volume.scale.set_value(volume);
                    self.pc_volume.suppress.set(false);
                    self.pc_volume.sound.show(muted, volume);
                }
                self.pc_volume.volume_box.set_visible(pc.is_some());
                self.volume.mark.set_visible(pc.is_some());
                self.pc_volume.mark.set_visible(pc.is_some());
            }
            VideoControlsBarInput::SetMaxVolume(maximum) => {
                self.volume.set_maximum(maximum);
                self.pc_volume.set_maximum(maximum);
            }
            VideoControlsBarInput::SetVolumeOfTv(tv) => {
                let label = if tv {
                    i18n("TV Volume")
                } else {
                    i18n("Volume")
                };
                if let Some(title) = &self.volume.title {
                    title.set_label(&label);
                }
                self.volume
                    .scale
                    .update_property(&[gtk::accessible::Property::Label(&label)]);
            }
        }
    }
}

impl VideoControlsBar {
    /// Every popover of the bar: the hover ones (volume, speed, voice) and
    /// [`Self::menu_popovers`]. Long-lived (built once), safe to clone.
    pub fn popovers(&self) -> Vec<gtk::Popover> {
        let mut popovers = self.hover_popovers.clone();
        popovers.extend(self.menu_popovers());
        popovers
    }

    /// The volume, speed and voice popovers, which a resting pointer opens.
    pub fn hover_popovers(&self) -> &[gtk::Popover] {
        &self.hover_popovers
    }

    /// The menus a click opens.
    pub fn menu_popovers(&self) -> [gtk::Popover; 2] {
        [
            self.subtitle_menu_popover.clone(),
            self.audio_track_menu_popover.clone(),
        ]
    }

    fn show_rows(&self) {
        self.top_stack
            .set_visible(self.has_media && !self.is_cutting);
        self.button_row.set_visible(!self.is_cutting);
    }

    /// The Edit button, which edit mode's buttons fly out of.
    pub(crate) fn edit_button(&self) -> gtk::Widget {
        self.edit_button.clone().upcast()
    }

    /// The bar's zones and buttons, for the shell to place.
    pub(crate) fn buttons(&self) -> BarButtons {
        self.bar_buttons.clone()
    }

    /// Redraw the seek-bar chapter marks. The scale runs `0.0..=1.0`, so each
    /// chapter is placed at `time/duration`. No-op until the duration is known.
    fn render_chapter_marks(&self) {
        self.seek_bar.clear_marks();
        let duration = self.duration_secs.get();
        if duration <= 0.0 {
            return;
        }
        for (time, _title) in self.chapters.borrow().iter() {
            self.seek_bar.add_mark(
                (time / duration).clamp(0.0, 1.0),
                gtk::PositionType::Top,
                None,
            );
        }
    }
}
