//! Binds audio effect components to mpv/settings/noise-reduction runtime.

use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use big_audio_effects::noise_reduction::{MODELS, NoiseModel, any_model_available};
use big_player_ui::audio_preferences::PlayerAudioPreferenceActions;

use crate::i18n::{i18n, pi18n};
use crate::player::mpv_backend::MpvBackend;
use crate::settings::keys;

mod equalizer;
mod response_curve;
mod voice_strength;

pub use equalizer::{
    create_equalizer_content, equalizer_preset_matching, equalizer_preset_names, present_equalizer,
    present_equalizer_dialog, store_normal_equalizer,
};
pub use voice_strength::{VoiceStrength, handle_voice_strength_changed};

/// 10 semicolon-separated dB gains, clamped to ±12 dB; missing → 0.
pub fn parse_eq_bands(eq_str: &str) -> [f64; 10] {
    big_media_components::audio::equalizer_controls::parse_clamped_band_gains::<10>(
        eq_str, -12.0, 12.0,
    )
}

/// The filter gains that make a converted video sound as the saved bands `text`
/// do here. The converter takes no gain past ±12 dB, which only steep curves
/// need.
#[must_use]
pub fn job_gains(text: &str) -> [f64; 10] {
    big_audio_effects::equalizer::filter_gains(&parse_eq_bands(text))
        .map(|gain| gain.clamp(-12.0, 12.0))
}

pub(crate) use big_audio_effects::equalizer::EQ_BAND_LABELS as EQ_LABELS;

#[must_use]
pub fn has_noise_reduction_backend() -> bool {
    any_model_available()
}

/// The noise model saved, or the one installed when that is missing: each
/// comes in an optional package of its own.
fn noise_model(settings: &crate::settings::Settings) -> NoiseModel {
    NoiseModel::from_i32_or_default(settings.get_int(keys::NOISE_MODEL)).or_installed()
}

pub fn rebuild_filters(
    settings: &crate::settings::Settings,
    eq_gains: &[f64; 10],
    mpv: &MpvBackend,
) {
    let nr_strength = settings.noise_strength();

    mpv.apply_audio_effects(&crate::player::mpv_backend::AudioEffects {
        normalize: settings.get_bool(keys::AUDIO_NORMALIZE),
        nr_strength,
        nr_model: noise_model(settings),
        nr_mono: settings.get_bool(keys::NOISE_MONO),
        nr_voice_only: settings.noise_voice_only(),
        eq_points: *eq_gains,
    });
}

pub fn apply_voice_change(settings: &crate::settings::Settings, mpv: &MpvBackend) {
    let eq_str = settings.get_string(keys::EQ_BANDS);
    let gains = parse_eq_bands(&eq_str);
    rebuild_filters(settings, &gains, mpv);
}

/// Apply the saved settings of the audio preferences page both players share.
pub fn apply_audio_preferences(settings: &crate::settings::Settings, mpv: &MpvBackend) {
    mpv.set_volume_max(i64::from(settings.volume_max_percent()));
    mpv.set_audio_pitch_correction(settings.get_bool(keys::AUDIO_PITCH_CORRECTION));
    mpv.set_audio_channels(&settings.get_string(keys::AUDIO_CHANNELS));
    mpv.set_preferred_audio_lang(&settings.get_string(keys::PREFERRED_AUDIO_LANG));
    apply_voice_change(settings, mpv);
}

/// What the audio preferences page changes on the running player as each row
/// changes; `None` without a player. `volume_max_changed` runs after mpv takes
/// a new volume ceiling.
pub fn audio_preference_actions(
    settings: &crate::settings::Settings,
    mpv: Option<&Arc<MpvBackend>>,
    volume_max_changed: impl Fn() + 'static,
) -> Option<PlayerAudioPreferenceActions> {
    let mpv = mpv.cloned()?;
    let settings = settings.clone();
    Some(PlayerAudioPreferenceActions::new(
        {
            let mpv = Arc::clone(&mpv);
            move |value| mpv.set_audio_channels(value)
        },
        {
            let mpv = Arc::clone(&mpv);
            move |value| mpv.set_audio_pitch_correction(value)
        },
        {
            let mpv = Arc::clone(&mpv);
            move |value| {
                mpv.set_volume_max(value);
                volume_max_changed();
            }
        },
        {
            let mpv = Arc::clone(&mpv);
            move |value| mpv.set_preferred_audio_lang(value)
        },
        move || apply_voice_change(&settings, &mpv),
    ))
}

