//! Relm4 wrapper around `BigAudioTransport` (the audio playback bar).
//!
//! Push-model Component: the transport buttons and hover popovers emit typed
//! `AudioPlaybackBarOutput` intents; the shell owns mpv/MPRIS/settings and
//! pushes display state back via `AudioPlaybackBarInput`. The component owns
//! its three hover popovers internally (volume/speed/voice), built with the
//! shared `big-media-runtime` factories, so the side effects stay app-side.
//! Manual `impl Component` idiom (no `view!` macro).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use relm4::{Component, ComponentParts, ComponentSender};

use big_media_components::playback::audio_transport::{BigAudioTransport, BigAudioTransportSpec};
use big_media_components::playback::queue::RepeatMode;
use big_media_data::i18n::i18n;

use big_media_components::player_chrome::{
    build_speed_popover, build_voice_popover, build_volume_popover, name_mute_button,
    set_volume_maximum, setup_exclusive_hover_popover_group, volume_icon_name, volume_readout,
};

use crate::cut_timeline::{install_cut_timeline_draw, wire_cut_timeline_interaction};

/// Construction parameters for [`AudioPlaybackBar`].
#[derive(Clone)]
pub struct AudioPlaybackBarInit {
    /// Transport widget spec (translated labels + whether voice is available).
    pub spec: BigAudioTransportSpec,
    /// Maximum volume percent the volume slider allows (e.g. 150).
    pub max_volume: f64,
    /// Initial volume percent for the slider.
    pub initial_volume: f64,
    /// Initial voice-enhancement strength percent (0 when inactive).
    pub initial_voice_pct: f64,
    /// Optional trim controls shown above the transport while trim mode is active.
    pub trim_content: Option<gtk::Widget>,
    /// The noise reduction's settings, shown under the voice slider.
    pub voice_settings: gtk::Widget,
}

/// Display state pushed into the bar by the shell.
#[derive(Debug)]
pub enum AudioPlaybackBarInput {
    /// Enable/disable the transport controls (play/prev/next/shuffle/repeat/seek).
    SetControlsSensitive(bool),
    /// Reflect the paused state on the play button icon.
    SetPaused(bool),
    /// Set the elapsed-position label text.
    SetPosition(String),
    /// Set the total duration in seconds, shown and used for the time under
    /// the pointer.
    SetDuration(f64),
    /// Set the seek slider value (`0..=100`); does not emit a seek intent.
    SetSeekValue(f64),
    /// Set the media duration in seconds for trim timeline geometry.
    SetDurationSecs(f64),
    /// Trim mode: each cut's `(id, start, end)` to paint on the cut timeline.
    SetCutSegments(Vec<(u64, f64, f64)>),
    /// Trim mode: pending first mark, if any.
    SetPendingMark(Option<f64>),
    /// Trim mode on/off: swaps the seek scale for the cut timeline and reveals
    /// trim controls above the transport.
    SetEditMode(bool),
    /// A live stream plays: hide what only a file has (position, speed, cut,
    /// shuffle, repeat).
    SetLive(bool),
    /// Reflect the shuffle state on the toggle without emitting.
    SetShuffleActive(bool),
    /// Reflect the repeat mode (icon + active) without emitting.
    SetRepeat(RepeatMode),
    /// Set the status label text.
    SetStatus(String),
    /// Set the volume's readout, icon and mute button.
    SetVolumeIndicator {
        /// Volume percent.
        volume: f64,
        /// Whether the sound is muted at that volume.
        muted: bool,
    },
    /// Set the volume slider value (`0..=max_volume`) without emitting.
    SetVolumeValue(f64),
    /// Show a speed set from outside the bar (MPRIS); the bar answers with
    /// [`AudioPlaybackBarOutput::SpeedChanged`] when it differs.
    SetSpeed(f64),
    /// Set the slider's maximum volume percent; a higher value comes down to it.
    SetMaxVolume(f64),
    /// Whose volume the slider moves: the TV's while a TV has the transport.
    SetVolumeOfTv(bool),
    /// The PC's own volume percent and mute, shown beside the TV's while the
    /// player plays along with a TV; `None` hides it.
    ShowPcVolume(Option<(f64, bool)>),
    /// Reflect the lyrics-panel visibility on the toggle without emitting.
    SetLyricsActive(bool),
    /// Set (or clear) the blurred album-art background.
    SetBlurArt(Option<gtk::gdk::Texture>),
}

