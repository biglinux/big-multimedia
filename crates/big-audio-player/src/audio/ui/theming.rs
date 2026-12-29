//! Audio-player appearance application. Reads the `audio-ui-*` settings and
//! pushes the resulting palette + high-contrast CSS into the shell's two
//! [`CssSlot`](big_media_widgets::theme::CssSlot)s. Kept app-local because the palette keys are audio-specific (the
//! video player keeps a separate set).

use big_media_widgets::theme::{COLOR_SOURCE_CUSTOM, CssSlot, HIGH_CONTRAST_CSS};

use big_media_data::settings::{Settings, keys};

/// Apply the saved color source, custom palette, and high-contrast override.
pub(crate) fn apply_appearance(settings: &Settings, theme_slot: &CssSlot, hc_slot: &CssSlot) {
    let color_source = settings.get_string(keys::AUDIO_UI_COLOR_SOURCE);
    big_media_runtime::theming::apply_color_scheme(
        settings,
        &color_source,
        keys::AUDIO_UI_BG_COLOR,
    );

    theme_slot.set(&palette_css(settings, &color_source));

    // Empty string clears any prior high-contrast override from the provider.
    let hc_css = if settings.get_bool(keys::AUDIO_HIGH_CONTRAST) {
        HIGH_CONTRAST_CSS
    } else {
        ""
    };
    hc_slot.set(hc_css);
}

/// The palette for `color_source`, translucent when the setting asks for it.
fn palette_css(settings: &Settings, color_source: &str) -> String {
    let mut css = big_media_runtime::theming::build_palette_css(
        settings,
        color_source,
        keys::AUDIO_UI_BG_COLOR,
        keys::AUDIO_UI_FONT_COLOR,
        keys::AUDIO_UI_ICON_COLOR,
        keys::AUDIO_UI_DIALOG_COLOR,
    )
    .unwrap_or_default();
    if color_source == COLOR_SOURCE_CUSTOM {
        css += ICON_COLOR_CSS;
    }
    if settings.get_bool(keys::AUDIO_UI_TRANSLUCENT) {
        css + &translucent_css(settings.get_double(keys::AUDIO_UI_BG_OPACITY))
    } else {
        css
    }
}

/// Icon Color, on the buttons of the player's header bars, library tabs and bars, lyrics
/// panel, cut bar and playback bar. Icons on an accent-colored button keep the
/// accent's contrast, and red ones keep their warning.
const ICON_COLOR_CSS: &str = "\
.audio-player-window headerbar button:not(.suggested-action):not(.destructive-action):not(.error) image,
.audio-player-window .tab-btn image,
.library-grouping-bar button:not(.suggested-action) image,
.panel-toolbar button:not(.suggested-action) image,
.lyrics-panel button image,
.audio-trim-bar button:not(.suggested-action) image,
.playback-bar button:not(.suggested-action) image {
  color: @player_icon_color;
}
.playback-bar .voice-on > button:not(.suggested-action) image { color: @accent_fg_color; }
";

/// Lowest translucent background opacity; below it text loses its ground.
const MIN_TRANSLUCENT_OPACITY: f64 = 0.3;

/// The style class of the window the player shows in: translucency is its
/// alone, not that of the dialogs and windows it opens.
pub(crate) const PLAYER_WINDOW_CLASS: &str = "audio-player-window";

/// The window's background at `opacity` over what is behind it, blurred by the
/// compositor: GTK asks for the blur behind a surface whose backdrop filter is
/// 20 px or more. The panes on it draw no background of their own, so the
/// window is translucent once, not once per layer. A dialog inside it covers the
/// panes, so it keeps the opaque colors.
fn translucent_css(opacity: f64) -> String {
    let percent = (opacity.clamp(MIN_TRANSLUCENT_OPACITY, 1.0) * 100.0).round();
    format!(
        "window.{PLAYER_WINDOW_CLASS} {{
  --window-bg-color: color-mix(in srgb, @window_bg_color {percent}%, transparent);
  --view-bg-color: transparent;
  --headerbar-bg-color: transparent;
  --headerbar-backdrop-color: transparent;
  --sidebar-bg-color: color-mix(in srgb, @window_fg_color 4%, transparent);
  --sidebar-backdrop-color: color-mix(in srgb, @window_fg_color 4%, transparent);
  --secondary-sidebar-bg-color: color-mix(in srgb, @window_fg_color 4%, transparent);
  --secondary-sidebar-backdrop-color: color-mix(in srgb, @window_fg_color 4%, transparent);
}}
window.{PLAYER_WINDOW_CLASS}.background {{ backdrop-filter: blur(24px); }}
window.{PLAYER_WINDOW_CLASS} floating-sheet > sheet,
window.{PLAYER_WINDOW_CLASS} bottom-sheet > sheet {{
  --window-bg-color: @window_bg_color;
  --view-bg-color: @view_bg_color;
  --headerbar-bg-color: @headerbar_bg_color;
  --headerbar-backdrop-color: @headerbar_backdrop_color;
  --sidebar-bg-color: @sidebar_bg_color;
  --sidebar-backdrop-color: @sidebar_backdrop_color;
  --secondary-sidebar-bg-color: @secondary_sidebar_bg_color;
  --secondary-sidebar-backdrop-color: @secondary_sidebar_backdrop_color;
}}
"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GTK drops a whole rule it cannot parse, with a warning at most.
    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn gtk_reads_every_rule() {
        gtk::init().expect("isolated GTK session");
        let settings = Settings::memory_only();
        settings.put_bool(keys::AUDIO_UI_TRANSLUCENT, true);
        let refused = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let provider = big_gtk_kit::css::provider();
        provider.connect_parsing_error({
            let refused = refused.clone();
            move |_, _, error| refused.borrow_mut().push(error.to_string())
        });
        provider.load_from_string(&palette_css(&settings, COLOR_SOURCE_CUSTOM));
        assert!(refused.borrow().is_empty(), "{refused:?}");
        assert!(provider.to_str().contains("floating-sheet > sheet"));
    }

    #[test]
    fn icon_color_needs_custom_colors() {
        let settings = Settings::memory_only();
        settings.put_string(keys::AUDIO_UI_ICON_COLOR, "#ff00ff");
        assert!(!palette_css(&settings, "gtk-dark").contains(ICON_COLOR_CSS));
        let css = palette_css(&settings, COLOR_SOURCE_CUSTOM);
        assert!(css.contains("@define-color player_icon_color rgb(255,0,255);"));
        assert!(css.contains(ICON_COLOR_CSS));
    }

    #[test]
    fn translucency_follows_its_settings() {
        let settings = Settings::memory_only();
        assert!(!palette_css(&settings, "gtk-default").contains("backdrop-filter"));
        settings.put_bool(keys::AUDIO_UI_TRANSLUCENT, true);
        settings.put_double(keys::AUDIO_UI_BG_OPACITY, 0.6);
        let css = palette_css(&settings, "gtk-default");
        assert!(css.contains("@window_bg_color 60%"), "{css}");
        assert!(css.contains("backdrop-filter: blur(24px)"));
        settings.put_double(keys::AUDIO_UI_BG_OPACITY, 0.1);
        assert!(palette_css(&settings, "custom").contains("@window_bg_color 30%"));
    }
}
