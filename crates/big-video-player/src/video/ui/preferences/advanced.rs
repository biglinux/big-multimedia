//! Advanced page: technical mpv options for people who know what they need.
//! The defaults suit almost everyone, and the page says so up front.

use adw::prelude::*;
use big_gtk_kit::file_dialog::FileRequest;
use std::sync::Arc;

use big_media_data::i18n::i18n;
use big_media_data::settings::{Settings, keys};
use big_media_runtime::player::mpv_backend::{LEAST_TARGET_PEAK, MpvBackend};

use super::{
    PathRowSpec, add_combo_row, add_entry_row, add_index_combo_row, add_spin_double_row,
    add_spin_int_row, add_switch_row, live, live_str, path_row,
};

/// Build the page. The returned closure re-reads the per-scene HDR row, which a
/// picture-quality preset rewrites, from the settings.
pub(super) fn page(
    settings: &Settings,
    mpv: Option<&Arc<MpvBackend>>,
) -> (adw::PreferencesPage, impl Fn() + 'static) {
    let page = adw::PreferencesPage::builder()
        .description(i18n(
            "Technical options for experienced users. The defaults work well for most videos and computers.",
        ))
        .build();

    // No motion-smoothing options: display-synced timing and interpolation
    // need the display rate, which mpv's embedded output never learns.
    let (hdr, scene_row) = hdr_group(settings, mpv);
    page.add(&hdr);
    page.add(&color_group(settings, mpv));
    page.add(&cache_group(settings, mpv));
    page.add(&picture_subtitles_group(settings, mpv));
    page.add(&extras_group(settings, mpv));
    page.add(&custom_group(settings, mpv));
    page.add(&mpv_options_group(settings));

    let refresh = {
        let settings = settings.clone();
        let scene_row = scene_row.downgrade();
        move || {
            if let Some(row) = scene_row.upgrade() {
                row.set_active(settings.get_bool(keys::HDR_COMPUTE_PEAK));
            }
        }
    };
    (page, refresh)
}

fn hdr_group(
    settings: &Settings,
    mpv: Option<&Arc<MpvBackend>>,
) -> (adw::PreferencesGroup, adw::SwitchRow) {
    let group = adw::PreferencesGroup::builder()
        .title(i18n("HDR Video"))
        .description(i18n("How bright HDR video is fitted to your screen"))
        .build();
    add_combo_row(
        &group,
        &i18n("Tone Mapping"),
        "",
        &[
            &i18n("Automatic"),
            "Möbius",
            "Reinhard",
            "Hable",
            "BT.2390",
            &i18n("Clip"),
        ],
        &["auto", "mobius", "reinhard", "hable", "bt.2390", "clip"],
        keys::TONE_MAPPING,
        settings,
        live_str(mpv, MpvBackend::set_tone_mapping),
    );
    let scene_row = add_switch_row(
        &group,
        &i18n("Adapt to Each Scene"),
        &i18n("Measures the brightness of every scene; uses more graphics power"),
        keys::HDR_COMPUTE_PEAK,
        settings,
        live(mpv, MpvBackend::set_hdr_compute_peak),
    );
    let peak = add_spin_int_row(
        &group,
        &i18n("Screen Peak Brightness"),
        &i18n("In nits; 0 detects it automatically"),
        keys::TARGET_PEAK,
        0.0,
        10000.0,
        10.0,
        settings,
        live(mpv, MpvBackend::set_target_peak),
    );
    // Nothing lies between detecting it and the least mpv takes.
    peak.connect_value_notify(|row| {
        let least = LEAST_TARGET_PEAK as f64;
        if row.value() > 0.0 && row.value() < least {
            row.set_value(least);
        }
    });
    add_combo_row(
        &group,
        &i18n("Out-of-Range Colors"),
        &i18n("How colors your screen cannot show are handled"),
        &[
            &i18n("Automatic"),
            &i18n("Clip"),
            &i18n("Desaturate"),
            &i18n("Highlight"),
        ],
        // vo=gpu, which the embedded render API uses, accepts only these.
        &["auto", "clip", "desaturate", "warn"],
        keys::GAMUT_MAPPING_MODE,
        settings,
        live_str(mpv, MpvBackend::set_gamut_mapping_mode),
    );
    (group, scene_row)
}

