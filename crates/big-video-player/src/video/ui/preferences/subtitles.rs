//! Subtitles page: the way to the subtitle options dialog, where the text's
//! look is set beside a preview, which subtitles load and sound descriptions;
//! picture-based (DVD/Blu-ray) subtitles are on the Advanced page.

use std::sync::Arc;

use adw::prelude::*;
use big_media_data::i18n::i18n;
use big_media_data::settings::{Settings, keys};
use big_media_runtime::player::mpv_backend::MpvBackend;

use super::{add_combo_row, add_entry_row, add_switch_row, live, live_str};

pub(super) fn page(settings: &Settings, mpv: Option<&Arc<MpvBackend>>) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();

    let look = adw::PreferencesGroup::new();
    look.add(&style_row());
    page.add(&look);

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
        &i18n("Open Subtitles Next to the Video"),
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
        &i18n("Also Hide Speaker Names and Text in Parentheses"),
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

    page
}

/// Opens the subtitle options dialog over the player, where its preview
/// shows the video; the Preferences window, modal over the player, closes
/// and comes back at Subtitles when the dialog does.
fn style_row() -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(i18n("Subtitle Style…"))
        .subtitle(i18n("Font, size, colors and position, beside a preview"))
        .activatable(true)
        .build();
    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    big_gtk_kit::list::offer_activation(&row);
    row.connect_activated(|row| {
        let Some(preferences) = row.root().and_downcast::<gtk::Window>() else {
            return;
        };
        // The `win.*` actions live on the player's content, not its window.
        let player = preferences
            .transient_for()
            .and_downcast::<adw::ApplicationWindow>()
            .and_then(|window| window.content());
        preferences.close();
        if let Some(player) = player
            && let Err(error) = player.activate_action("win.preferences-subtitle-style", None)
        {
            log::warn!("Subtitle Style could not open the subtitle options: {error}");
        }
    });
    row
}
