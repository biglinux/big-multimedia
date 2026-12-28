// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! Shared audio playback bar for BigLinux media apps.
//!
//! Unlike a video transport, the audio one
//! carries hover-driven volume/speed/voice controls, shuffle/repeat toggles,
//! a lyrics toggle, plus a status label and a blurred
//! album-art background, and it has no fullscreen or frame-step controls.
//!
//! This builder owns the widget tree only. mpv/MPRIS/settings side effects and
//! the hover popovers ([`crate::player_chrome`]) are wired by the panel that
//! mounts it, against the public fields.

use adw::prelude::*;
use big_gtk_kit::tooltip;
use relm4::gtk;

use super::cut_timeline::CutTimeline;

/// Translated tooltip/accessible labels for the audio transport controls.
#[expect(
    missing_docs,
    reason = "each field is named for the text or state it holds"
)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigAudioTransportLabels {
    pub seek: String,
    pub cut_timeline: String,
    pub play: String,
    pub pause: String,
    pub previous: String,
    pub next: String,
    pub shuffle: String,
    pub repeat: String,
    pub volume: String,
    /// The PC's own volume, beside the TV's while the player plays along.
    pub pc_volume: String,
    /// The words that tell the TV's volume and the PC's apart.
    pub tv_mark: String,
    pub pc_mark: String,
    pub speed: String,
    pub voice: String,
    /// The word beside the voice button; [`Self::voice`] names it in full.
    pub voice_word: String,
    pub trim_export: String,
    pub lyrics: String,
    pub status: String,
    pub album_art: String,
}

/// Audio transport widget tree: seek row, hover volume/speed/voice, transport
/// buttons, shuffle/repeat/lyrics, status label, blurred art overlay.
#[expect(missing_docs, reason = "each field is named for its widget")]
#[derive(Debug, Clone)]
pub struct BigAudioTransport {
    /// The bar over the blurred album art.
    pub root: gtk::Overlay,
    /// The position in percent, `0..=100`.
    pub seek_bar: gtk::Scale,
    pub cut_timeline: CutTimeline,
    bar_stack: gtk::Stack,
    seek_row: gtk::Box,
    pub position_label: gtk::Inscription,
    pub duration_label: gtk::Label,
    pub volume_hover_box: gtk::Box,
    pub volume_button: gtk::Button,
    pub volume_label: gtk::Label,
    /// "TV", shown while the PC's volume is.
    volume_mark: gtk::Label,
    pub pc_volume_hover_box: gtk::Box,
    pub pc_volume_button: gtk::Button,
    pub pc_volume_label: gtk::Label,
    pub speed_hover_box: gtk::Box,
    pub speed_button: gtk::Button,
    pub speed_label: gtk::Label,
    pub voice_hover_box: gtk::Box,
    pub voice_button: gtk::Button,
    pub previous_button: gtk::Button,
    pub play_button: gtk::Button,
    /// The play button's name in each state: the action a click takes.
    play_label: String,
    pause_label: String,
    pub next_button: gtk::Button,
    pub status_label: gtk::Label,
    pub trim_export_button: gtk::Button,
    pub shuffle_button: gtk::ToggleButton,
    pub repeat_button: gtk::ToggleButton,
    repeat_icon: gtk::Image,
    pub lyrics_button: gtk::ToggleButton,
    pub blur_bg: gtk::Picture,
}

