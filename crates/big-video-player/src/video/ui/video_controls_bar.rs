//! The bar under the video: the seek bar over a row of buttons.
//!
//! At the start are volume, voice, speed and the audio track; in the middle
//! previous, play and next, which never show a name; at the end cut, TV,
//! subtitles and full screen. `zones` builds them, `tracks` fills the two track
//! menus and `seek_preview` shows the picture under the pointer. A person may
//! move the buttons: `video_shell/osd_buttons.rs`.
//!
//! A button sends a `VideoControlsBarOutput` and the window sends back what
//! to show. Volume, speed and voice change mpv themselves, so that the sound
//! follows the pointer.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use big_media_components::seek_bar;
use big_media_data::i18n::{i18n, pi18n};
use big_media_data::settings::Settings;
use big_media_runtime::player::mpv_backend::{MpvBackend, TrackMetadata};
use relm4::{Component, ComponentParts, ComponentSender};

use crate::video::ui::appearance::layout::BarLayout;
use crate::video::ui::marking::pictures::Changed;
pub(crate) mod named_buttons;
pub(in crate::video::ui) mod seek_preview;
mod signals;
mod tracks;

mod zones;

use named_buttons::{ButtonFace, ButtonRow};
use seek_preview::{SeekPreview, wire_neighbor_preview, wire_seek_hover};
use signals::wire_signals;
use zones::{
    CenterBoxWidgets, StartBoxWidgets, build_center_box, build_end_box, build_start_box,
    follow_fullscreen,
};

/// Characters each time label keeps while the duration is unknown, the width
/// of "0:00:00".
const TIME_CHARS: u32 = 7;

/// The rows' distance from the bar's sides.
const SIDE_INSET: i32 = 8;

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
    /// What takes the place of both rows on the cutting screen.
    pub cut_content: gtk::Widget,
}

/// Display state pushed into the bar by the shell.
#[derive(Debug)]
pub enum VideoControlsBarInput {
    /// A file is open (shows the bar) or not (the welcome screen).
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
    /// The cutting screen on or off: its content, or the seek row and buttons.
    SetCutting(bool),
    /// How the player shows the video, for the picture over the seek bar.
    SetChanged(Option<Changed>),
    /// Give the keyboard focus to the Cut button, where leaving the cutting
    /// screen returns a focus it hid.
    FocusCutButton,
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

/// What the bar asks the window for.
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
    /// The time was pressed, which opens "Go to Time".
    GotoTimeClicked,
}

/// How long after the user moves the seek bar position ticks leave it.
const USER_SEEK_HOLD: std::time::Duration = std::time::Duration::from_millis(400);

/// The Cut button's id among the bar's buttons.
pub(crate) const CUT: &str = "cut";

