//! What can be changed in the sound of one video of the editor.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::rc::Rc;

use adw::prelude::*;
use big_media_components::player_chrome::{percent_text, volume_readout};
use big_media_components::preference_rows::use_language_decimals;
use big_media_convert::{AudioTrack, Noise};
use big_media_runtime::audio_effects::{
    bands_text, equalizer_preset_matching, equalizer_preset_names, has_noise_reduction_backend,
    noise_model_choice,
};
use big_media_widgets::list::navigation_row::{BigNavigationRow, BigNavigationRowSpec};
use big_relm4_components::input::spin_row;
use big_video_converter::{Edits, sound_names};
use gtk::glib;

use super::Input;
use super::side::{boxed_list, column, heading, undo_from_number};
use crate::video::ui::filters::{align_with_expanders, filter_expander};
use crate::video::ui::media_adjust::level_row::{LevelRow, LevelSpec, level_list};
use big_media_data::i18n::i18n;

/// The middle one of the voice detector's five.
const VOICE_SENSITIVITY: u8 = 3;

/// A change to the sound.
#[derive(Debug, Clone)]
pub(super) enum SoundAct {
    /// 1 is as it was recorded.
    Volume(f64),
    StandardVolume(bool),
    Noise(Option<Noise>),
    /// Lift quiet parts, by 0 to 1.
    Compressor(Option<f64>),
    Equalizer([f64; 10]),
    /// Seconds.
    Delay(f64),
    /// What stays behind of the sounds and subtitles.
    LeaveOut(BTreeSet<u32>),
}

impl SoundAct {
    pub(super) fn apply(self, edits: &mut Edits) {
        match self {
            Self::Volume(volume) => edits.volume = volume,
            Self::StandardVolume(is_standard) => edits.standard_volume = is_standard,
            Self::Noise(noise) => edits.noise = noise,
            Self::Compressor(intensity) => edits.compressor = intensity,
            Self::Equalizer(gains) => edits.equalizer = (gains != [0.0; 10]).then_some(gains),
            Self::LeaveOut(streams) => edits.left_out = streams,
            Self::Delay(seconds) => edits.sound_delay = (seconds * 100.0).round() / 100.0,
        }
    }

    /// Names what moves on with a slider, all of whose way is one step.
    pub(super) fn level(&self, edits: &Edits) -> Option<&'static str> {
        match self {
            Self::Volume(_) => Some("volume"),
            Self::Equalizer(_) => Some("equalizer"),
            Self::Delay(_) => Some("delay"),
            Self::Noise(Some(noise)) => edits.noise.and_then(|before| {
                let is_level = before.strength > 0.0
                    && noise.strength > 0.0
                    && (before.model, before.voice_only) == (noise.model, noise.voice_only);
                is_level.then_some("noise")
            }),
            Self::Compressor(Some(_)) => edits.compressor.map(|_| "compressor"),
            Self::StandardVolume(_)
            | Self::Noise(None)
            | Self::Compressor(None)
            | Self::LeaveOut(_) => None,
        }
    }
}

/// The rows for the sound as `edits` have it, and the one that leads to the
/// equalizer. Of the `tracks` of a clip that `has_others` beside it, one is
/// heard.
pub(super) fn build(
    edits: &Edits,
    tracks: &[AudioTrack],
    has_others: bool,
    input: &relm4::Sender<Input>,
) -> (gtk::Box, adw::ActionRow) {
    let volume = level_list([&volume_row(edits.volume, input)]);
    volume.append(&standard_volume_row(edits.standard_volume, input));
    let (noise, voices) = noise_rows(edits.noise, input);
    let equalizer = BigNavigationRow::new(
        BigNavigationRowSpec::new(i18n("Equalizer")).subtitle(equalizer_text(edits)),
    );
    let equalizer = equalizer.root().clone();
    equalizer.connect_activated({
        let input = input.clone();
        move |_| _ = input.send(Input::ChooseEqualizer)
    });
    let better = boxed_list(&[
        noise.upcast_ref(),
        compressor_row(edits.compressor, input).upcast_ref(),
        voices.upcast_ref(),
        equalizer.upcast_ref(),
    ]);
    let delay = boxed_list(&[delay_row(edits.sound_delay, input).upcast_ref()]);
    let content = column(&[
        volume.upcast_ref(),
        heading(&i18n("Improve the Sound")).upcast_ref(),
        better.upcast_ref(),
        delay.upcast_ref(),
    ]);
    if tracks.len() > 1 {
        let title = if has_others {
            i18n("Track Heard")
        } else {
            i18n("Tracks That Stay")
        };
        content.prepend(&track_list(edits, tracks, has_others, input));
        content.prepend(&heading(&title));
    }
    (content, equalizer)
}