/// User intents emitted by the bar for the shell to act on.
#[derive(Debug)]
pub enum AudioPlaybackBarOutput {
    /// Play/pause toggled.
    TogglePlay,
    /// Skip to the next track.
    Next,
    /// Skip to the previous track.
    Previous,
    /// Seek slider moved by the user; carries the raw `0..=100` value.
    SeekChanged(f64),
    /// A cut's edge/body was dragged on the cut timeline.
    SegmentEdgeAdjusted {
        /// Segment id.
        id: u64,
        /// New start in seconds.
        start: f64,
        /// New end in seconds.
        end: f64,
    },
    /// Shuffle toggled; carries the new active state.
    ToggleShuffle(bool),
    /// Repeat button clicked: advance to the next repeat mode.
    CycleRepeat,
    /// Lyrics toggled; carries the new active state.
    ToggleLyrics(bool),
    /// Open the visual trim/export mode for the current track.
    ShowTrimExport,
    /// Volume slider moved; carries the new percent.
    VolumeChanged(f64),
    /// Volume button or its popover's Mute clicked (mute/unmute).
    VolumeMuteToggled,
    /// The PC's volume slider moved; carries the new percent.
    PcVolumeChanged(f64),
    /// The PC's volume button or its popover's Mute clicked (mute/unmute).
    PcVolumeMuteToggled,
    /// Speed slider moved; carries the new multiplier.
    SpeedChanged(f64),
    /// Voice strength slider moved; carries the new percent.
    VoiceChanged(f64),
}

/// Relm4 wrapper around the audio [`BigAudioTransport`].
pub struct AudioPlaybackBar {
    transport: BigAudioTransport,
    trim_controls_revealer: gtk::Revealer,
    cut_segments: Rc<RefCell<Vec<(u64, f64, f64)>>>,
    pending_mark: Rc<RefCell<Option<f64>>>,
    seek_fraction: Rc<Cell<f64>>,
    duration_secs: Rc<Cell<f64>>,
    /// The duration the bar shows: the playing file's, or the TV's while
    /// one has the transport.
    shown_duration: Rc<Cell<f64>>,
    volume_scale: gtk::Scale,
    mute_button: gtk::Button,
    pc_volume_scale: gtk::Scale,
    pc_mute_button: gtk::Button,
    speed_scale: gtk::Scale,
    /// Guards programmatic toggle/slider updates from re-emitting intents.
    updating: Rc<Cell<bool>>,
    /// Hover popovers kept alive for the lifetime of the bar.
    popovers: Vec<gtk::Popover>,
}

/// Map a [`RepeatMode`] to its toggle (active, icon-name) indicator pair.
#[must_use]
fn repeat_indicator(mode: RepeatMode) -> (bool, &'static str, String) {
    match mode {
        RepeatMode::None => (false, "media-playlist-repeat-symbolic", i18n("Repeat")),
        RepeatMode::All => (true, "media-playlist-repeat-symbolic", i18n("Repeat All")),
        RepeatMode::One => (
            true,
            "media-playlist-repeat-song-symbolic",
            i18n("Repeat One"),
        ),
    }
}

impl Component for AudioPlaybackBar {
    type Init = AudioPlaybackBarInit;
    type Input = AudioPlaybackBarInput;
    type Output = AudioPlaybackBarOutput;
    type CommandOutput = ();
    type Root = gtk::Box;
    type Widgets = ();

    fn init_root() -> Self::Root {
        gtk::Box::new(gtk::Orientation::Vertical, 0)
    }

