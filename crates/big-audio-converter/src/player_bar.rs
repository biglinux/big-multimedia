//! The panel under the queue: the waveform, the seek bar and the controls.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use big_audio_effects::noise_reduction::{NoiseModel, any_model_available};
use big_gtk_kit::tooltip::{icon_button, name_control};
use big_media_components::player_chrome::{
    build_speed_popover, build_voice_popover, percent_text, scroll_moves,
    setup_exclusive_hover_popover_group,
};
use big_media_components::seek_bar::{show_time_under_pointer, tell_time};
use big_media_components::text::decimal_text;
use big_media_data::i18n::i18n;
use big_media_runtime::audio_effects::{mute_without_voice, noise_model_choice};
use big_media_widgets::input::preference_cards::BigSpinRange;
use big_media_widgets::input::spin_button::accessible_spin_button;
use big_media_widgets::time::playback_time;
use big_media_widgets::time::view::{MOST_ZOOM, place_of_zoom, zoom_at};
use big_relm4_components::input::scale_popover::{
    BigVerticalScalePopoverSpec, vertical_scale_popover,
};
use gtk::glib;

use crate::choices::Choices;
use crate::waveform::{Asked, Waveform};

/// The least height of the waveform, in pixels.
pub const LEAST_WAVEFORM: i32 = 80;
/// Volumes in percent a drag settles on.
const VOLUME_MARKS: [f64; 5] = [50.0, 100.0, 200.0, 300.0, 500.0];
/// How near, of the 100 steps of the slider.
const MARK_REACH: f64 = 2.5;
const SLIDER_HEIGHT: i32 = 180;

/// What a person does on the panel.
#[derive(Debug, Clone, PartialEq)]
pub enum BarEvent {
    /// Play, or pause.
    PlayPause,
    /// Hear the file before.
    Previous,
    /// Hear the file after.
    Next,
    /// Hear only what the marked parts leave.
    PartsOnly(bool),
    /// Hear the source without the changes.
    Original(bool),
    /// The numbers of the marked parts.
    EditParts,
    /// The equalizer.
    Equalizer,
    /// 1 leaves it as it is.
    Volume(f64),
    /// 1 is the speed of the source.
    Speed(f64),
    /// From 0 to 1.
    NoiseStrength(f64),
    /// The model that cleans the voice.
    Noise(NoiseModel),
    /// From 1 to 5, 0 for off.
    VoiceOnly(u8),
    /// On the waveform or the seek bar.
    Waveform(Asked),
}

/// The panel and what changes in it.
pub struct PlayerPanel {
    /// All of it.
    pub widget: gtk::Box,
    /// The levels and the marked parts.
    pub waveform: Waveform,
    /// The waveform with its frame, as high as the person made it.
    pub waveform_frame: gtk::Overlay,
    /// The controls, in one line or two.
    pub layout: adw::MultiLayoutView,
    /// Set while the controls show what is chosen, which is no choice.
    is_showing: Rc<Cell<bool>>,
    seek_bar: gtk::Scale,
    seconds: Rc<Cell<f64>>,
    elapsed: gtk::Label,
    total: gtk::Label,
    play: gtk::Button,
    /// Previous and next.
    neighbors: [gtk::Button; 2],
    parts_only: gtk::ToggleButton,
    compared: adw::ToggleGroup,
    equalizer: gtk::Button,
    volume: Control,
    speed: Control,
    voice: Control,
    voice_settings: VoiceSettings,
    /// Says that the volume may distort.
    gain_notice: gtk::Label,
    /// The numbers of the parts.
    edit: gtk::Button,
    zoom: Control,
    reset_zoom: gtk::Button,
}

/// A button whose slider opens over it, and its value beside it.
struct Control {
    place: gtk::Box,
    value: gtk::Label,
    slider: gtk::Scale,
}

impl Control {
    /// The value stands out where it changes the sound.
    fn mark(&self, is_applied: bool) {
        if is_applied {
            self.place.add_css_class("applied");
        } else {
            self.place.remove_css_class("applied");
        }
    }
}

/// The volume in whole percents at a place of its slider: finer where people
/// use it most.
fn percent_at(place: f64) -> f64 {
    ((place / 100.0).powi(2) * 1000.0).round()
}

fn place_of_percent(percent: f64) -> f64 {
    (percent / 1000.0).sqrt() * 100.0
}