/// The noise reduction's settings, shown beside the voice slider as in the
/// BigLinux converters: the model, then mono and muting without a voice
/// while `voice` is on, or what the filter does while it is off. Each
/// change is saved, then `on_change` runs to rebuild the playing chain.
pub fn nr_settings_panel(
    settings: &crate::settings::Settings,
    voice: &VoiceStrength,
    on_change: impl Fn() + 'static,
) -> gtk::Box {
    let on_change: Rc<dyn Fn()> = Rc::new(on_change);
    let panel = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .width_request(300)
        .valign(gtk::Align::Start)
        .build();
    panel.append(&noise_model_choice(noise_model(settings), {
        let (s, on_change) = (settings.clone(), Rc::clone(&on_change));
        move |model| {
            let index = model.index() as i32;
            if s.get_int(keys::NOISE_MODEL) != index {
                let _ = s.put_int(keys::NOISE_MODEL, index);
                on_change();
            }
        }
    }));
    panel.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    let while_on = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .build();
    let mono = switch_line(&i18n("Mono"), settings.get_bool(keys::NOISE_MONO));
    {
        let s = settings.clone();
        let on_change = on_change.clone();
        mono.1.connect_active_notify(move |switch| {
            let _ = s.put_bool(keys::NOISE_MONO, switch.is_active());
            on_change();
        });
    }
    while_on.append(&mono.0);
    while_on.append(
        &gtk::Label::builder()
            .label(i18n("Recommended: the filter works better"))
            .xalign(0.0)
            .wrap(true)
            .css_classes(["caption", "dim-label"])
            .build(),
    );
    let level = if settings.get_bool(keys::NOISE_VOICE_ONLY) {
        settings.noise_voice_sensitivity()
    } else {
        0
    };
    while_on.append(&mute_without_voice(level, {
        let s = settings.clone();
        move |level| {
            let on = level > 0;
            if s.get_bool(keys::NOISE_VOICE_ONLY) == on
                && (!on || s.noise_voice_sensitivity() == level)
            {
                return;
            }
            let _ = s.put_bool(keys::NOISE_VOICE_ONLY, on);
            if on {
                let _ = s.put_int(keys::NOISE_VOICE_SENSITIVITY, i32::from(level));
            }
            on_change();
        }
    }));
    let while_off = gtk::Label::builder()
        .label(i18n(
            "Turns down every sound that is not a human voice, from the noise of poor recordings to explosions that drown out the dialogue in films.",
        ))
        .xalign(0.0)
        .wrap(true)
        .max_width_chars(1)
        .css_classes(["dim-label"])
        .build();
    voice.show_by_state(while_on.upcast_ref(), while_off.upcast_ref());
    panel.append(&while_on);
    panel.append(&while_off);
    panel
}

/// DeepFilterNet3 and DPDFNet-2 as two choices, `chosen` first shown, and the
/// package a missing one needs. `changed` gets each model picked.
#[must_use]
pub fn noise_model_choice(chosen: NoiseModel, changed: impl Fn(NoiseModel) + 'static) -> gtk::Box {
    let choice = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .build();
    let quality = gtk::Label::builder()
        .label(i18n("Quality"))
        .xalign(0.0)
        .css_classes(["heading"])
        .build();
    choice.append(&quality);
    let (models, missing) = model_toggles();
    models.set_active_name(Some(&chosen.index().to_string()));
    models.connect_active_name_notify(move |group| {
        let index = group.active_name().and_then(|name| name.parse().ok());
        if let Some(index) = index {
            changed(NoiseModel::from_i32_or_default(index));
        }
    });
    choice.append(&models);
    for package in missing {
        choice.append(
            &gtk::Label::builder()
                .label(i18n("Unavailable: install {package}").replace("{package}", package))
                .xalign(0.0)
                .wrap(true)
                .css_classes(["caption", "warning"])
                .build(),
        );
    }
    choice
}

/// One toggle per model, a missing one disabled, and the packages missing.
fn model_toggles() -> (adw::ToggleGroup, Vec<&'static str>) {
    let models = adw::ToggleGroup::builder()
        .homogeneous(true)
        .hexpand(true)
        .build();
    models.update_property(&[gtk::accessible::Property::Label(&i18n("Quality"))]);
    let mut missing = Vec::new();
    for model in MODELS {
        // Named by what the choice changes.
        let (label, tooltip) = match model {
            NoiseModel::DeepFilterNet3 => (
                pi18n("noise filter quality", "Light"),
                i18n("Uses less processing"),
            ),
            NoiseModel::DpdfNet2 => (i18n("High quality"), i18n("Cleans the voice better")),
        };
        if !model.plugin_available() {
            missing.push(model.package());
        }
        models.add(
            adw::Toggle::builder()
                .label(label)
                .tooltip(tooltip)
                .name(model.index().to_string())
                .enabled(model.plugin_available())
                .build(),
        );
    }
    (models, missing)
}