impl BigAudioTransport {
    /// Build the audio transport widget tree with these texts.
    #[must_use]
    pub fn new(labels: BigAudioTransportLabels) -> Self {
        let playback_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .vexpand(false)
            .css_classes(["toolbar", "playback-bar"])
            .build();

        // Seek row: position, scale, duration.
        let (seek_bar, cut_timeline, bar_stack, position_label, duration_label) =
            build_seek_row(&labels);
        let seek_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .margin_start(16)
            .margin_end(16)
            .margin_top(6)
            .build();
        seek_row.append(&position_label);
        seek_row.append(&bar_stack);
        seek_row.append(&duration_label);
        playback_bar.append(&seek_row);

        // A row of its own: beside the buttons, the bar's narrowest width left
        // room for a few letters of a status.
        let status_label = gtk::Label::builder()
            .xalign(1.0)
            .justify(gtk::Justification::Right)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .lines(2)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .margin_start(16)
            .margin_end(16)
            .visible(false)
            .css_classes(["caption"])
            .build();
        status_label.update_property(&[gtk::accessible::Property::Label(&labels.status)]);
        status_label.connect_label_notify(|label| label.set_visible(!label.label().is_empty()));
        playback_bar.append(&status_label);

        let controls_row = gtk::CenterBox::builder()
            .margin_start(12)
            .margin_end(12)
            .margin_top(4)
            .margin_bottom(8)
            .build();

        // start: volume / speed / voice
        let full_volume = crate::player_chrome::percent_text(100.0);
        let (volume_hover_box, volume_button, volume_label) = build_hover_control(
            "audio-volume-high-symbolic",
            &labels.volume,
            &full_volume,
            3,
        );
        crate::player_chrome::hold_volume_readout_width(&volume_label);
        let volume_mark = sound_mark(&labels.tv_mark);
        volume_mark.set_visible(false);
        volume_hover_box.prepend(&volume_mark);
        let (pc_volume_hover_box, pc_volume_button, pc_volume_label) = build_hover_control(
            "audio-volume-high-symbolic",
            &labels.pc_volume,
            &full_volume,
            3,
        );
        crate::player_chrome::hold_volume_readout_width(&pc_volume_label);
        pc_volume_hover_box.prepend(&sound_mark(&labels.pc_mark));
        pc_volume_hover_box.set_visible(false);
        let (speed_hover_box, speed_button, speed_label) =
            build_hover_control("power-profile-performance-symbolic", &labels.speed, "1×", 5);
        let (voice_hover_box, voice_button, _) = build_hover_control(
            "avatar-default-symbolic",
            &labels.voice,
            &labels.voice_word,
            -1,
        );
        let start_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(2)
            .valign(gtk::Align::Center)
            .build();
        start_box.append(&volume_hover_box);
        start_box.append(&pc_volume_hover_box);
        start_box.append(&speed_hover_box);
        start_box.append(&voice_hover_box);
        controls_row.set_start_widget(Some(&start_box));

        // center: prev / play / next
        let previous_button =
            tooltip::icon_button("media-skip-backward-symbolic", &labels.previous, &[]);
        previous_button.set_has_frame(false);
        let play_button = tooltip::icon_button(
            "media-playback-start-symbolic",
            &labels.play,
            &["circular", "suggested-action"],
        );
        play_button.set_size_request(42, 42);
        let next_button = tooltip::icon_button("media-skip-forward-symbolic", &labels.next, &[]);
        next_button.set_has_frame(false);
        let center_box = gtk::Box::builder()
            .spacing(4)
            .valign(gtk::Align::Center)
            .halign(gtk::Align::Center)
            .build();
        center_box.append(&previous_button);
        center_box.append(&play_button);
        center_box.append(&next_button);
        controls_row.set_center_widget(Some(&center_box));

        // end: trim-export / shuffle / repeat / lyrics, named by their tooltips
        let trim_export_button =
            tooltip::icon_button("edit-cut-symbolic", &labels.trim_export, &[]);
        trim_export_button.set_has_frame(false);
        let shuffle_button = tooltip::icon_toggle_button(
            "media-playlist-shuffle-symbolic",
            &labels.shuffle,
            false,
            &[],
        );
        shuffle_button.set_has_frame(false);
        let repeat_icon = gtk::Image::from_icon_name("media-playlist-repeat-symbolic");
        let repeat_button = gtk::ToggleButton::builder()
            .child(&repeat_icon)
            .has_frame(false)
            .build();
        tooltip::name_control(&repeat_button, &labels.repeat);
        // Lyrics are words shown along the music, as subtitles are along a video.
        let lyrics_button = tooltip::icon_toggle_button(
            "media-view-subtitles-symbolic",
            &labels.lyrics,
            false,
            &[],
        );
        lyrics_button.set_has_frame(false);
        let end_box = gtk::Box::builder()
            .spacing(4)
            .valign(gtk::Align::Center)
            .build();
        end_box.append(&trim_export_button);
        end_box.append(&shuffle_button);
        end_box.append(&repeat_button);
        end_box.append(&lyrics_button);
        controls_row.set_end_widget(Some(&end_box));

        playback_bar.append(&controls_row);

        // Blurred album-art background behind the bar.
        // Expand + FILL on both axes so the cover always covers the full bar
        // regardless of its intrinsic aspect ratio.
        let blur_bg = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Cover)
            .can_target(false)
            .can_focus(false)
            .visible(false)
            .hexpand(true)
            .vexpand(true)
            .halign(gtk::Align::Fill)
            .valign(gtk::Align::Fill)
            .css_classes(["blur-bg"])
            .build();
        blur_bg.update_property(&[gtk::accessible::Property::Label(&labels.album_art)]);

        let root = gtk::Overlay::new();
        root.set_child(Some(&playback_bar));
        root.add_overlay(&blur_bg);

