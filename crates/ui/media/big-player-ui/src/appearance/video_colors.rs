//! The colors of the video player's Appearance page.

use std::rc::Rc;

use adw::prelude::*;
use big_media_data::i18n::i18n;
use big_media_data::settings::{Settings, keys};
use big_media_widgets::theme;

use super::color_palette_controls::{
    CustomColorKeys, add_custom_color_group, color_source_group, color_source_row,
    save_color_source, transparency_row,
};
use crate::preference_rows::add_switch_row;

/// Build the video player's Appearance page with its color groups.
pub fn create_video_colors_page(
    settings: &Settings,
    on_changed: &Rc<dyn Fn()>,
) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    let source_group = color_source_group();
    // Shape and button groups follow on the video player's Appearance page.
    source_group.set_title(&i18n("Colors"));

    let source_values: [&str; 5] = [
        theme::COLOR_SOURCE_SYSTEM,
        theme::COLOR_SOURCE_LIGHT,
        theme::COLOR_SOURCE_DARK,
        theme::COLOR_SOURCE_GRADIENT,
        theme::COLOR_SOURCE_CUSTOM,
    ];
    let current_source = settings.get_string(keys::UI_COLOR_SOURCE);
    let source_dropdown = color_source_row(
        &source_group,
        &source_values,
        [
            i18n("Follow System"),
            i18n("Light Theme"),
            i18n("Dark Theme"),
            i18n("Video Colors"),
            i18n("Custom Colors"),
        ],
        &current_source,
        3,
    );

    for (title, key) in [
        (i18n("Background Transparency"), keys::UI_BG_OPACITY),
        (i18n("Menu Transparency"), keys::UI_MENU_OPACITY),
    ] {
        source_group.add(&transparency_row(&title, 100.0, key, settings, on_changed));
    }

    {
        let on_changed = on_changed.clone();
        add_switch_row(
            &source_group,
            &i18n("Icon and Text Shadow"),
            &i18n("Helps read the controls over bright scenes"),
            keys::UI_OSD_SHADOW,
            settings,
            move |_| on_changed(),
        );
    }
    page.add(&source_group);

    let custom_group = add_custom_color_group(
        &page,
        settings,
        on_changed,
        CustomColorKeys {
            background: keys::UI_BG_COLOR,
            font: keys::UI_FONT_COLOR,
            icon: keys::UI_ICON_COLOR,
            dialog: keys::UI_DIALOG_COLOR,
        },
        &current_source,
    );

    save_color_source(
        &source_dropdown,
        &source_values,
        keys::UI_COLOR_SOURCE,
        settings,
        custom_group,
        on_changed,
    );

    page
}