    fn init(
        init: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let AudioPlaybackBarInit {
            spec,
            max_volume,
            initial_volume,
            initial_voice_pct,
            trim_content,
            voice_settings,
        } = init;

        let transport = BigAudioTransport::new(spec);
        let trim_controls_revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideUp)
            .reveal_child(false)
            .build();
        if let Some(trim_content) = trim_content {
            trim_controls_revealer.set_child(Some(&trim_content));
        }
        root.append(&trim_controls_revealer);
        root.append(transport.root());

        let updating = Rc::new(Cell::new(false));
        let cut_segments = Rc::new(RefCell::new(Vec::new()));
        let pending_mark = Rc::new(RefCell::new(None));
        let seek_fraction = Rc::new(Cell::new(0.0));
        let duration_secs = Rc::new(Cell::new(0.0));
        let shown_duration = Rc::new(Cell::new(0.0));
        wire_seek_hover_time(transport.seek_bar(), &shown_duration);
        install_cut_timeline_draw(
            transport.cut_timeline().upcast_ref(),
            &cut_segments,
            &pending_mark,
            &seek_fraction,
            &duration_secs,
        );
        let seek_sender = sender.clone();
        let segment_sender = sender.clone();
        wire_cut_timeline_interaction(
            transport.cut_timeline(),
            &cut_segments,
            &duration_secs,
            move |fraction| {
                let _ = seek_sender.output(AudioPlaybackBarOutput::SeekChanged(fraction * 100.0));
            },
            move |adjustment| {
                let _ = segment_sender.output(AudioPlaybackBarOutput::SegmentEdgeAdjusted {
                    id: adjustment.id,
                    start: adjustment.start,
                    end: adjustment.end,
                });
            },
        );

        wire_transport_signals(&transport, &sender, &updating);
        let HoverPopovers {
            volume_scale,
            mute_button,
            pc_volume_scale,
            pc_mute_button,
            speed_scale,
            popovers,
        } = build_hover_popovers(
            &transport,
            max_volume,
            initial_volume,
            initial_voice_pct,
            &voice_settings,
            &sender,
            &updating,
        );