        Self {
            root,
            seek_bar,
            cut_timeline,
            bar_stack,
            seek_row,
            position_label,
            duration_label,
            volume_hover_box,
            volume_button,
            volume_label,
            volume_mark,
            pc_volume_hover_box,
            pc_volume_button,
            pc_volume_label,
            speed_hover_box,
            speed_button,
            speed_label,
            voice_hover_box,
            voice_button,
            previous_button,
            play_button,
            play_label: labels.play,
            pause_label: labels.pause,
            next_button,
            status_label,
            trim_export_button,
            shuffle_button,
            repeat_button,
            repeat_icon,
            lyrics_button,
            blur_bg,
        }
    }

    /// Show either the normal seek scale or the trim-mode cut timeline.
    pub fn set_cut_timeline_visible(&self, visible: bool) {
        self.bar_stack
            .set_visible_child_name(if visible { "cut" } else { "seek" });
        self.cut_timeline.queue_draw();
    }

    /// A live stream has no length, pace or order: hide the seek row, speed,
    /// cut, shuffle and repeat while one plays.
    pub fn set_live(&self, live: bool) {
        self.seek_row.set_visible(!live);
        self.speed_hover_box.set_visible(!live);
        self.trim_export_button.set_visible(!live);
        self.shuffle_button.set_visible(!live);
        self.repeat_button.set_visible(!live);
    }

    /// Show the repeat mode on the repeat button: its icon and its name.
    pub fn set_repeat_mode(&self, icon_name: &str, name: &str) {
        self.repeat_icon.set_icon_name(Some(icon_name));
        tooltip::name_control(&self.repeat_button, name);
    }

    /// Show the PC's volume beside the TV's, each with its mark, or the one
    /// volume alone.
    pub fn set_pc_volume_visible(&self, visible: bool) {
        self.pc_volume_hover_box.set_visible(visible);
        self.volume_mark.set_visible(visible);
    }

    /// Show on the play button the action a click takes while `paused`.
    pub fn set_paused(&self, paused: bool) {
        super::set_play_pause(
            &self.play_button,
            paused,
            &self.play_label,
            &self.pause_label,
        );
    }
}

/// Build a hover-control cluster: a flat icon button plus a caption label,
/// returned with the wrapping box used as the popover hover anchor.
fn build_hover_control(
    icon_name: &str,
    label: &str,
    initial_text: &str,
    width_chars: i32,
) -> (gtk::Box, gtk::Button, gtk::Label) {
    let hover_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(2)
        .build();
    let button = tooltip::icon_button(icon_name, label, &["image-button", "flat"]);
    // The popover that opens on hover names the control; a tooltip would cover it.
    button.set_has_tooltip(false);
    let value_label = gtk::Label::builder()
        .label(initial_text)
        .width_chars(width_chars)
        .xalign(0.0)
        .css_classes(["caption"])
        .build();
    hover_box.append(&button);
    hover_box.append(&value_label);
    (hover_box, button, value_label)
}

/// The word before a volume button that says whose sound it is.
fn sound_mark(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .css_classes(["caption-heading", "dim-label"])
        .margin_start(4)
        .build()
}

/// Characters reserved for each time label: "0:00" plus a spare, so digits of
/// uneven width never clip. [`time_label_chars`] widens both for long media.
pub const TIME_CHARS: u32 = 5;

/// Characters a time label needs to show a time as long as `duration`.
#[must_use]
pub fn time_label_chars(duration: &str) -> u32 {
    u32::try_from(duration.chars().count()).map_or(TIME_CHARS, |chars| (chars + 1).max(TIME_CHARS))
}

/// Build the seek row scale plus the position/duration labels.
fn build_seek_row(
    labels: &BigAudioTransportLabels,
) -> (
    gtk::Scale,
    CutTimeline,
    gtk::Stack,
    gtk::Inscription,
    gtk::Label,
) {
    // An inscription, not a label: its width does not follow the text, so the
    // once-a-second change repaints it alone. A GtkLabel relayouts the window,
    // and GTK's synthetic pointer motion after the relayout keeps a hovered
    // list's overlay scrollbar fading in and out, ~27 frames a second.
    let position_label = gtk::Inscription::builder()
        .text("0:00")
        .min_chars(TIME_CHARS)
        .nat_chars(TIME_CHARS)
        .xalign(1.0)
        .css_classes(["caption"])
        .build();
    let adjustment = gtk::Adjustment::new(0.0, 0.0, 100.0, 5.0, 0.0, 0.0);
    let seek_bar = big_gtk_kit::slider::build(
        gtk::Scale::builder()
            .orientation(gtk::Orientation::Horizontal)
            .draw_value(false)
            .hexpand(true)
            .adjustment(&adjustment),
    );
    // No tooltip: the hover popover shows the time under the pointer.
    seek_bar.update_property(&[gtk::accessible::Property::Label(&labels.seek)]);
    let cut_timeline = CutTimeline::new(&labels.cut_timeline);
    cut_timeline.set_tooltip_text(Some(&labels.cut_timeline));
    let bar_stack = gtk::Stack::builder().hexpand(true).build();
    bar_stack.add_named(&seek_bar, Some("seek"));
    bar_stack.add_named(&cut_timeline, Some("cut"));
    bar_stack.set_visible_child_name("seek");
    let duration_label = gtk::Label::builder()
        .label("0:00")
        .width_chars(TIME_CHARS.cast_signed())
        .xalign(0.0)
        .css_classes(["caption"])
        .build();
    (
        seek_bar,
        cut_timeline,
        bar_stack,
        position_label,
        duration_label,
    )
}