fn send(input: &relm4::Sender<Input>, act: SoundAct) {
    let _ = input.send(Input::Sound(act));
}

/// What stays of `tracks`: one of them where `is_one`, or any.
fn track_list(
    edits: &Edits,
    tracks: &[AudioTrack],
    is_one: bool,
    input: &relm4::Sender<Input>,
) -> gtk::ListBox {
    let list = boxed_list(&[]);
    let streams: Rc<[u32]> = tracks.iter().map(|track| track.stream).collect();
    let heard = streams
        .iter()
        .find(|stream| !edits.left_out.contains(stream));
    let left_out = Rc::new(RefCell::new(edits.left_out.clone()));
    let mut first: Option<gtk::CheckButton> = None;
    for (&stream, (name, detail)) in streams.iter().zip(sound_names(tracks)) {
        let check = gtk::CheckButton::builder()
            .active(if is_one {
                heard == Some(&stream)
            } else {
                !edits.left_out.contains(&stream)
            })
            .valign(gtk::Align::Center)
            .build();
        if is_one {
            check.set_group(first.as_ref());
            first.get_or_insert_with(|| check.clone());
        }
        let row = adw::ActionRow::builder()
            .use_markup(false)
            .title(&name)
            .title_lines(2)
            .subtitle(&detail)
            .activatable_widget(&check)
            .build();
        row.add_prefix(&check);
        let (input, streams, left_out) = (input.clone(), Rc::clone(&streams), Rc::clone(&left_out));
        check.connect_toggled(move |check| {
            let mut left_out = left_out.borrow_mut();
            match (is_one, check.is_active()) {
                // The one chosen in its place tells.
                (true, false) => return,
                (true, true) => left_out.extend(&*streams),
                (false, false) => _ = left_out.insert(stream),
                (false, true) => {}
            }
            if check.is_active() {
                left_out.remove(&stream);
            }
            send(&input, SoundAct::LeaveOut(left_out.clone()));
        });
        list.append(&row);
    }
    list
}

fn volume_row(volume: f64, input: &relm4::Sender<Input>) -> LevelRow {
    let row = LevelRow::new(LevelSpec {
        title: i18n("Volume"),
        subtitle: None,
        range: (0.0, 200.0, 5.0),
        normal: 100.0,
        initial: volume * 100.0,
        value_text: |percent| volume_readout(percent, false),
    });
    let input = input.clone();
    row.adjustment.connect_value_changed(move |percent| {
        send(&input, SoundAct::Volume(percent.value().round() / 100.0));
    });
    row
}

fn standard_volume_row(is_standard: bool, input: &relm4::Sender<Input>) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder()
        .title(i18n("Standard Volume"))
        .subtitle(i18n("The same volume in all videos"))
        .active(is_standard)
        .build();
    let input = input.clone();
    row.connect_active_notify(move |row| send(&input, SoundAct::StandardVolume(row.is_active())));
    row
}

/// A level from 0 to 1, shown in percent, that is not 0.
fn part_row(title: String, level: f64) -> LevelRow {
    LevelRow::new(LevelSpec {
        title,
        subtitle: None,
        range: (5.0, 100.0, 5.0),
        normal: 100.0,
        initial: level * 100.0,
        value_text: percent_text,
    })
}

fn part_of(adjustment: &gtk::Adjustment) -> f64 {
    adjustment.value().round() / 100.0
}