        ComponentParts {
            model: Self {
                transport,
                trim_controls_revealer,
                cut_segments,
                pending_mark,
                seek_fraction,
                duration_secs,
                shown_duration,
                volume_scale,
                mute_button,
                pc_volume_scale,
                pc_mute_button,
                speed_scale,
                updating,
                popovers,
            },
            widgets: (),
        }
    }

    fn update(&mut self, message: Self::Input, _sender: ComponentSender<Self>, _root: &Self::Root) {
        let t = &self.transport;
        match message {
            AudioPlaybackBarInput::SetControlsSensitive(on) => {
                t.play_button().set_sensitive(on);
                t.previous_button().set_sensitive(on);
                t.next_button().set_sensitive(on);
                t.shuffle_button().set_sensitive(on);
                t.repeat_button().set_sensitive(on);
                t.trim_export_button().set_sensitive(on);
                t.seek_bar().set_sensitive(on);
                t.cut_timeline().set_sensitive(on);
            }
            AudioPlaybackBarInput::SetPaused(paused) => t.set_paused(paused),
            AudioPlaybackBarInput::SetPosition(text) => t.position_label().set_text(Some(&text)),
            AudioPlaybackBarInput::SetDuration(secs) => {
                self.shown_duration.set(secs);
                let text = big_media_components::time::playback_time(secs);
                let chars =
                    big_media_components::playback::audio_transport::time_label_chars(&text);
                t.position_label().set_min_chars(chars);
                t.position_label().set_nat_chars(chars);
                t.duration_label().set_width_chars(chars.cast_signed());
                t.duration_label().set_label(&text);
            }
            AudioPlaybackBarInput::SetSeekValue(value) => {
                let value = value.clamp(0.0, 100.0);
                self.seek_fraction.set(value / 100.0);
                // Each move repaints the window. Position arrives ten times a
                // second, while a long track moves the knob a pixel every few
                // seconds, and GTK places the knob on whole pixels: a smaller
                // step repaints an identical frame.
                let bar = t.seek_bar();
                let width = f64::from(bar.width().max(t.cut_timeline().width()));
                // Unallocated (hidden) bars draw nothing: keep them current.
                if width > 0.0 && ((value - bar.value()) / 100.0 * width).abs() < 1.0 {
                    return;
                }
                self.with_guard(|| bar.set_value(value));
                let duration = self.duration_secs.get();
                t.cut_timeline()
                    .set_position(value / 100.0 * duration, duration);
                t.cut_timeline().queue_draw();
            }
            AudioPlaybackBarInput::SetDurationSecs(secs) => {
                let duration = secs.max(0.0);
                self.duration_secs.set(duration);
                t.cut_timeline()
                    .set_position(self.seek_fraction.get() * duration, duration);
                t.cut_timeline().queue_draw();
            }
            AudioPlaybackBarInput::SetCutSegments(segments) => {
                self.cut_segments.replace(segments);
                t.cut_timeline().queue_draw();
            }
            AudioPlaybackBarInput::SetPendingMark(mark) => {
                self.pending_mark.replace(mark);
                t.cut_timeline().queue_draw();
            }
            AudioPlaybackBarInput::SetEditMode(on) => {
                t.set_cut_timeline_visible(on);
                self.trim_controls_revealer.set_reveal_child(on);
            }
            AudioPlaybackBarInput::SetLive(live) => t.set_live(live),
            AudioPlaybackBarInput::SetShuffleActive(active) => {
                self.with_guard(|| t.shuffle_button().set_active(active));
            }
            AudioPlaybackBarInput::SetRepeat(mode) => {
                let (active, icon, name) = repeat_indicator(mode);
                self.with_guard(|| {
                    t.repeat_button().set_active(active);
                    t.set_repeat_mode(icon, &name);
                });
            }
            AudioPlaybackBarInput::SetStatus(text) => t.status_label().set_label(&text),
            AudioPlaybackBarInput::SetVolumeIndicator { volume, muted } => {
                t.volume_label().set_label(&volume_readout(volume, muted));
                t.volume_button()
                    .set_icon_name(volume_icon_name(volume, muted));
                name_mute_button(&self.mute_button, muted);
            }
            AudioPlaybackBarInput::SetVolumeValue(value) => {
                let scale = self.volume_scale.clone();
                self.with_guard(|| scale.set_value(value));
            }
            AudioPlaybackBarInput::SetSpeed(speed) => self.speed_scale.set_value(speed),
            AudioPlaybackBarInput::SetMaxVolume(maximum) => {
                for scale in [&self.volume_scale, &self.pc_volume_scale] {
                    set_volume_maximum(scale, maximum);
                    if scale.value() > maximum {
                        scale.set_value(maximum);
                    }
                }
            }
            AudioPlaybackBarInput::SetVolumeOfTv(tv) => {
                use big_media_components::text::text;
                let label = if tv {
                    text("TV Volume")
                } else {
                    text("Volume")
                };
                // The volume popover's heading is its content's first child.
                if let Some(title) = self
                    .popovers
                    .first()
                    .and_then(gtk::Popover::child)
                    .and_then(|content| content.first_child())
                    .and_downcast::<gtk::Label>()
                {
                    title.set_label(&label);
                }
                self.volume_scale
                    .update_property(&[gtk::accessible::Property::Label(&label)]);
            }
            AudioPlaybackBarInput::ShowPcVolume(pc) => {
                if let Some((volume, muted)) = pc {
                    let scale = self.pc_volume_scale.clone();
                    self.with_guard(|| scale.set_value(volume));
                    t.pc_volume_label()
                        .set_label(&volume_readout(volume, muted));
                    t.pc_volume_button()
                        .set_icon_name(volume_icon_name(volume, muted));
                    name_mute_button(&self.pc_mute_button, muted);
                }
                t.set_pc_volume_visible(pc.is_some());
            }
            AudioPlaybackBarInput::SetLyricsActive(active) => {
                self.with_guard(|| t.lyrics_button().set_active(active));
            }
            AudioPlaybackBarInput::SetBlurArt(texture) => {
                t.blur_bg().set_paintable(texture.as_ref());
                t.blur_bg().set_visible(texture.is_some());
            }
        }
    }
}

