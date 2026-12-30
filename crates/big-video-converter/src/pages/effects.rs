//! What changes in the sound.

use big_audio_effects::noise_reduction::{NoiseModel, any_model_available};
use big_media_components::audio::voice_detection::voice_level_names;
use big_media_components::player_chrome::percent_text;
use big_media_data::i18n::i18n;
use big_media_runtime::audio_effects::noise_model_choice;
use gtk::prelude::*;

use crate::choices::Choices;
use crate::controls::{Bound, Change, Controls, column, explained, explained_switch, named_line};
use crate::sidebar::Event;

pub fn fill(
    content: &gtk::Box,
    controls: &mut Controls,
    choices: &Choices,
    emit: impl Fn(Event) + Clone + 'static,
) {
    let heading = |text: &str| {
        let label = gtk::Label::builder()
            .label(text)
            .xalign(0.0)
            .margin_top(12)
            .css_classes(["heading"])
            .accessible_role(gtk::AccessibleRole::Heading)
            .build();
        content.append(&label);
    };
    heading(&i18n("AI Noise Cleaning"));
    content.append(&noise(controls, choices, emit.clone()));

    heading(&i18n("Noise Gate"));
    let title = i18n("Silence Low Sounds");
    let switch = controls.switch(Bound {
        name: title.clone(),
        get: |choices| choices.gate.is_on,
        set: |choices, is_on| choices.gate.is_on = is_on,
    });
    let intensity = Bound {
        name: i18n("Intensity"),
        get: |choices: &Choices| choices.gate.value,
        set: |choices: &mut Choices, value| choices.gate.value = value,
    };
    let intensity = controls.slider(intensity, 0.0..=1.0, 0.05, percent);
    content.append(&explained_switch(
        "noise_gate.svg",
        &title,
        &i18n(
            "Mutes sound below a limit. Good for removing a faint hum or the noise of the room between sentences.",
        ),
        &switch,
        &[intensity.upcast_ref()],
    ));

    heading(&i18n("Audio Enhancement"));
    let title = i18n("Remove Low Rumble");
    let switch = controls.switch(Bound {
        name: title.clone(),
        get: |choices| choices.low_cut.is_on,
        set: |choices, is_on| choices.low_cut.is_on = is_on,
    });
    let frequency = Bound {
        name: i18n("Frequency"),
        get: |choices: &Choices| choices.low_cut.value,
        set: |choices: &mut Choices, value| choices.low_cut.value = value,
    };
    let frequency = controls.slider(frequency, 20.0..=500.0, 10.0, |value| {
        format!("{value:.0} Hz")
    });
    content.append(&explained_switch(
        "hpf_rumble.svg",
        &title,
        &i18n("Cuts low-frequency noise like wind, air conditioning or handling vibrations."),
        &switch,
        &[frequency.upcast_ref()],
    ));

    let title = i18n("Standard Volume");
    let switch = controls.switch(Bound {
        name: title.clone(),
        get: |choices| choices.standard_volume,
        set: |choices, is_on| choices.standard_volume = is_on,
    });
    content.append(&explained(
        "uniform_volume.svg",
        &title,
        &i18n(
            "Adjusts the volume so the entire video sounds consistent, following TV and streaming standards.",
        ),
        &switch,
    ));

    let title = i18n("Even Volume");
    let switch = controls.switch(Bound {
        name: title.clone(),
        get: |choices| choices.compressor.is_on,
        set: |choices, is_on| choices.compressor.is_on = is_on,
    });
    let intensity = Bound {
        name: i18n("Intensity"),
        get: |choices: &Choices| choices.compressor.value,
        set: |choices: &mut Choices, value| choices.compressor.value = value,
    };
    let intensity = controls.slider(intensity, 0.0..=1.0, 0.05, percent);
    content.append(&explained_switch(
        "compressor.svg",
        &title,
        &i18n(
            "Reduces loud peaks and raises quiet parts, making the overall volume more consistent.",
        ),
        &switch,
        &[intensity.upcast_ref()],
    ));

    let title = i18n("Equalizer");
    let switch = controls.switch(Bound {
        name: title.clone(),
        get: |choices| choices.equalizer.is_on,
        set: |choices, is_on| choices.equalizer.is_on = is_on,
    });
    let open = gtk::Button::builder()
        .label(i18n("Adjust…"))
        .halign(gtk::Align::End)
        .build();
    open.connect_clicked(move |_| emit(Event::Equalizer));
    content.append(&explained_switch(
        "equalizer.svg",
        &title,
        &i18n(
            "Shape the sound spectrum: boost clarity, cut rumble or apply ready-made presets like Podcast or De-esser.",
        ),
        &switch,
        &[open.upcast_ref()],
    ));
}

fn noise(controls: &mut Controls, choices: &Choices, emit: impl Fn(Event) + 'static) -> gtk::Box {
    let title = i18n("Reduce Background Noise");
    let switch = controls.switch(Bound {
        name: title.clone(),
        get: |choices| choices.noise.is_on,
        set: |choices, is_on| choices.noise.is_on = is_on,
    });
    if !any_model_available() {
        // Only off, where it cannot work.
        controls.enable(&switch, |choices| choices.noise.is_on);
    }
    let strength = Bound {
        name: i18n("Strength"),
        get: |choices: &Choices| choices.noise.value,
        set: |choices: &mut Choices, value| choices.noise.value = value,
    };
    let strength = controls.slider(strength, 0.0..=1.0, 0.05, percent);
    let model = noise_model_choice(choices.noise_model, move |model: NoiseModel| {
        emit(Event::Change(Change::new(move |choices| {
            choices.noise_model = model;
        })));
    });
    let name = i18n("Mute When No One Speaks");
    let voices = controls.switch(Bound {
        name: name.clone(),
        get: |choices| choices.voice_only.is_on,
        set: |choices, is_on| choices.voice_only.is_on = is_on,
    });
    let level = Bound {
        name: i18n("Voice Sensitivity"),
        get: |choices: &Choices| f64::from(choices.voice_only.value),
        set: |choices: &mut Choices, value| choices.voice_only.value = value.round() as u8,
    };
    let level = controls.slider(level, 1.0..=5.0, 1.0, |level| {
        let names = voice_level_names();
        let place = (level.round() as usize).clamp(1, names.len()) - 1;
        names[place].clone()
    });
    voices
        .bind_property("active", &level, "visible")
        .sync_create()
        .build();
    let voices = column(&[named_line(&name, &voices).upcast_ref(), level.upcast_ref()]);
    let card = explained_switch(
        "noise_reduction.svg",
        &title,
        &i18n(
            "Uses a neural network to separate voice from noise. Strength controls how aggressively noise is removed.",
        ),
        &switch,
        &[
            strength.upcast_ref(),
            model.upcast_ref(),
            voices.upcast_ref(),
        ],
    );
    if !any_model_available() {
        let missing = i18n("Unavailable: install {package}")
            .replace("{package}", NoiseModel::default().package());
        let missing = gtk::Label::builder()
            .label(missing)
            .xalign(0.0)
            .wrap(true)
            .margin_top(8)
            .css_classes(["caption", "warning"])
            .build();
        card.append(&missing);
    }
    card
}

fn percent(value: f64) -> String {
    percent_text(value * 100.0)
}