/// The bar's start, center and end zones and what goes in them, by id.
#[derive(Clone)]
pub(crate) struct BarButtons {
    pub(crate) zones: [gtk::Box; 3],
    pub(crate) controls: [(&'static str, gtk::Widget); 11],
    pub(crate) rows: BarRows,
}

/// What the bar's two layouts draw differently, beside the buttons' places.
#[derive(Clone)]
pub(crate) struct BarRows {
    bar: gtk::Box,
    buttons: ButtonRow,
    seek_row: gtk::Box,
    /// The position and the duration at the seek row's end.
    times: gtk::Box,
    position: gtk::Button,
    /// Between the position and the duration.
    slash: gtk::Label,
}

impl BarRows {
    /// Put the times at the end of `seek_row`.
    pub(crate) fn new(
        bar: &gtk::Box,
        seek_row: &gtk::Box,
        buttons: &ButtonRow,
        position: &gtk::Button,
        duration: &gtk::Label,
    ) -> Self {
        let slash = gtk::Label::builder()
            .label("/")
            .margin_end(4)
            .css_classes(["time-label"])
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build();
        let times = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        times.append(position);
        times.append(&slash);
        times.append(duration);
        seek_row.append(&times);
        Self {
            bar: bar.clone(),
            buttons: buttons.clone(),
            seek_row: seek_row.clone(),
            times,
            position: position.clone(),
            slash,
        }
    }

    pub(crate) fn set_layout(&self, layout: BarLayout) {
        let is_classic = layout == BarLayout::Classic;
        self.buttons.set_spread(is_classic);
        self.slash.set_visible(!is_classic);
        // The classic seek bar runs between the two times.
        let (from, to) = if is_classic {
            (&self.times, &self.seek_row)
        } else {
            (&self.seek_row, &self.times)
        };
        if self.position.parent().as_ref() == Some(from.upcast_ref()) {
            from.remove(&self.position);
            to.prepend(&self.position);
        }
        if is_classic {
            self.bar.add_css_class("classic-bar");
        } else {
            self.bar.remove_css_class("classic-bar");
        }
    }
}

/// The bar under the video.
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
    tv_popover: gtk::Popover,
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
    /// Live mpv handle shared with the popover callbacks (for track menus).
    mpv: MpvSlot,
    /// The hover popovers (volume / speed / voice) built in the start box.
    hover_popovers: Vec<gtk::Popover>,
    /// The zones and buttons the shell's `OsdButtons` places.
    bar_buttons: BarButtons,
    /// What the person sees as the bar, once a file is open. The component's
    /// root is as wide as the window; this is as wide as its buttons while it
    /// floats.
    bar: gtk::Box,
    /// Hidden on the cutting screen.
    seek_row: gtk::Box,
    button_row: ButtonRow,
    has_media: bool,
    is_cutting: Rc<Cell<bool>>,
    cut_button: gtk::Button,
    /// Media duration in seconds (hover-preview time + chapter-mark fractions).
    duration_secs: Rc<Cell<f64>>,
    /// Chapter list (`time_secs`, `title`): seek-bar marks + hover chapter name.
    chapters: Rc<RefCell<Vec<(f64, String)>>>,
    /// Path of the loaded local file, for the hover preview; `None` for a
    /// stream, whose ffmpeg seek is too slow to thumbnail.
    current_file: Rc<RefCell<Option<String>>>,
    preview: Rc<SeekPreview>,
}

impl Drop for VideoControlsBar {
    fn drop(&mut self) {
        // GtkStack disposes pages before Widget::destroy; the preview is not a page.
        self.preview.detach();
    }
}

impl Component for VideoControlsBar {
    type Init = VideoControlsBarInit;
    type Input = VideoControlsBarInput;
    type Output = VideoControlsBarOutput;
    type CommandOutput = ();
    type Root = adw::BreakpointBin;
    type Widgets = ();

    fn init_root() -> Self::Root {
        adw::BreakpointBin::builder()
            .width_request(320)
            .height_request(36)
            .build()
    }

    fn init(
        init: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let bar = gtk::Box::new(gtk::Orientation::Vertical, 4);
        bar.add_css_class("osd-controls");
        root.set_child(Some(&bar));

        let suppress_seek = Rc::new(std::cell::Cell::new(false));
        let user_seek_at: Rc<Cell<Option<std::time::Instant>>> = Rc::default();

        let duration_secs = Rc::new(Cell::new(0.0_f64));
        let chapters: Rc<RefCell<Vec<(f64, String)>>> = Rc::new(RefCell::new(Vec::new()));
        let current_file: Rc<RefCell<Option<String>>> = Rc::default();

        // Seek row: scale, position / duration.
        let seek_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .margin_start(SIDE_INSET)
            .margin_end(SIDE_INSET)
            .build();

        // An inscription: its text never resizes the window (see the audio
        // transport's position label for the measured cost of a GtkLabel).
        let position_label = gtk::Inscription::builder()
            .text("0:00")
            .min_chars(TIME_CHARS)
            .nat_chars(TIME_CHARS)
            .xalign(1.0)
            .css_classes(["time-label", "time-now"])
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
        let seek_adj = gtk::Adjustment::new(0.0, 0.0, 1.0, 0.01, 0.1, 0.0);
        let seek_bar = big_gtk_kit::slider::build(
            gtk::Scale::builder()
                .adjustment(&seek_adj)
                .hexpand(true)
                .draw_value(false)
                .css_classes(["seek-scale"]),
        );
        seek_bar.update_property(&[gtk::accessible::Property::Label(&i18n("Seek position"))]);
        seek_bar::tell_time(&seek_bar, &duration_secs);

        seek_row.append(&seek_bar);

        let duration_label = gtk::Label::builder()
            .label("0:00")
            .css_classes(["time-label"])
            .build();
        bar.append(&seek_row);

        // Hover preview: thumbnail frame, time and chapter at the cursor.
        let preview = Rc::new(SeekPreview::new(seek_bar.upcast_ref(), false));
        wire_seek_hover(
            seek_bar.upcast_ref(),
            &preview,
            &duration_secs,
            &chapters,
            &current_file,
            &init.settings,
        );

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
                (CUT, end_widgets.cut_button.clone().upcast()),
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
            rows: BarRows::new(
                &bar,
                &seek_row,
                &button_row,
                &position_button,
                &duration_label,
            ),
        };