impl AudioPlaybackBar {
    /// Run `f` with the re-entrancy guard set so toggle/slider handlers do not
    /// echo a programmatic update back out as a user intent.
    fn with_guard(&self, f: impl FnOnce()) {
        self.updating.set(true);
        f();
        self.updating.set(false);
    }
}

/// Wire the transport buttons and seek slider to output intents.
fn wire_transport_signals(
    transport: &BigAudioTransport,
    sender: &ComponentSender<AudioPlaybackBar>,
    updating: &Rc<Cell<bool>>,
) {
    let s = sender.clone();
    transport.play_button().connect_clicked(move |button| {
        big_media_components::player_chrome::pulse_play_button(button);
        let _ = s.output(AudioPlaybackBarOutput::TogglePlay);
    });

    let s = sender.clone();
    transport.previous_button().connect_clicked(move |_| {
        let _ = s.output(AudioPlaybackBarOutput::Previous);
    });

    let s = sender.clone();
    transport.next_button().connect_clicked(move |_| {
        let _ = s.output(AudioPlaybackBarOutput::Next);
    });

    let s = sender.clone();
    let guard = updating.clone();
    transport
        .seek_bar()
        .connect_change_value(move |_scale, _scroll, value| {
            if guard.get() {
                return gtk::glib::Propagation::Proceed;
            }
            let _ = s.output(AudioPlaybackBarOutput::SeekChanged(value));
            gtk::glib::Propagation::Proceed
        });

    let s = sender.clone();
    let guard = updating.clone();
    transport.shuffle_button().connect_toggled(move |button| {
        if guard.get() {
            return;
        }
        let _ = s.output(AudioPlaybackBarOutput::ToggleShuffle(button.is_active()));
    });

    let s = sender.clone();
    let guard = updating.clone();
    transport.repeat_button().connect_toggled(move |_| {
        if guard.get() {
            return;
        }
        let _ = s.output(AudioPlaybackBarOutput::CycleRepeat);
    });

    let s = sender.clone();
    let guard = updating.clone();
    transport.lyrics_button().connect_toggled(move |button| {
        if guard.get() {
            return;
        }
        let _ = s.output(AudioPlaybackBarOutput::ToggleLyrics(button.is_active()));
    });

    let s = sender.clone();
    transport.trim_export_button().connect_clicked(move |_| {
        let _ = s.output(AudioPlaybackBarOutput::ShowTrimExport);
    });
}

/// Show above the seek bar, following the pointer, the time a click there
/// plays from.
fn wire_seek_hover_time(seek_bar: &gtk::Scale, duration: &Rc<Cell<f64>>) {
    let time = gtk::Label::builder().css_classes(["numeric"]).build();
    let popover = gtk::Popover::builder()
        .autohide(false)
        .can_focus(false)
        .position(gtk::PositionType::Top)
        .child(&time)
        .build();
    popover.set_parent(seek_bar);
    big_relm4_components::feedback::popover_lifecycle::unparent_popover_on_parent_teardown(
        seek_bar.upcast_ref(),
        &popover,
    );
    let motion = gtk::EventControllerMotion::new();
    let follow = {
        // Weak: the controller lives on the scale.
        let seek_bar = seek_bar.downgrade();
        let (popover, duration) = (popover.clone(), Rc::clone(duration));
        move |x: f64| {
            let Some(seek_bar) = seek_bar.upgrade() else {
                return;
            };
            let duration = duration.get();
            let Some(fraction) = click_fraction(&seek_bar, x).filter(|_| duration > 0.0) else {
                popover.popdown();
                return;
            };
            time.set_label(&big_media_components::time::playback_time(
                fraction * duration,
            ));
            popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, 0, 1, 1)));
            popover.popup();
        }
    };
    let enter = follow.clone();
    motion.connect_enter(move |_, x, _| enter(x));
    motion.connect_motion(move |_, x, _| follow(x));
    motion.connect_leave(move |_| popover.popdown());
    seek_bar.add_controller(motion);
}

