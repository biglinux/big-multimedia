//! The Appearance pages of the two players, and the rows they have in common.

mod audio_colors;
mod color_palette_controls;
mod video_colors;

pub use audio_colors::create_audio_colors_page;
pub use video_colors::create_video_colors_page;

use big_media_data::settings::{Settings, keys::StringKey};
use big_media_widgets::theme::parse_hex_color;

/// The color saved for `key`, or the key's own default when the text is not a
/// color: one fallback for every key would give text its background's color.
#[must_use]
pub fn saved_color(settings: &Settings, key: StringKey) -> (u8, u8, u8) {
    parse_hex_color(&settings.get_string(key))
        .or_else(|| parse_hex_color(Settings::default_string(key.0)))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use big_media_data::settings::keys;

    #[test]
    fn unreadable_color_falls_back_to_its_own_default() {
        let settings = Settings::memory_only();
        let (text, background) = (keys::AUDIO_UI_FONT_COLOR, keys::AUDIO_UI_BG_COLOR);
        settings.put_string(text, "white");
        settings.put_string(background, "#102030");
        assert_eq!(saved_color(&settings, text), (0xFF, 0xFF, 0xFF));
        assert_eq!(saved_color(&settings, background), (0x10, 0x20, 0x30));
    }
}
