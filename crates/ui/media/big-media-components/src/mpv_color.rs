// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! mpv's color text, `#AARRGGBB` with alpha first, to and from `gdk::RGBA`.

use gtk::gdk;

/// `rgba` as mpv writes colors.
#[must_use]
pub fn rgba_to_mpv(rgba: gdk::RGBA) -> String {
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!(
        "#{:02X}{:02X}{:02X}{:02X}",
        channel(rgba.alpha()),
        channel(rgba.red()),
        channel(rgba.green()),
        channel(rgba.blue())
    )
}

/// An mpv color; `#RRGGBB` is opaque, and text that is neither form reads as
/// opaque white, mpv's own default text color.
#[must_use]
pub fn mpv_to_rgba(color: &str) -> gdk::RGBA {
    let hex = color.trim_start_matches('#');
    let channel = |at: usize| {
        hex.get(at..at + 2)
            .and_then(|pair| u8::from_str_radix(pair, 16).ok())
            .map(|value| f32::from(value) / 255.0)
    };
    let parsed = match hex.len() {
        8 => channel(0)
            .zip(channel(2))
            .zip(channel(4))
            .zip(channel(6))
            .map(|(((alpha, red), green), blue)| gdk::RGBA::new(red, green, blue, alpha)),
        6 => channel(0)
            .zip(channel(2))
            .zip(channel(4))
            .map(|((red, green), blue)| gdk::RGBA::new(red, green, blue, 1.0)),
        _ => None,
    };
    parsed.unwrap_or(gdk::RGBA::WHITE)
}

#[cfg(test)]
mod tests {
    use super::{mpv_to_rgba, rgba_to_mpv};

    #[test]
    fn roundtrip_keeps_alpha_first() {
        let rgba = mpv_to_rgba("#80402010");
        assert_eq!(rgba_to_mpv(rgba), "#80402010");
    }

    #[test]
    fn short_mpv_color_defaults_to_opaque() {
        let rgba = mpv_to_rgba("#102030");
        assert_eq!(rgba_to_mpv(rgba), "#FF102030");
    }

    #[test]
    fn unreadable_color_reads_white() {
        for text in ["", "#12345", "#GG000000", "#ééé", "#FFFFFFFFFF"] {
            assert_eq!(rgba_to_mpv(mpv_to_rgba(text)), "#FFFFFFFF", "{text:?}");
        }
    }
}