/// Where along its range, from 0 to 1, a primary click at `x` (in `scale`'s
/// coordinates) puts `scale`: a GtkScale's slider has a fixed size, so GtkRange
/// maps the pointer's place in the trough straight onto the range, after
/// dropping the fraction of a pixel from `x`.
fn click_fraction(scale: &gtk::Scale, x: f64) -> Option<f64> {
    let mut child = scale.first_child();
    let trough = loop {
        let widget = child?;
        if widget.css_name() == "trough" {
            break widget;
        }
        child = widget.next_sibling();
    };
    let width = f64::from(trough.width());
    if width <= 0.0 {
        return None;
    }
    let at = scale.compute_point(&trough, &gtk::graphene::Point::new(x.trunc() as f32, 0.0))?;
    let fraction = (f64::from(at.x()) / width).clamp(0.0, 1.0);
    let rtl = scale.direction() == gtk::TextDirection::Rtl;
    Some(if scale.is_inverted() == (scale.is_flippable() && rtl) {
        fraction
    } else {
        1.0 - fraction
    })
}

/// What the bar updates in its hover popovers, and the popovers to keep
/// alive, the volume's first.
struct HoverPopovers {
    volume_scale: gtk::Scale,
    mute_button: gtk::Button,
    pc_volume_scale: gtk::Scale,
    pc_mute_button: gtk::Button,
    speed_scale: gtk::Scale,
    popovers: Vec<gtk::Popover>,
}

