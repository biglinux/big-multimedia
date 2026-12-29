//! Video page: picture quality, the graphics card, deinterlacing, and the
//! compatibility mode to try when the picture is missing or broken.

use adw::prelude::*;
use std::sync::Arc;

use big_media_data::i18n::{i18n, pi18n};
use big_media_data::settings::{Settings, keys};
use big_media_runtime::player::mpv_backend::MpvBackend;

use super::{add_combo_row, add_switch_row, live};

pub(super) fn page(
    settings: &Settings,
    mpv: Option<&Arc<MpvBackend>>,
    refresh_preset_rows: impl Fn() + 'static,
) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();

    let picture = adw::PreferencesGroup::builder()
        .title(i18n("Quality and Performance"))
        .build();
    let preset_settings = settings.clone();
    let preset_mpv = mpv.cloned();
    add_combo_row(
        &picture,
        &i18n("Picture Quality"),
        &i18n("Light suits older computers; Detailed needs a stronger graphics card"),
        &[
            &pi18n("picture quality", "Light"),
            &i18n("Balanced"),
            &i18n("Detailed"),
        ],
        &MpvBackend::RENDER_PROFILES,
        keys::RENDER_PROFILE,
        settings,
        move |profile| {
            write_profile_details(&preset_settings, profile);
            if let Some(mpv) = &preset_mpv {
                mpv.apply_render_profile(profile);
            }
            // The preset rewrites settings shown on the Advanced page.
            refresh_preset_rows();
        },
    );
    let decoding_row = hardware_decoding_row(settings, mpv);
    picture.add(&decoding_row);
    add_switch_row(
        &picture,
        &i18n("Remove Interlacing Lines"),
        &i18n("Fixes comb-like stripes in old TV recordings and DVDs"),
        keys::DEINTERLACE,
        settings,
        live(mpv, MpvBackend::set_deinterlace),
    );
    page.add(&picture);

    let troubleshooting = adw::PreferencesGroup::builder()
        .title(i18n("If the Picture Has Problems"))
        .description(i18n(
            "Change these only if the video is black, corrupted or very slow. They take effect after reopening the player.",
        ))
        .build();
    let compatibility_row = compatibility_row(settings);
    troubleshooting.add(&compatibility_row);
    page.add(&troubleshooting);

    // Without a graphics card there is nothing to decode on.
    let uses_graphics_card = |selected: u32| {
        COMPATIBILITY_MODES.get(selected as usize) != Some(&Compatibility::NoGraphicsCard)
    };
    compatibility_row
        .bind_property("selected", &decoding_row, "sensitive")
        .transform_to(move |_, selected: u32| Some(uses_graphics_card(selected)))
        .sync_create()
        .build();
    compatibility_row
        .bind_property("selected", &decoding_row, "subtitle")
        .transform_to(move |_, selected: u32| {
            Some(if uses_graphics_card(selected) {
                i18n("Lets the graphics card decode video, so the processor stays free")
            } else {
                i18n("Not used while Compatibility Mode has no graphics card")
            })
        })
        .sync_create()
        .build();

    page
}

/// A switch over `hwdec`: on lets mpv pick a safe hardware decoder. A stored
/// decoder name reads as on and stays until the switch changes.
fn hardware_decoding_row(settings: &Settings, mpv: Option<&Arc<MpvBackend>>) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder()
        .title(i18n("Use the Graphics Card"))
        .active(settings.get_string(keys::HWDEC) != "no")
        .build();
    let settings = settings.clone();
    let mpv = mpv.cloned();
    row.connect_active_notify(move |row| {
        let value = if row.is_active() { "auto-safe" } else { "no" };
        let _ = settings.put_string(keys::HWDEC, value);
        if let Some(mpv) = &mpv {
            mpv.set_hwdec(value);
        }
    });
    row
}

/// How the player draws video when the normal path fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Compatibility {
    Automatic,
    /// mpv's `gpu-dumb-mode`: no shaders or effects.
    Simple,
    /// The software render path, without the graphics card.
    NoGraphicsCard,
}