        follow_fullscreen(
            &root,
            &button_row,
            &end_widgets.fullscreen_button,
            &end_widgets.fullscreen_face,
        );
        button_row.set_margin_start(SIDE_INSET);
        button_row.set_margin_end(SIDE_INSET);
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
        big_gtk_kit::breakpoint::add(&root, capped);
        bar.append(&button_row);
        bar.append(&init.cut_content);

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
            bar,
            seek_row,
            button_row,
            has_media: false,
            is_cutting: Rc::default(),
            cut_button: end_widgets.cut_button,
            position_label,
            duration_label,
            seek_bar,
            play_button,
            play_face,
            subtitle_menu_button: end_widgets.subtitle_menu_button,
            subtitle_menu_popover: end_widgets.subtitle_menu_popover,
            audio_track_menu_button: end_widgets.audio_track_menu_button,
            audio_track_menu_popover: end_widgets.audio_track_menu_popover,
            tv_popover: end_widgets.tv_popover,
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
            preview,
        };
        model.show_rows();
        // The look gives and takes the bar's classes.
        model.bar.connect_css_classes_notify({
            let is_cutting = Rc::downgrade(&model.is_cutting);
            move |bar| {
                if let Some(is_cutting) = is_cutting.upgrade() {
                    fit(bar, is_cutting.get());
                }
            }
        });

        ComponentParts { model, widgets: () }
    }

    fn update(&mut self, message: Self::Input, _sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            VideoControlsBarInput::SetHasMedia(on) => {
                self.has_media = on;
                self.show_rows();
            }
            VideoControlsBarInput::SetCutting(on) => {
                self.is_cutting.set(on);
                self.show_rows();
                fit(&self.bar, on);
            }
            VideoControlsBarInput::SetPaused(paused) => {
                let (icon, action) = if paused {
                    ("media-playback-start-symbolic", i18n("Play"))
                } else {
                    ("media-playback-pause-symbolic", i18n("Pause"))
                };
                self.play_face.set_icon(icon);
                big_gtk_kit::tooltip::name_control(&self.play_button, &action);
            }
            VideoControlsBarInput::SetPosition(text) => self.position_label.set_text(Some(&text)),
            VideoControlsBarInput::SetDuration(text) => {
                // A live stream has no duration, and its position grows.
                let is_known = text.contains(|digit| matches!(digit, '1'..='9'));
                let chars = if is_known {
                    u32::try_from(text.chars().count()).unwrap_or(TIME_CHARS)
                } else {
                    TIME_CHARS
                };
                self.position_label.set_min_chars(chars);
                self.position_label.set_nat_chars(chars);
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
                seek_bar::set_key_steps(&self.seek_bar, secs);
                self.render_chapter_marks();
            }
            VideoControlsBarInput::FocusCutButton => {
                self.cut_button.grab_focus();
            }
            VideoControlsBarInput::SetChapters(chapters) => {
                self.chapters.replace(chapters);
                self.render_chapter_marks();
            }
            VideoControlsBarInput::SetChanged(changed) => self.preview.show_changed(changed),
            VideoControlsBarInput::SetCurrentFile(path) => {
                self.preview.forget();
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

/// Floating, the bar is as wide as its buttons and stands in the middle; across
/// the window it fills it, as the cutting screen and the classic layout, whose
/// buttons stand at its ends, always do.
fn fit(bar: &gtk::Box, is_cutting: bool) {
    let floats = bar.has_css_class("big-float-dock") && !bar.has_css_class("classic-bar");
    bar.set_halign(if floats && !is_cutting {
        gtk::Align::Center
    } else {
        gtk::Align::Fill
    });
}

impl VideoControlsBar {
    /// The bar itself, inside the component's root.
    pub fn bar(&self) -> &gtk::Box {
        &self.bar
    }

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
    pub fn menu_popovers(&self) -> [gtk::Popover; 3] {
        [
            self.subtitle_menu_popover.clone(),
            self.audio_track_menu_popover.clone(),
            self.tv_popover.clone(),
        ]
    }

    /// The card "Watch on TV" opens, empty until the shell gives it a page.
    pub(crate) fn tv_popover(&self) -> &gtk::Popover {
        &self.tv_popover
    }

    /// Show `page` in the open TV card.
    pub(crate) fn set_tv_page(&self, page: &gtk::Widget) {
        tracks::set_tv_page(&self.tv_popover, page);
    }

    fn show_rows(&self) {
        let is_cutting = self.is_cutting.get();
        self.bar.set_visible(self.has_media || is_cutting);
        self.seek_row.set_visible(!is_cutting);
        self.button_row.set_visible(!is_cutting);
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
