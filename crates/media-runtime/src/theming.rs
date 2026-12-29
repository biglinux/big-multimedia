//! App settings adapter for shared libadwaita theme helpers.

pub use big_media_widgets::theme::HIGH_CONTRAST_CSS;
use big_media_widgets::theme::{ColorPalette, build_adwaita_color_overrides};
use big_player_ui::appearance::saved_color;

/// The desktop theme's palette for the scheme in force, libadwaita's where the
/// theme names no colors. A theme that pins only these variables, for one
/// scheme, would leave light colors on a forced dark one.
const SCHEME_PALETTE_CSS: &str = "\
:root {
  --window-bg-color: @window_bg_color;
  --window-fg-color: @window_fg_color;
  --view-bg-color: @view_bg_color;
  --view-fg-color: @view_fg_color;
  --headerbar-bg-color: @headerbar_bg_color;
  --headerbar-fg-color: @headerbar_fg_color;
  --headerbar-border-color: @headerbar_border_color;
  --headerbar-backdrop-color: @headerbar_backdrop_color;
  --headerbar-shade-color: @headerbar_shade_color;
  --headerbar-darker-shade-color: @headerbar_darker_shade_color;
  --sidebar-bg-color: @sidebar_bg_color;
  --sidebar-fg-color: @sidebar_fg_color;
  --sidebar-backdrop-color: @sidebar_backdrop_color;
  --sidebar-border-color: @sidebar_border_color;
  --sidebar-shade-color: @sidebar_shade_color;
  --secondary-sidebar-bg-color: @secondary_sidebar_bg_color;
  --secondary-sidebar-fg-color: @secondary_sidebar_fg_color;
  --secondary-sidebar-backdrop-color: @secondary_sidebar_backdrop_color;
  --secondary-sidebar-border-color: @secondary_sidebar_border_color;
  --secondary-sidebar-shade-color: @secondary_sidebar_shade_color;
  --card-bg-color: @card_bg_color;
  --card-fg-color: @card_fg_color;
  --card-shade-color: @card_shade_color;
  --dialog-bg-color: @dialog_bg_color;
  --dialog-fg-color: @dialog_fg_color;
  --popover-bg-color: @popover_bg_color;
  --popover-fg-color: @popover_fg_color;
  --popover-shade-color: @popover_shade_color;
  --thumbnail-bg-color: @thumbnail_bg_color;
  --thumbnail-fg-color: @thumbnail_fg_color;
  --shade-color: @shade_color;
  --scrollbar-outline-color: @scrollbar_outline_color;
}
@define-color player_icon_color @window_fg_color;
";

/// Force the scheme `color_source` names; custom colors take the scheme their
/// background (`bg_key`) reads as, so what they do not color follows it.
pub fn apply_color_scheme(
    settings: &big_media_data::settings::Settings,
    color_source: &str,
    bg_key: big_media_data::settings::keys::StringKey,
) {
    big_media_widgets::theme::apply_color_scheme(color_source, saved_color(settings, bg_key));
}

/// The palette CSS for `color_source`: the user's colors over the theme's
/// palette for `"custom"`, the theme's own for a forced light or dark scheme,
/// `None` to follow the system.
pub fn build_palette_css(
    settings: &big_media_data::settings::Settings,
    color_source: &str,
    bg_key: big_media_data::settings::keys::StringKey,
    fg_key: big_media_data::settings::keys::StringKey,
    icon_key: big_media_data::settings::keys::StringKey,
    dialog_key: big_media_data::settings::keys::StringKey,
) -> Option<String> {
    use big_media_widgets::theme::{
        COLOR_SOURCE_CUSTOM, COLOR_SOURCE_DARK, COLOR_SOURCE_GRADIENT, COLOR_SOURCE_LIGHT,
    };
    match color_source {
        COLOR_SOURCE_CUSTOM => Some(
            SCHEME_PALETTE_CSS.to_owned()
                + &build_adwaita_color_overrides(&ColorPalette {
                    bg: saved_color(settings, bg_key),
                    fg: saved_color(settings, fg_key),
                    icon: saved_color(settings, icon_key),
                    dialog: saved_color(settings, dialog_key),
                }),
        ),
        COLOR_SOURCE_LIGHT | COLOR_SOURCE_DARK | COLOR_SOURCE_GRADIENT => {
            Some(SCHEME_PALETTE_CSS.to_owned())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_colors_bring_no_palette() {
        let settings = big_media_data::settings::Settings::memory_only();
        let result = build_palette_css(
            &settings,
            "gtk-default",
            big_media_data::settings::keys::AUDIO_UI_BG_COLOR,
            big_media_data::settings::keys::AUDIO_UI_FONT_COLOR,
            big_media_data::settings::keys::AUDIO_UI_ICON_COLOR,
            big_media_data::settings::keys::AUDIO_UI_DIALOG_COLOR,
        );
        assert!(result.is_none());
    }
}