/// Build the volume/PC volume/speed/voice hover popovers and the exclusive
/// hover group.
fn build_hover_popovers(
    transport: &BigAudioTransport,
    max_volume: f64,
    initial_volume: f64,
    initial_voice_pct: f64,
    voice_settings: &gtk::Widget,
    sender: &ComponentSender<AudioPlaybackBar>,
    updating: &Rc<Cell<bool>>,
) -> HoverPopovers {
    let (vol_popover, volume_scale, mute_button) = build_volume_popover(
        transport.volume_hover_box(),
        big_media_components::text::text("Volume"),
        big_media_components::text::text("Volume level"),
        max_volume,
        initial_volume,
    );
    let s = sender.clone();
    let guard = updating.clone();
    volume_scale.connect_value_changed(move |scale| {
        // Skip when the value was set programmatically to mirror the system mixer
        // (`SetVolumeValue` under `with_guard`); otherwise it echoes back out as a
        // user intent and fights the external change.
        if guard.get() {
            return;
        }
        let _ = s.output(AudioPlaybackBarOutput::VolumeChanged(scale.value()));
    });
    for button in [transport.volume_button(), &mute_button] {
        let s = sender.clone();
        button.connect_clicked(move |_| {
            let _ = s.output(AudioPlaybackBarOutput::VolumeMuteToggled);
        });
    }

    let pc_volume_title = big_media_components::text::text("PC Volume");
    let (pc_volume_popover, pc_volume_scale, pc_mute_button) = build_volume_popover(
        transport.pc_volume_hover_box(),
        pc_volume_title.clone(),
        pc_volume_title,
        max_volume,
        initial_volume,
    );
    let s = sender.clone();
    let guard = updating.clone();
    pc_volume_scale.connect_value_changed(move |scale| {
        if guard.get() {
            return;
        }
        let _ = s.output(AudioPlaybackBarOutput::PcVolumeChanged(scale.value()));
    });
    for button in [transport.pc_volume_button(), &pc_mute_button] {
        let s = sender.clone();
        button.connect_clicked(move |_| {
            let _ = s.output(AudioPlaybackBarOutput::PcVolumeMuteToggled);
        });
    }

    let s = sender.clone();
    let (spd_popover, speed_scale) = build_speed_popover(
        transport.speed_hover_box(),
        transport.speed_button(),
        transport.speed_label(),
        move |speed| {
            let _ = s.output(AudioPlaybackBarOutput::SpeedChanged(speed));
        },
    );

    let s_value = sender.clone();
    let voice_popover = build_voice_popover(
        transport.voice_hover_box(),
        transport.voice_button(),
        initial_voice_pct,
        move |pct| {
            let _ = s_value.output(AudioPlaybackBarOutput::VoiceChanged(pct));
        },
        voice_settings,
    );

    let popovers = setup_exclusive_hover_popover_group([
        (transport.volume_hover_box(), &vol_popover),
        (transport.speed_hover_box(), &spd_popover),
        (transport.voice_hover_box(), &voice_popover),
        (transport.pc_volume_hover_box(), &pc_volume_popover),
    ]);

    HoverPopovers {
        volume_scale,
        mute_button,
        pc_volume_scale,
        pc_mute_button,
        speed_scale,
        popovers,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use big_media_components::playback::audio_transport::BigAudioTransportLabels;
    use relm4::ComponentController;

    #[test]
    fn repeat_mode_maps_to_indicator() {
        assert_eq!(
            repeat_indicator(RepeatMode::None),
            (false, "media-playlist-repeat-symbolic", "Repeat".into())
        );
        assert_eq!(
            repeat_indicator(RepeatMode::All),
            (true, "media-playlist-repeat-symbolic", "Repeat All".into())
        );
        assert_eq!(
            repeat_indicator(RepeatMode::One),
            (
                true,
                "media-playlist-repeat-song-symbolic",
                "Repeat One".into()
            )
        );
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn volume_popovers_mute_in_words() {
        gtk::init().unwrap();
        adw::init().unwrap();
        let name = String::from;
        let labels = BigAudioTransportLabels {
            seek: name("Seek"),
            cut_timeline: name("Cut timeline"),
            play: name("Play"),
            pause: name("Pause"),
            previous: name("Previous"),
            next: name("Next"),
            shuffle: name("Shuffle"),
            repeat: name("Repeat"),
            volume: name("Volume"),
            pc_volume: name("PC Volume"),
            tv_mark: name("TV"),
            pc_mark: name("PC"),
            speed: name("Speed"),
            voice: name("Reduce Background Noise"),
            voice_word: name("Voice"),
            trim_export: name("Trim & Export"),
            lyrics: name("Lyrics"),
            status: name("Status"),
            album_art: name("Album art"),
        };
        let toggled = Rc::new(RefCell::new(Vec::new()));
        let heard = toggled.clone();
        let bar = AudioPlaybackBar::builder()
            .launch(AudioPlaybackBarInit {
                spec: BigAudioTransportSpec::new(labels),
                max_volume: 100.0,
                initial_volume: 50.0,
                initial_voice_pct: 0.0,
                trim_content: None,
                voice_settings: gtk::Box::new(gtk::Orientation::Vertical, 0).upcast(),
            })
            .connect_receiver(move |_, output| match output {
                AudioPlaybackBarOutput::VolumeMuteToggled => heard.borrow_mut().push("volume"),
                AudioPlaybackBarOutput::PcVolumeMuteToggled => heard.borrow_mut().push("pc"),
                _ => {}
            });
        let settle = || {
            let context = gtk::glib::MainContext::default();
            while context.pending() {
                context.iteration(false);
            }
        };
        // The bar keeps the volume's popover first and the PC's last.
        let mute_of = |index: usize| {
            bar.model().popovers[index]
                .child()
                .and_then(|content| content.last_child())
                .and_downcast::<gtk::Button>()
                .expect("a button under the slider")
        };
        let (mute, pc_mute) = (mute_of(0), mute_of(3));
        assert_eq!(mute.label().as_deref(), Some("Mute"));
        mute.emit_clicked();
        pc_mute.emit_clicked();
        settle();
        assert_eq!(*toggled.borrow(), ["volume", "pc"]);

        bar.emit(AudioPlaybackBarInput::ShowPcVolume(Some((50.0, true))));
        settle();
        assert_eq!(pc_mute.label().as_deref(), Some("Unmute"));
        assert_eq!(mute.label().as_deref(), Some("Mute"));
    }
}