/// 1×, 1.5×, 32×, for zooms and speeds: a decimal only where it tells zooms apart.
fn times_label(zoom: f64) -> String {
    let decimals = usize::from(zoom < 9.95 && (zoom - zoom.round()).abs() >= 0.05);
    format!("{}×", decimal_text(zoom, decimals))
}

/// A box with an icon button and a value, the anchor of a slider.
fn anchor(icon: &str, name: &str) -> (gtk::Box, gtk::Button, gtk::Label) {
    let place = gtk::Box::builder()
        .spacing(2)
        .valign(gtk::Align::Center)
        .css_classes(["bar-anchor"])
        .build();
    let button = icon_button(icon, name, &["flat", "circular"]);
    // The popover that opens on hover names it; a tooltip would cover it.
    button.set_has_tooltip(false);
    let value = gtk::Label::builder().css_classes(["numeric"]).build();
    place.append(&button);
    place.append(&value);
    (place, button, value)
}

/// A control whose slider goes from 0 to 100, `below` it.
fn control(
    icon: &str,
    name: &str,
    step: f64,
    below: &impl IsA<gtk::Widget>,
) -> (Control, gtk::Popover) {
    let (place, button, value) = anchor(icon, name);
    let spec = BigVerticalScalePopoverSpec::new(name, name)
        .range(0.0, 100.0, step)
        .height_request(SLIDER_HEIGHT);
    let (popover, slider) = vertical_scale_popover(&place, spec);
    if let Some(content) = popover.child().and_downcast::<gtk::Box>() {
        content.append(below);
    }
    button.connect_clicked({
        let popover = popover.downgrade();
        let slider = slider.downgrade();
        move |_| {
            if let (Some(popover), Some(slider)) = (popover.upgrade(), slider.upgrade()) {
                popover.popup();
                slider.grab_focus();
            }
        }
    });
    scroll_moves(&place, &slider, 2.0);
    let control = Control {
        place,
        value,
        slider,
    };
    (control, popover)
}

/// Tells the window what a person does.
type Tell = Rc<dyn Fn(BarEvent)>;

/// `tell`, silent while the controls show what is chosen.
fn chosen(tell: &Tell, is_showing: &Rc<Cell<bool>>) -> Tell {
    let (tell, is_showing) = (Rc::clone(tell), Rc::clone(is_showing));
    Rc::new(move |event| {
        if !is_showing.get() {
            tell(event);
        }
    })
}