/// Muting without a voice, from Off to 5: off, the music plays on; at a
/// level, what the denoiser's voice detector does not take for a voice
/// (music, noise, the silence between words) goes down while nobody speaks.
/// `changed` gets each level, 0 for Off.
pub fn mute_without_voice(level: u8, changed: impl Fn(u8) + 'static) -> gtk::Box {
    let mut names = vec![i18n("Off")];
    names.extend((1..=5).map(|level: i32| level.to_string()));
    let (heading, scale) = voice_detection_controls(
        &i18n("Mute When No One Speaks"),
        i32::from(level),
        0,
        &names,
    );
    let section = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .build();
    section.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    section.append(&heading);
    section.append(&scale);
    section.append(
        &gtk::Label::builder()
            .label(i18n(
                "Mutes the sound while no one speaks. 1 keeps quiet voices; 5 mutes more and may cut faint words.",
            ))
            .xalign(0.0)
            .wrap(true)
            .max_width_chars(1)
            .css_classes(["caption", "dim-label"])
            .build(),
    );
    scale.connect_value_changed(move |scale| {
        changed(scale.value().round().clamp(0.0, 5.0) as u8);
    });
    section
}

/// The voice detector's sensitivity levels by name, from 1, very sensitive,
/// to 5, very strict.
#[must_use]
pub fn voice_level_names() -> [String; 5] {
    [
        i18n("Very sensitive"),
        i18n("Sensitive"),
        i18n("Normal"),
        i18n("Strict"),
        i18n("Very strict"),
    ]
}

/// A heading with `title` and its scale with a step per name; the heading
/// and a screen reader name the scale's level from `names`, the first
/// naming `first_level`.
#[must_use]
pub fn voice_detection_controls(
    title: &str,
    level: i32,
    first_level: i32,
    names: &[String],
) -> (gtk::Box, gtk::Scale) {
    let last_level = first_level + names.len() as i32 - 1;
    let level = level.clamp(first_level, last_level);
    let level_name = gtk::Label::builder().css_classes(["dim-label"]).build();
    let heading = gtk::Box::builder().spacing(12).build();
    heading.append(
        &gtk::Label::builder()
            .label(title)
            .xalign(0.0)
            .hexpand(true)
            .build(),
    );
    heading.append(&level_name);
    let scale = big_gtk_kit::slider::with_range(
        gtk::Orientation::Horizontal,
        f64::from(first_level),
        f64::from(last_level),
        1.0,
    );
    scale.set_round_digits(0);
    scale.set_draw_value(false);
    scale.set_value(f64::from(level));
    for mark in first_level..=last_level {
        scale.add_mark(f64::from(mark), gtk::PositionType::Bottom, None);
    }
    scale.update_property(&[gtk::accessible::Property::Label(title)]);
    let show_level = {
        let names = names.to_vec();
        let level_name = level_name.downgrade();
        move |scale: &gtk::Scale| {
            let level = (scale.value().round() as i32).clamp(first_level, last_level);
            let name = names[(level - first_level) as usize].as_str();
            scale.update_property(&[gtk::accessible::Property::ValueText(name)]);
            if let Some(level_name) = level_name.upgrade() {
                level_name.set_label(name);
            }
        }
    };
    show_level(&scale);
    scale.connect_value_changed(show_level);
    (heading, scale)
}

/// A wrapping label and its switch, the label naming the switch.
fn switch_line(label: &str, active: bool) -> (gtk::Box, gtk::Switch) {
    let line = gtk::Box::builder().spacing(12).build();
    line.append(
        &gtk::Label::builder()
            .label(label)
            .xalign(0.0)
            .wrap(true)
            .max_width_chars(26)
            .hexpand(true)
            .build(),
    );
    let switch = big_relm4_components::input::switch::named_switch(active, label);
    line.append(&switch);
    (line, switch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eq_gains_clamp_to_12_db() {
        let gains = parse_eq_bands("100.0;-100.0;3.5");
        assert_eq!(gains[..3], [12.0, -12.0, 3.5]);
        assert_eq!(gains[3..], [0.0; 7]);
    }
}
