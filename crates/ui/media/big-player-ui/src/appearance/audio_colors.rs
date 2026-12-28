//! The audio player's Appearance page.

use adw::prelude::*;
use big_media_data::i18n::i18n;
use big_media_data::settings::{Settings, keys};
use big_media_widgets::theme;
use big_relm4_components::layout::preferences::BigPreferencesGroupSpec;

use crate::preference_rows::add_switch_row;
use std::rc::Rc;

use super::color_palette_controls::{
    CustomColorKeys, add_custom_color_group, color_source_group, color_source_row,
    save_color_source, transparency_row,
};

/// Build the audio player's Appearance page.
pub fn create_audio_colors_page(
    settings: &Settings,
    on_changed: &Rc<dyn Fn()>,
) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    let source_group = color_source_group();

    let source_values: [&str; 4] = [
        theme::COLOR_SOURCE_SYSTEM,
        theme::COLOR_SOURCE_LIGHT,
        theme::COLOR_SOURCE_DARK,
        theme::COLOR_SOURCE_CUSTOM,
    ];
    let current_source = settings.get_string(keys::AUDIO_UI_COLOR_SOURCE);
    let source_dropdown = color_source_row(
        &source_group,
        &source_values,
        [
            i18n("Follow System"),
            i18n("Light Theme"),
            i18n("Dark Theme"),
            i18n("Custom Colors"),
        ],
        &current_source,
        0,
    );

    let translucent = {
        let on_changed = on_changed.clone();
        add_switch_row(
            &source_group,
            &i18n("Transparent Background with Blur"),
            &i18n("Shows what is behind the window, blurred where the desktop supports it"),
            keys::AUDIO_UI_TRANSLUCENT,
            settings,
            move |_| on_changed(),
        )
    };
    // Past 70% transparency text loses its ground.
    let opacity = transparency_row(
        &i18n("Background Transparency"),
        70.0,
        keys::AUDIO_UI_BG_OPACITY,
        settings,
        on_changed,
    );
    translucent
        .bind_property("active", &opacity, "visible")
        .sync_create()
        .build();
    source_group.add(&opacity);
    {
        let on_changed = on_changed.clone();
        add_switch_row(
            &source_group,
            &i18n("Album Art Background"),
            &i18n("Show the current cover as a blurred background behind the audio controls"),
            keys::AUDIO_ALBUM_ART_BG,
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
            background: keys::AUDIO_UI_BG_COLOR,
            font: keys::AUDIO_UI_FONT_COLOR,
            icon: keys::AUDIO_UI_ICON_COLOR,
            dialog: keys::AUDIO_UI_DIALOG_COLOR,
        },
        &current_source,
    );

    save_color_source(
        &source_dropdown,
        &source_values,
        keys::AUDIO_UI_COLOR_SOURCE,
        settings,
        custom_group,
        on_changed,
    );

    let a11y_group = BigPreferencesGroupSpec::new(i18n("Accessibility")).build();

    {
        let on_changed = on_changed.clone();
        add_switch_row(
            &a11y_group,
            &i18n("High Contrast Text"),
            "",
            keys::AUDIO_HIGH_CONTRAST,
            settings,
            move |_| on_changed(),
        );
    }
    page.add(&a11y_group);

    page
}