fn volume_control(tell: &Tell) -> (Control, gtk::Popover, gtk::Label) {
    let range = BigSpinRange::new(0.0, 1000.0, 1.0, 10.0);
    let spin = accessible_spin_button(&i18n("Volume in percent"), range, 100.0, 0, 4);
    let notice = gtk::Label::builder()
        .label(i18n(
            "Above 100% the sound can distort. Standard Volume avoids it.",
        ))
        .wrap(true)
        .max_width_chars(16)
        .justify(gtk::Justification::Center)
        .visible(false)
        .css_classes(["caption", "warning"])
        .build();
    let below = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .build();
    below.append(&spin);
    below.append(&notice);
    let name = i18n("Volume");
    let (volume, popover) = control("audio-volume-medium-symbolic", &name, 1.0, &below);
    let slider = &volume.slider;
    for mark in VOLUME_MARKS {
        slider.add_mark(place_of_percent(mark), gtk::PositionType::Right, None);
    }
    // Only a drag settles on a mark: keys and the wheel step past it.
    slider.connect_change_value(|slider, scroll, place| {
        let near = VOLUME_MARKS
            .map(place_of_percent)
            .into_iter()
            .find(|mark| (mark - place).abs() <= MARK_REACH);
        match near {
            Some(mark) if scroll == gtk::ScrollType::Jump => {
                slider.set_value(mark);
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        }
    });
    let exact = spin.adjustment();
    slider.connect_value_changed({
        let exact = exact.clone();
        move |slider| exact.set_value(percent_at(slider.value()))
    });
    exact.connect_value_changed({
        let slider = slider.downgrade();
        let value = volume.value.downgrade();
        let tell = Rc::clone(tell);
        move |exact| {
            let percent = exact.value().round();
            if let (Some(slider), Some(value)) = (slider.upgrade(), value.upgrade()) {
                show_percent(&slider, percent);
                tell_percent(&slider, &value, percent);
            }
            tell(BarEvent::Volume(percent / 100.0));
        }
    });
    show_percent(slider, 100.0);
    tell_percent(slider, &volume.value, 100.0);
    (volume, popover, notice)
}

/// Say `percent` beside `slider`, and as its value: its places are finer
/// where people use it most, and mean nothing read out.
fn tell_percent(slider: &gtk::Scale, value: &gtk::Label, percent: f64) {
    let text = percent_text(percent);
    slider.update_property(&[gtk::accessible::Property::ValueText(&text)]);
    value.set_label(&text);
}

/// Move `slider` unless it stands for `percent` where it is.
fn show_percent(slider: &gtk::Scale, percent: f64) {
    if percent_at(slider.value()) != percent {
        slider.set_value(place_of_percent(percent));
    }
}

fn speed_control(tell: &Tell) -> (Control, gtk::Popover) {
    let (place, button, value) = anchor("power-profile-performance-symbolic", &i18n("Speed"));
    let tell = Rc::clone(tell);
    let (popover, slider) = build_speed_popover(&place, &button, &value, move |speed| {
        // Steps add up to hundredths that are not exact.
        tell(BarEvent::Speed((speed * 100.0).round() / 100.0));
    });
    value.set_label(&times_label(1.0));
    // A file may be made slower and faster than a person listens.
    slider.set_range(0.1, 5.0);
    let range = BigSpinRange::new(0.1, 5.0, 0.05, 0.5);
    let spin = accessible_spin_button(&i18n("Speed"), range, 1.0, 2, 4);
    spin.set_adjustment(&slider.adjustment());
    if let Some(content) = popover.child().and_downcast::<gtk::Box>() {
        content.append(&spin);
    }
    let speed = Control {
        place,
        value,
        slider,
    };
    (speed, popover)
}

/// What the noise reduction does besides its strength.
#[derive(Clone)]
struct VoiceSettings {
    place: gtk::Box,
    /// What the controls stand at.
    shown: Rc<Cell<(NoiseModel, u8)>>,
    tell: Tell,
}

impl VoiceSettings {
    fn new(choices: &Choices, tell: &Tell) -> Self {
        let settings = Self {
            place: gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(10)
                .width_request(300)
                .valign(gtk::Align::Center)
                .margin_top(10)
                .margin_bottom(10)
                .build(),
            shown: Rc::new(Cell::new((choices.noise_model, choices.voice_only))),
            tell: Rc::clone(tell),
        };
        settings.fill();
        settings
    }

    fn show(&self, choices: &Choices) {
        let wanted = (choices.noise_model, choices.voice_only);
        if self.shown.replace(wanted) != wanted {
            self.fill();
        }
    }

    fn fill(&self) {
        while let Some(old) = self.place.first_child() {
            self.place.remove(&old);
        }
        let (model, level) = self.shown.get();
        self.place.append(&noise_model_choice(model, {
            let (shown, tell) = (Rc::clone(&self.shown), Rc::clone(&self.tell));
            move |model| {
                shown.set((model, shown.get().1));
                tell(BarEvent::Noise(model));
            }
        }));
        self.place.append(&mute_without_voice(level, {
            let (shown, tell) = (Rc::clone(&self.shown), Rc::clone(&self.tell));
            move |level| {
                shown.set((shown.get().0, level));
                tell(BarEvent::VoiceOnly(level));
            }
        }));
    }
}

fn voice_control(choices: &Choices, tell: &Tell) -> (Control, gtk::Popover, VoiceSettings) {
    let name = i18n("Reduce Background Noise");
    let (place, button, value) = anchor("audio-input-microphone-symbolic", &name);
    let settings = VoiceSettings::new(choices, tell);
    let strength = choices.noise_strength * 100.0;
    value.set_label(&percent_text(strength));
    let changed = {
        let tell = Rc::clone(tell);
        let value = value.downgrade();
        move |percent: f64| {
            if let Some(value) = value.upgrade() {
                value.set_label(&percent_text(percent));
            }
            tell(BarEvent::NoiseStrength(percent / 100.0));
        }
    };
    let (popover, slider) =
        build_voice_popover(&place, &button, strength, changed, &settings.place);
    slider.set_sensitive(any_model_available());
    let voice = Control {
        place,
        value,
        slider,
    };
    (voice, popover, settings)
}

fn play_help() -> String {
    i18n("Play or pause. Keyboard shortcut: Ctrl+Space.")
}

/// The controls in one line, and in two where they do not fit.
fn lay_out(adjust: &gtk::Box, transport: &gtk::Box, tools: &gtk::Box) -> adw::MultiLayoutView {
    let view = adw::MultiLayoutView::new();
    view.set_child("adjust", adjust);
    view.set_child("transport", transport);
    view.set_child("tools", tools);
    let slot = |id: &str| adw::LayoutSlot::new(id);
    let wide = gtk::CenterBox::builder()
        .start_widget(&slot("adjust"))
        .center_widget(&slot("transport"))
        .end_widget(&slot("tools"))
        .build();
    let narrow = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .build();
    let first = gtk::CenterBox::builder()
        .center_widget(&slot("transport"))
        .build();
    narrow.append(&first);
    let rest = adw::WrapBox::builder()
        .child_spacing(6)
        .line_spacing(6)
        .align(0.5)
        .build();
    rest.append(&slot("adjust"));
    rest.append(&slot("tools"));
    narrow.append(&rest);
    for (name, content) in [
        ("wide", wide.upcast_ref::<gtk::Widget>()),
        ("narrow", narrow.upcast_ref()),
    ] {
        content.add_css_class("playback-controls");
        let layout = adw::Layout::new(content);
        layout.set_name(Some(name));
        view.add_layout(layout);
    }
    view
}

impl PlayerPanel {
    /// The panel with what was chosen before; `tell` hears of what a person
    /// does.
    pub fn new(choices: &Choices, tell: impl Fn(BarEvent) + 'static) -> Self {
        let tell: Tell = Rc::new(tell);
        let is_showing = Rc::new(Cell::new(false));
        let choose = chosen(&tell, &is_showing);
        let does = |event: BarEvent| {
            let tell = Rc::clone(&tell);
            move |_: &gtk::Button| tell(event.clone())
        };

        let (waveform, waveform_frame) = Waveform::new({
            let tell = Rc::clone(&tell);
            move |asked| tell(BarEvent::Waveform(asked))
        });
        waveform_frame.set_vexpand(true);
        waveform_frame.set_size_request(-1, LEAST_WAVEFORM);

        let seconds = Rc::new(Cell::new(0.0));
        let seek_bar = big_gtk_kit::slider::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 1.0);
        seek_bar.set_draw_value(false);
        seek_bar.update_property(&[gtk::accessible::Property::Label(&i18n("Playback position"))]);
        show_time_under_pointer(&seek_bar, &seconds);
        tell_time(&seek_bar, &seconds);
        seek_bar.connect_value_changed({
            let choose = Rc::clone(&choose);
            move |bar| choose(BarEvent::Waveform(Asked::Seek(bar.value())))
        });
        let time = || {
            gtk::Label::builder()
                .label("0:00")
                .css_classes(["numeric", "caption"])
                .build()
        };
        let (elapsed, total) = (time(), time());
        let times = gtk::CenterBox::builder()
            .start_widget(&elapsed)
            .end_widget(&total)
            .css_classes(["playback-times"])
            .build();

        let (volume, volume_popover, gain_notice) = volume_control(&choose);
        let (speed, speed_popover) = speed_control(&choose);
        let (voice, voice_popover, voice_settings) = voice_control(choices, &choose);
        let reset_zoom = gtk::Button::builder()
            .label(i18n("Reset Zoom"))
            .css_classes(["flat"])
            .sensitive(false)
            .build();
        let (zoom, zoom_popover) =
            control("system-search-symbolic", &i18n("Zoom"), 0.5, &reset_zoom);
        zoom.slider.connect_value_changed({
            let waveform = waveform.downgrade();
            let is_showing = Rc::clone(&is_showing);
            move |slider| {
                if let Some(waveform) = waveform.upgrade().filter(|_| !is_showing.get()) {
                    waveform.zoom_to(zoom_at(slider.value(), MOST_ZOOM));
                }
            }
        });
        reset_zoom.connect_clicked({
            let waveform = waveform.downgrade();
            move |_| {
                if let Some(waveform) = waveform.upgrade() {
                    waveform.zoom_to(1.0);
                }
            }
        });
        zoom.value.set_label(&times_label(1.0));
        setup_exclusive_hover_popover_group([
            (&volume.place, &volume_popover),
            (&speed.place, &speed_popover),
            (&voice.place, &voice_popover),
            (&zoom.place, &zoom_popover),
        ]);

        let parts_only = gtk::ToggleButton::builder()
            .child(
                &adw::ButtonContent::builder()
                    .icon_name("selection-mode-symbolic")
                    .label(i18n("Selection Only"))
                    .build(),
            )
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        parts_only.update_property(&[gtk::accessible::Property::Label(&i18n("Selection Only"))]);
        parts_only.set_tooltip_text(Some(&i18n("Preview only the marked segments.")));
        parts_only.connect_toggled({
            let choose = Rc::clone(&choose);
            move |button| choose(BarEvent::PartsOnly(button.is_active()))
        });
        let edit = gtk::Button::builder()
            .label(i18n("Edit Segments"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        edit.set_tooltip_text(Some(&i18n(
            "Set the exact times of each segment. Keyboard shortcut: Ctrl+E.",
        )));
        edit.connect_clicked(does(BarEvent::EditParts));
        let compared = adw::ToggleGroup::builder()
            .valign(gtk::Align::Center)
            .visible(false)
            .css_classes(["round"])
            .build();
        for (name, label) in [
            ("adjusted", i18n("Adjusted")),
            ("original", i18n("Original")),
        ] {
            compared.add(adw::Toggle::builder().name(name).label(label).build());
        }
        compared.update_property(&[gtk::accessible::Property::Label(&i18n(
            "Listen with or without adjustments",
        ))]);
        compared.connect_active_name_notify({
            let choose = Rc::clone(&choose);
            move |group| {
                let is_original = group.active_name().as_deref() == Some("original");
                choose(BarEvent::Original(is_original));
            }
        });
        let equalizer = icon_button(
            "big-audio-converter-equalizer-symbolic",
            &i18n("Equalizer"),
            &["flat", "bar-anchor"],
        );
        equalizer.set_valign(gtk::Align::Center);
        equalizer.connect_clicked(does(BarEvent::Equalizer));

        let row = |spacing| {
            gtk::Box::builder()
                .spacing(spacing)
                .valign(gtk::Align::Center)
                .build()
        };
        let adjust = row(6);
        for place in [&volume.place, &speed.place, &voice.place] {
            adjust.append(place);
        }
        adjust.append(&parts_only);
        let tools = row(6);
        tools.append(&edit);
        tools.append(&compared);
        tools.append(&zoom.place);
        tools.append(&equalizer);
        let neighbor = |icon: &str, name: String, help: String, event: BarEvent| {
            let button = icon_button(icon, &name, &["flat", "circular"]);
            button.set_tooltip_text(Some(&help));
            button.set_valign(gtk::Align::Center);
            button.connect_clicked(does(event));
            button
        };
        let neighbors = [
            neighbor(
                "media-skip-backward-symbolic",
                i18n("Previous track"),
                i18n("Preview the previous file."),
                BarEvent::Previous,
            ),
            neighbor(
                "media-skip-forward-symbolic",
                i18n("Next track"),
                i18n("Preview the next file."),
                BarEvent::Next,
            ),
        ];
        let play = icon_button(
            "media-playback-start-symbolic",
            &i18n("Play"),
            &["circular", "suggested-action", "play-button"],
        );
        play.set_tooltip_text(Some(&play_help()));
        play.connect_clicked(does(BarEvent::PlayPause));
        let transport = row(8);
        transport.append(&neighbors[0]);
        transport.append(&play);
        transport.append(&neighbors[1]);
        let layout = lay_out(&adjust, &transport, &tools);

        let widget = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .visible(false)
            .css_classes(["playback-panel"])
            .build();
        widget.append(&waveform_frame);
        widget.append(&seek_bar);
        widget.append(&times);
        widget.append(&layout);
        let panel = Self {
            widget,
            waveform,
            waveform_frame,
            layout,
            is_showing,
            seek_bar,
            seconds,
            elapsed,
            total,
            play,
            neighbors,
            parts_only,
            compared,
            equalizer,
            volume,
            speed,
            voice,
            voice_settings,
            gain_notice,
            edit,
            zoom,
            reset_zoom,
        };
        panel.show(choices, false, false);
        panel
    }

    /// Run `show`, which sets controls to what is chosen already.
    fn showing(&self, show: impl FnOnce(&Self)) {
        let before = self.is_showing.replace(true);
        show(self);
        self.is_showing.set(before);
    }

    /// Show `choices`; whether the source has marked parts, and whether it is
    /// compared with.
    pub fn show(&self, choices: &Choices, has_parts: bool, is_original: bool) {
        self.showing(|panel| {
            let percent = (choices.volume * 100.0).round();
            show_percent(&panel.volume.slider, percent);
            panel.speed.slider.set_value(choices.speed);
            panel.voice.slider.set_value(choices.noise_strength * 100.0);
            panel.voice_settings.show(choices);
            panel.parts_only.set_sensitive(has_parts);
            if !has_parts {
                panel.parts_only.set_active(false);
            }
            let compared = if is_original { "original" } else { "adjusted" };
            panel.compared.set_active_name(Some(compared));
        });
        let effects = choices.effects();
        let has_effects = effects != big_media_convert::Effects::NONE;
        self.compared.set_visible(has_effects);
        self.gain_notice
            .set_visible(effects.volume > 1.0 && !effects.standard_volume);
        self.volume.mark(effects.volume != 1.0);
        self.speed.mark(effects.speed != 1.0);
        if effects.equalizer.iter().any(|&gain| gain != 0.0) {
            self.equalizer.add_css_class("applied");
        } else {
            self.equalizer.remove_css_class("applied");
        }
    }

    /// Whether the sound may be changed and marked: not while it is converted.
    pub fn set_editable(&self, is_editable: bool) {
        for place in [&self.volume.place, &self.speed.place, &self.voice.place] {
            place.set_sensitive(is_editable);
        }
        self.equalizer.set_sensitive(is_editable);
        self.edit.set_sensitive(is_editable);
        self.waveform.set_editable(is_editable);
    }

    /// Show whether it plays.
    pub fn set_playing(&self, is_playing: bool) {
        let (icon, name) = if is_playing {
            ("media-playback-pause-symbolic", i18n("Pause"))
        } else {
            ("media-playback-start-symbolic", i18n("Play"))
        };
        if self.play.icon_name().as_deref() != Some(icon) {
            self.play.set_icon_name(icon);
            name_control(&self.play, &name);
            self.play.set_tooltip_text(Some(&play_help()));
        }
    }

    /// Other files wait before or after this one.
    pub fn set_has_neighbors(&self, has_neighbors: bool) {
        for button in &self.neighbors {
            button.set_visible(has_neighbors);
        }
    }

    /// Length of the sound, in seconds.
    pub fn set_seconds(&self, seconds: f64) {
        self.seconds.set(seconds);
        self.total.set_label(&playback_time(seconds));
        self.showing(|panel| {
            panel.seek_bar.set_range(0.0, seconds.max(0.01));
            // What the keys move it by.
            panel.seek_bar.set_increments(1.0, 10.0);
        });
    }

    /// The second being heard.
    pub fn set_position(&self, position: f64, is_playing: bool) {
        self.waveform.set_position(position, is_playing);
        let shown = playback_time(position);
        if self.elapsed.label() != shown {
            self.elapsed.set_label(&shown);
        }
        // Less than a pixel is not worth a frame.
        let pixel = self.seconds.get() / f64::from(self.seek_bar.width().max(1));
        let is_near = (self.seek_bar.value() - position).abs() < pixel;
        if !is_near || !is_playing {
            self.showing(|panel| panel.seek_bar.set_value(position));
        }
    }

    /// The waveform shows this much closer.
    pub fn set_zoom(&self, zoom: f64) {
        self.showing(|panel| panel.zoom.slider.set_value(place_of_zoom(zoom, MOST_ZOOM)));
        self.zoom.value.set_label(&times_label(zoom));
        self.reset_zoom.set_sensitive(zoom > 1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sliders_give_back_what_they_show() {
        for percent in [0.0, 1.0, 50.0, 100.0, 237.0, 1000.0] {
            assert_eq!(percent_at(place_of_percent(percent)), percent);
        }
    }

    #[test]
    fn a_zoom_has_a_decimal_only_while_small() {
        let labels = [1.0, 1.2, 1.44, 9.96, 32.4].map(times_label);
        assert_eq!(labels, ["1×", "1.2×", "1.4×", "10×", "32×"]);
    }
}