/// The choices of the "Compatibility Mode" row, in its order.
const COMPATIBILITY_MODES: [Compatibility; 3] = [
    Compatibility::Automatic,
    Compatibility::Simple,
    Compatibility::NoGraphicsCard,
];

impl Compatibility {
    /// The mode the stored `render-mode` and `gpu-dumb-mode` amount to. A forced
    /// `gl` reads as Automatic, which tries the same path first.
    fn stored(render_mode: &str, gpu_dumb_mode: bool) -> Self {
        if render_mode == "sw" {
            Self::NoGraphicsCard
        } else if gpu_dumb_mode {
            Self::Simple
        } else {
            Self::Automatic
        }
    }

    /// The `render-mode` and `gpu-dumb-mode` values for this mode.
    fn keys(self) -> (&'static str, bool) {
        match self {
            Self::Automatic => ("auto", false),
            Self::Simple => ("auto", true),
            Self::NoGraphicsCard => ("sw", false),
        }
    }
}

/// "Compatibility Mode" over `render-mode` and `gpu-dumb-mode`, both read at
/// the next start.
fn compatibility_row(settings: &Settings) -> adw::ComboRow {
    let labels = [
        i18n("Automatic"),
        i18n("Simple (no effects)"),
        i18n("No graphics card (slower)"),
    ];
    let current = Compatibility::stored(
        &settings.get_string(keys::RENDER_MODE),
        settings.get_bool(keys::GPU_DUMB_MODE),
    );
    let row = big_relm4_components::input::dropdown::build(
        adw::ComboRow::builder()
            .title(i18n("Compatibility Mode"))
            .subtitle(i18n(
                "If the video fails, first turn off the graphics card above",
            ))
            .model(&gtk::StringList::new(
                &labels.each_ref().map(String::as_str),
            ))
            .selected(
                COMPATIBILITY_MODES
                    .iter()
                    .position(|mode| *mode == current)
                    .and_then(|index| u32::try_from(index).ok())
                    .unwrap_or(0),
            ),
    );
    let settings = settings.clone();
    row.connect_selected_notify(move |row| {
        let Some(mode) = COMPATIBILITY_MODES.get(row.selected() as usize) else {
            return;
        };
        let (render_mode, gpu_dumb_mode) = mode.keys();
        let _ = settings.put_string(keys::RENDER_MODE, render_mode);
        let _ = settings.put_bool(keys::GPU_DUMB_MODE, gpu_dumb_mode);
    });
    row
}

/// Store the per-scene HDR choice a picture-quality preset implies, so the
/// Advanced page and the next start agree with the preset.
fn write_profile_details(settings: &Settings, profile: &str) {
    let detailed = profile == MpvBackend::RENDER_PROFILES[2];
    let _ = settings.put_bool(keys::HDR_COMPUTE_PEAK, detailed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compatibility_modes_round_trip() {
        for mode in COMPATIBILITY_MODES {
            let (render_mode, gpu_dumb_mode) = mode.keys();
            assert_eq!(Compatibility::stored(render_mode, gpu_dumb_mode), mode);
        }
    }

    /// `render-mode` takes `auto`, `gl` and `sw` (the settings catalog); the
    /// software path wins over `gpu-dumb-mode`, which it does not use.
    #[test]
    fn stored_compatibility_values_read() {
        let cases = [
            ("auto", false, Compatibility::Automatic),
            ("gl", false, Compatibility::Automatic),
            ("gl", true, Compatibility::Simple),
            ("auto", true, Compatibility::Simple),
            ("sw", false, Compatibility::NoGraphicsCard),
            ("sw", true, Compatibility::NoGraphicsCard),
        ];
        for (render_mode, gpu_dumb_mode, mode) in cases {
            assert_eq!(
                Compatibility::stored(render_mode, gpu_dumb_mode),
                mode,
                "{render_mode} {gpu_dumb_mode}"
            );
        }
    }
}