/// The noise and the silence between words go through one filter, with or
/// without the other.
fn noise_rows(
    noise: Option<Noise>,
    input: &relm4::Sender<Input>,
) -> (adw::ExpanderRow, adw::SwitchRow) {
    let strength = noise.map(|noise| noise.strength);
    let strength = strength.filter(|strength| *strength > 0.0);
    let model = noise.map_or_default(|noise| noise.model).or_installed();
    let expander = filter_expander(
        &i18n("Reduce Background Noise"),
        &i18n("Cleans wind, fans and hiss"),
        strength.is_some(),
    );
    let level = part_row(i18n("Strength"), strength.unwrap_or(1.0));
    let voices = adw::SwitchRow::builder()
        .title(i18n("Mute When No One Speaks"))
        .active(noise.is_some_and(|noise| noise.voice_only.is_some()))
        .build();
    align_with_expanders(&voices);

    let chosen = Rc::new(Cell::new(model));
    let tell = {
        let (input, chosen) = (input.clone(), Rc::clone(&chosen));
        glib::clone!(
            #[weak]
            expander,
            #[weak(rename_to = level)]
            level.adjustment,
            #[weak]
            voices,
            move || {
                let is_clean = expander.enables_expansion();
                let voice_only = voices.is_active().then_some(VOICE_SENSITIVITY);
                let noise = Noise {
                    model: chosen.get(),
                    strength: if is_clean { part_of(&level) } else { 0.0 },
                    voice_only,
                };
                let is_wanted = is_clean || voice_only.is_some();
                send(&input, SoundAct::Noise(is_wanted.then_some(noise)));
            }
        )
    };
    expander.connect_enable_expansion_notify({
        let tell = tell.clone();
        move |_| tell()
    });
    level.adjustment.connect_value_changed({
        let tell = tell.clone();
        move |_| tell()
    });
    voices.connect_active_notify({
        let tell = tell.clone();
        move |_| tell()
    });
    let quality = noise_model_choice(model, move |model| {
        chosen.set(model);
        tell();
    });
    quality.set_margin_top(12);
    quality.set_margin_bottom(12);
    quality.set_margin_start(12);
    quality.set_margin_end(12);
    let quality = gtk::ListBoxRow::builder()
        .child(&quality)
        .activatable(false)
        .focusable(false)
        .build();
    expander.add_row(&level.root);
    expander.add_row(&quality);
    if !has_noise_reduction_backend() {
        let missing = i18n("Unavailable: install {package}").replace("{package}", model.package());
        expander.set_subtitle(&missing);
        // Only off, where it cannot work.
        expander.set_sensitive(strength.is_some());
        voices.set_sensitive(voices.is_active());
    }
    (expander, voices)
}

fn compressor_row(intensity: Option<f64>, input: &relm4::Sender<Input>) -> adw::ExpanderRow {
    let expander = filter_expander(
        &i18n("Even Volume"),
        &i18n("Quiet speech is easier to hear"),
        intensity.is_some(),
    );
    let level = part_row(i18n("Intensity"), intensity.unwrap_or(1.0));
    expander.add_row(&level.root);
    let tell = {
        let input = input.clone();
        glib::clone!(
            #[weak]
            expander,
            #[weak(rename_to = level)]
            level.adjustment,
            move || {
                let intensity = expander.enables_expansion().then(|| part_of(&level));
                send(&input, SoundAct::Compressor(intensity));
            }
        )
    };
    expander.connect_enable_expansion_notify({
        let tell = tell.clone();
        move |_| tell()
    });
    level.adjustment.connect_value_changed(move |_| tell());
    expander
}

fn delay_row(seconds: f64, input: &relm4::Sender<Input>) -> adw::SpinRow {
    let delay = spin_row::with_range(-10.0, 10.0, 0.05);
    delay.set_title(&i18n("Sound delay"));
    delay.set_subtitle(&i18n("In seconds; less than 0 makes it earlier"));
    use_language_decimals(&delay);
    delay.set_value(seconds);
    undo_from_number(&delay, input);
    let input = input.clone();
    delay.connect_value_notify(move |delay| {
        send(&input, SoundAct::Delay(delay.value()));
    });
    delay
}

/// The equalizer's profile, or that it is the person's own.
pub(super) fn equalizer_text(edits: &Edits) -> String {
    let Some(gains) = &edits.equalizer else {
        return String::new();
    };
    let preset = equalizer_preset_matching(&bands_text(gains))
        .and_then(|index| equalizer_preset_names().get(index).copied());
    preset.map_or_else(|| i18n("Custom"), i18n)
}