fn color_group(settings: &Settings, mpv: Option<&Arc<MpvBackend>>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(i18n("Color Management"))
        .description(i18n(
            "A color profile (ICC) made for your screen shows colors as they were meant to look",
        ))
        .build();
    let profile_row = path_row(
        PathRowSpec {
            title: i18n("Screen Color Profile"),
            unset: i18n("None"),
            choose_icon: "document-open-symbolic",
            choose_tooltip: i18n("Choose Profile File"),
            clear_tooltip: i18n("Stop Using the Profile"),
            request: || {
                FileRequest::open_file()
                    .titled(i18n("Screen Color Profile"))
                    .starting_in("/usr/share/color/icc")
                    .offering_suffixes(i18n("Color profiles"), &["icc", "icm"])
            },
        },
        keys::ICC_PROFILE,
        settings,
        live_str(mpv, MpvBackend::set_icc_profile),
    );
    group.add(&profile_row);
    let intent_mpv = mpv.cloned();
    let intent_row = add_index_combo_row(
        &group,
        &i18n("Rendering Intent"),
        &i18n("Used only with a profile"),
        &[
            &i18n("Perceptual"),
            &i18n("Relative"),
            &i18n("Saturation"),
            &i18n("Absolute"),
        ],
        keys::ICC_INTENT,
        settings,
        move |intent| {
            if let Some(mpv) = &intent_mpv {
                mpv.set_icc_intent(i64::from(intent));
            }
        },
    );
    // The row's subtitle changes with every stored profile.
    profile_row
        .bind_property("subtitle", &intent_row, "sensitive")
        .transform_to({
            let settings = settings.clone();
            move |_, _: Option<String>| Some(!settings.get_string(keys::ICC_PROFILE).is_empty())
        })
        .sync_create()
        .build();
    group
}

fn cache_group(settings: &Settings, mpv: Option<&Arc<MpvBackend>>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(i18n("Streaming and Cache"))
        .description(i18n(
            "Loads media ahead of time to avoid pauses on slow networks",
        ))
        .build();
    let cache_row = add_switch_row(
        &group,
        &i18n("Load Ahead"),
        "",
        keys::CACHE,
        settings,
        live(mpv, MpvBackend::set_cache),
    );
    let seconds_row = add_spin_int_row(
        &group,
        &i18n("How Far Ahead"),
        &i18n("In seconds"),
        keys::CACHE_SECS,
        1.0,
        600.0,
        10.0,
        settings,
        live(mpv, MpvBackend::set_cache_secs),
    );
    let pause_row = add_switch_row(
        &group,
        &i18n("Wait Instead of Stuttering"),
        &i18n("Pauses until enough is loaded to keep playing smoothly"),
        keys::CACHE_PAUSE,
        settings,
        live(mpv, MpvBackend::set_cache_pause),
    );
    let disk_row = add_switch_row(
        &group,
        &i18n("Keep on Disk"),
        &i18n("Uses disk space instead of memory; useful for very long streams"),
        keys::CACHE_ON_DISK,
        settings,
        live(mpv, MpvBackend::set_cache_on_disk),
    );
    for row in [
        seconds_row.upcast_ref::<gtk::Widget>(),
        pause_row.upcast_ref(),
        disk_row.upcast_ref(),
    ] {
        cache_row
            .bind_property("active", row, "sensitive")
            .sync_create()
            .build();
    }
    add_spin_double_row(
        &group,
        &i18n("Read Ahead in the File"),
        &i18n("Seconds of the file read in advance, also for local files"),
        keys::DEMUXER_READAHEAD_SECS,
        0.0,
        60.0,
        0.5,
        1,
        settings,
        live(mpv, MpvBackend::set_demuxer_readahead_secs),
    );
    group
}

