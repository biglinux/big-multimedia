//! Shared audio preferences page for the audio and video players.

use std::rc::Rc;

use adw::prelude::*;
use big_media_components::player_chrome::percent_text;
use big_media_data::i18n::i18n;
use big_media_data::settings::{Settings, keys};

use crate::preference_rows::{add_combo_row, add_entry_row, add_spin_int_row, add_switch_row};

/// Live-player callbacks invoked by the generic audio preferences page.
#[derive(Clone)]
pub struct PlayerAudioPreferenceActions {
    set_audio_channels: Rc<dyn Fn(&str)>,
    set_audio_pitch_correction: Rc<dyn Fn(bool)>,
    set_volume_max: Rc<dyn Fn(i64)>,
    set_preferred_audio_lang: Rc<dyn Fn(&str)>,
    apply_audio_effects: Rc<dyn Fn()>,
}

impl PlayerAudioPreferenceActions {
    /// Create callbacks that bridge the generic page to an app-specific player.
    /// `apply_audio_effects` rebuilds the effect chain from the saved settings.
    pub fn new(
        set_audio_channels: impl Fn(&str) + 'static,
        set_audio_pitch_correction: impl Fn(bool) + 'static,
        set_volume_max: impl Fn(i64) + 'static,
        set_preferred_audio_lang: impl Fn(&str) + 'static,
        apply_audio_effects: impl Fn() + 'static,
    ) -> Self {
        Self {
            set_audio_channels: Rc::new(set_audio_channels),
            set_audio_pitch_correction: Rc::new(set_audio_pitch_correction),
            set_volume_max: Rc::new(set_volume_max),
            set_preferred_audio_lang: Rc::new(set_preferred_audio_lang),
            apply_audio_effects: Rc::new(apply_audio_effects),
        }
    }

    fn set_audio_channels(&self, value: &str) {
        (self.set_audio_channels)(value);
    }

    fn set_audio_pitch_correction(&self, value: bool) {
        (self.set_audio_pitch_correction)(value);
    }

    fn set_volume_max(&self, value: i64) {
        (self.set_volume_max)(value);
    }

    fn set_preferred_audio_lang(&self, value: &str) {
        (self.set_preferred_audio_lang)(value);
    }

    fn apply_audio_effects(&self) {
        (self.apply_audio_effects)();
    }
}

/// The player an Audio page serves.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Media {
    Music,
    Video,
}

/// Build the Audio page with every group, as the video player shows it.
pub fn create_player_audio_page(
    settings: &Settings,
    actions: Option<PlayerAudioPreferenceActions>,
) -> adw::PreferencesPage {
    audio_page(settings, actions, Media::Video)
}

/// Build the Audio page of the music player: songs carry no audio tracks to
/// choose a language from, and its Music page levels the volume.
pub fn create_music_audio_page(
    settings: &Settings,
    actions: Option<PlayerAudioPreferenceActions>,
) -> adw::PreferencesPage {
    audio_page(settings, actions, Media::Music)
}

fn audio_page(
    settings: &Settings,
    actions: Option<PlayerAudioPreferenceActions>,
    media: Media,
) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .title(i18n("Audio"))
        .icon_name("audio-speakers-symbolic")
        .build();
    page.add(&sound_group(settings, actions.as_ref(), media));
    if media == Media::Video {
        page.add(&language_group(settings, actions.clone()));
    }
    page.add(&output_group(settings, actions));
    page
}

fn sound_group(
    settings: &Settings,
    actions: Option<&PlayerAudioPreferenceActions>,
    media: Media,
) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(i18n("Sound"))
        .build();

    if media == Media::Video {
        let actions = actions.cloned();
        add_switch_row(
            &group,
            &i18n("Even Volume"),
            &i18n("Brings quiet speech and loud scenes to a similar volume"),
            keys::AUDIO_NORMALIZE,
            settings,
            move |_| {
                if let Some(actions) = &actions {
                    actions.apply_audio_effects();
                }
            },
        );
    }

    let pitch_actions = actions.cloned();
    add_switch_row(
        &group,
        &i18n("Keep Voices Natural"),
        &i18n("Voices keep their tone when playing faster or slower"),
        keys::AUDIO_PITCH_CORRECTION,
        settings,
        move |value| {
            if let Some(actions) = &pitch_actions {
                actions.set_audio_pitch_correction(value);
            }
        },
    );
    add_volume_max_row(&group, settings, actions.cloned());
    group
}

/// The Maximum Volume row, which shows and accepts the value in percent.
fn add_volume_max_row(
    group: &adw::PreferencesGroup,
    settings: &Settings,
    actions: Option<PlayerAudioPreferenceActions>,
) {
    let range = Settings::VOLUME_MAX_PERCENT_RANGE;
    let row = add_spin_int_row(
        group,
        &i18n("Maximum Volume"),
        &i18n("Above 100% helps with quiet recordings but may distort"),
        keys::VOLUME_MAX,
        f64::from(*range.start()),
        f64::from(*range.end()),
        5.0,
        settings,
        move |value| {
            if let Some(actions) = &actions {
                actions.set_volume_max(value);
            }
        },
    );
    row.connect_output(|row| {
        row.set_text(&percent_text(row.value()));
        true
    });
    row.connect_input(|row| Some(percent_value(&row.text()).ok_or(())));
}

fn language_group(
    settings: &Settings,
    actions: Option<PlayerAudioPreferenceActions>,
) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(i18n("Language"))
        .description(i18n(
            "For media with several audio tracks. Use language codes separated by commas, in order of preference, such as pt,en",
        ))
        .build();
    add_entry_row(
        &group,
        &i18n("Preferred Languages"),
        "",
        keys::PREFERRED_AUDIO_LANG,
        settings,
        move |value| {
            if let Some(actions) = &actions {
                actions.set_preferred_audio_lang(value);
            }
        },
    );
    group
}

fn output_group(
    settings: &Settings,
    actions: Option<PlayerAudioPreferenceActions>,
) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(i18n("Sound System"))
        .description(i18n("Automatic works for most computers"))
        .build();
    add_combo_row(
        &group,
        &i18n("Audio Output"),
        &i18n("Takes effect after reopening the player"),
        &[&i18n("Automatic"), "PipeWire", "PulseAudio", "ALSA", "JACK"],
        &["", "pipewire", "pulse", "alsa", "jack"],
        keys::AUDIO_OUTPUT,
        settings,
        |_| {},
    );
    add_combo_row(
        &group,
        &i18n("Speakers"),
        &i18n("Mixes surround sound down for stereo speakers or headphones"),
        &[&i18n("Automatic"), &i18n("Stereo"), &i18n("Mono")],
        &["", "stereo", "mono"],
        keys::AUDIO_CHANNELS,
        settings,
        move |value| {
            if let Some(actions) = &actions {
                actions.set_audio_channels(value);
            }
        },
    );
    group
}

/// The number in `text`, a percentage typed with or without its sign on
/// either side.
fn percent_value(text: &str) -> Option<f64> {
    text.trim_matches(|c: char| c == '%' || c.is_whitespace())
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::percent_value;

    #[test]
    fn percent_value_ignores_its_sign() {
        for (text, expected) in [
            ("150%", Some(150.0)),
            ("150 %", Some(150.0)),
            ("%150", Some(150.0)),
            (" 120 ", Some(120.0)),
            ("", None),
            ("%", None),
            ("loud", None),
        ] {
            assert_eq!(percent_value(text), expected, "{text:?}");
        }
    }
}
