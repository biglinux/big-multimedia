//! Subtitles page: which subtitles load, sound descriptions, and
//! picture-based (DVD/Blu-ray) subtitles. How the text looks is set in the
//! subtitle options dialog, beside a preview.

use adw::prelude::*;
use std::sync::Arc;

use crate::i18n::i18n;
use crate::player::mpv_backend::MpvBackend;
use crate::settings::{Settings, keys};

use super::{add_combo_row, add_entry_row, add_spin_double_row, add_switch_row, live, live_str};

pub(super) fn page(settings: &Settings, mpv: Option<&Arc<MpvBackend>>) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .title(i18n("Subtitles"))
        .icon_name("media-view-subtitles-symbolic")
        .build();

    let loading = adw::PreferencesGroup::builder()
        .title(i18n("Language and Files"))
        .description(i18n(
            "Use language codes separated by commas, in order of preference, such as pt,en",
        ))
        .build();
    add_entry_row(
        &loading,
        &i18n("Preferred Languages"),
        "",
        keys::PREFERRED_SUB_LANG,
        settings,
        live_str(mpv, MpvBackend::set_preferred_sub_lang),
    );
    add_combo_row(
        &loading,
        &i18n("Load Subtitle Files"),
        &i18n("Subtitle files found in the same folder as the video"),
        &[
            &i18n("Similar name"),
            &i18n("Exact name"),
            &i18n("All in the folder"),
            &i18n("Never"),
        ],
        &["fuzzy", "exact", "all", "no"],
        keys::SUB_AUTO,
        settings,
        live_str(mpv, MpvBackend::set_sub_auto),
    );
    page.add(&loading);

    let descriptions = adw::PreferencesGroup::builder()
        .title(i18n("Sound Descriptions"))
        .description(i18n(
            "Subtitles for the hearing impaired describe sounds, like [music] or (applause)",
        ))
        .build();
    let sdh_row = add_switch_row(
        &descriptions,
        &i18n("Hide Sound Descriptions"),
        "",
        keys::SUB_FILTER_SDH,
        settings,
        live(mpv, MpvBackend::set_sub_filter_sdh),
    );
    let strict_row = add_switch_row(
        &descriptions,
        &i18n("Stricter Filtering"),
        &i18n("Removes more descriptions, but may also remove some dialogue"),
        keys::SUB_FILTER_SDH_HARDER,
        settings,
        live(mpv, MpvBackend::set_sub_filter_sdh_harder),
    );
    sdh_row
        .bind_property("active", &strict_row, "sensitive")
        .sync_create()
        .build();
    page.add(&descriptions);

    let pictures = adw::PreferencesGroup::builder()
        .title(i18n("Picture Subtitles"))
        .description(i18n("DVD and Blu-ray subtitles are images instead of text"))
        .build();
    add_spin_double_row(
        &pictures,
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
        &pictures,
        &i18n("Show in Gray"),
        &i18n("Replaces colored subtitles with gray ones"),
        keys::SUB_GRAY,
        settings,
        live(mpv, MpvBackend::set_sub_gray),
    );
    page.add(&pictures);

    page
}