fn picture_subtitles_group(
    settings: &Settings,
    mpv: Option<&Arc<MpvBackend>>,
) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(i18n("Picture Subtitles"))
        .description(i18n("DVD and Blu-ray subtitles are images instead of text"))
        .build();
    add_spin_double_row(
        &group,
        &i18n("Smooth Edges"),
        &i18n("Blurs pixelated letters slightly; 0 turns it off"),
        keys::SUB_GAUSS,
        0.0,
        3.0,
        0.1,
        1,
        settings,
        live(mpv, MpvBackend::set_sub_gauss),
    );
    add_switch_row(
        &group,
        &i18n("Show in Gray"),
        &i18n("Replaces colored subtitles with gray ones"),
        keys::SUB_GRAY,
        settings,
        live(mpv, MpvBackend::set_sub_gray),
    );
    group
}

fn extras_group(settings: &Settings, mpv: Option<&Arc<MpvBackend>>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(i18n("Other"))
        .build();
    add_switch_row(
        &group,
        &i18n("Pause on the Final Frame"),
        &i18n("When the player stops at the end of a video; off lets seeking back resume playback"),
        keys::KEEP_OPEN_PAUSE,
        settings,
        live(mpv, MpvBackend::set_keep_open_pause),
    );
    add_spin_int_row(
        &group,
        &i18n("Screenshot Compression"),
        &i18n("Higher values make smaller PNG files but take longer to save"),
        keys::SCREENSHOT_PNG_COMPRESSION,
        0.0,
        9.0,
        1.0,
        settings,
        live(mpv, MpvBackend::set_screenshot_png_compression),
    );
    add_switch_row(
        &group,
        &i18n("Screenshot Color Profile"),
        &i18n("Stores the video color space in each screenshot"),
        keys::SCREENSHOT_TAG_COLORSPACE,
        settings,
        live(mpv, MpvBackend::set_screenshot_tag_colorspace),
    );
    add_switch_row(
        &group,
        &i18n("High Bit Depth Screenshots"),
        &i18n("Keeps more color precision; files get larger"),
        keys::SCREENSHOT_HIGH_BIT_DEPTH,
        settings,
        live(mpv, MpvBackend::set_screenshot_high_bit_depth),
    );
    group
}

fn custom_group(settings: &Settings, mpv: Option<&Arc<MpvBackend>>) -> adw::PreferencesGroup {
    let shaders = adw::PreferencesGroup::builder()
        .title(i18n("Custom Shaders"))
        .description(i18n(
            "Paths to .glsl files, separated by commas. Press Enter to apply.",
        ))
        .build();
    add_applied_entry_row(
        &shaders,
        &i18n("Shader Files"),
        keys::GLSL_SHADERS,
        settings,
        {
            // Replacing the list drops the effects page's upscalers; put them back.
            let mpv = mpv.cloned();
            let settings = settings.clone();
            move |shaders: &str| {
                if let Some(mpv) = &mpv {
                    mpv.set_custom_shaders(shaders);
                    crate::video::ui::filters::apply_saved_enhancement(mpv, &settings);
                }
            }
        },
    );
    shaders
}

fn mpv_options_group(settings: &Settings) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(i18n("mpv Options"))
        .description(i18n(
            "Extra key=value options, separated by commas. Put a value that has a comma between quotes. They take effect after reopening the player.",
        ))
        .build();
    add_entry_row(
        &group,
        &i18n("Options"),
        "",
        keys::CUSTOM_MPV_OPTIONS,
        settings,
        |_| {},
    );
    group
}

/// Entry saved on every edit but handed to the player only on Enter or the
/// apply button, so half-typed file paths never reach mpv.
fn add_applied_entry_row(
    group: &adw::PreferencesGroup,
    title: &str,
    key: keys::StringKey,
    settings: &Settings,
    apply: impl Fn(&str) + 'static,
) {
    let row = add_entry_row(group, title, "", key, settings, |_| {});
    row.set_show_apply_button(true);
    row.connect_apply(move |row| apply(&row.text()));
}
