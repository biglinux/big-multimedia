//! GTK avatar placeholders rendered from deterministic initials and colors.
//!
//! Gives radio stations and other media library entries a stable visual
//! identity when the artwork is missing. The hash-to-HSL mapping is
//! deterministic: the same input always produces the same hue.

use gtk::glib;
use gtk::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq)]
struct AvatarCircle {
    center_x: f64,
    center_y: f64,
    radius: f64,
}

/// Render an initials avatar into a HiDPI [`gtk::gdk::Texture`].
///
/// The texture is rasterized at `2× size` pixels using cairo and wrapped in
/// a [`gtk::gdk::MemoryTexture`]. Returns [`None`] if surface allocation or
/// the cairo context fails. Pango lays the letters out, so a script the main
/// font lacks takes its glyphs from another one.
///
/// # Panics
///
/// When GTK is not initialized or the call is not on its thread.
pub fn initials_texture(name: &str, size: i32) -> Option<gtk::gdk::Texture> {
    let initials = extract_initials(name);
    let px = avatar_texture_pixel_size(size);
    circle_texture(px, color_for_name(name), |cr| {
        draw_centered_text(cr, &initials, px);
    })
}

/// A square texture of `px` pixels holding a filled circle and what `draw`
/// puts over it.
fn circle_texture(
    px: i32,
    (r, g, b): (f64, f64, f64),
    draw: impl FnOnce(&gtk::cairo::Context),
) -> Option<gtk::gdk::Texture> {
    let mut surface = gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, px, px).ok()?;
    let cr = gtk::cairo::Context::new(&surface).ok()?;

    let circle = avatar_circle(px, px, 1.0);
    cr.arc(
        circle.center_x,
        circle.center_y,
        circle.radius,
        0.0,
        full_circle_radians(),
    );
    cr.set_source_rgb(r, g, b);
    let _ = cr.fill();

    draw(&cr);

    drop(cr);
    surface.flush();

    let surface_pixels = surface.data().ok()?;
    let bytes = glib::Bytes::from(&*surface_pixels);
    Some(
        gtk::gdk::MemoryTexture::new(
            px,
            px,
            gtk::gdk::MemoryFormat::B8g8r8a8Premultiplied,
            &bytes,
            avatar_texture_stride(px),
        )
        .upcast(),
    )
}

fn draw_centered_text(cr: &gtk::cairo::Context, text: &str, px: i32) {
    let layout = gtk::Label::new(None).create_pango_layout(Some(text));
    let mut font = gtk::pango::FontDescription::new();
    font.set_family("sans-serif");
    font.set_weight(gtk::pango::Weight::Bold);
    font.set_absolute_size(avatar_font_size(px) * f64::from(gtk::pango::SCALE));
    layout.set_font_description(Some(&font));
    let snapshot = gtk::Snapshot::new();
    snapshot.append_layout(&layout, &gtk::gdk::RGBA::WHITE);
    // No node: the text has nothing to draw.
    let Some(node) = snapshot.to_node() else {
        return;
    };

    let (ink, _) = layout.pixel_extents();
    let (width, height) = (f64::from(ink.width()), f64::from(ink.height()));
    let scale = text_scale(width, height, px);
    let center = f64::from(px) / 2.0;
    cr.translate(center, center);
    cr.scale(scale, scale);
    cr.translate(
        -f64::from(ink.x()) - width / 2.0,
        -f64::from(ink.y()) - height / 2.0,
    );
    node.draw(cr);
}

/// How far to shrink text of this size for its corners to stay inside the
/// circle; it never grows.
fn text_scale(width: f64, height: f64, px: i32) -> f64 {
    (f64::from(px) * 0.86 / width.hypot(height)).min(1.0)
}

fn avatar_texture_pixel_size(size: i32) -> i32 {
    size * 2
}

fn avatar_texture_stride(pixel_size: i32) -> usize {
    (pixel_size * 4) as usize
}

fn avatar_circle(width: i32, height: i32, radius_inset: f64) -> AvatarCircle {
    let center_x = f64::from(width) / 2.0;
    let center_y = f64::from(height) / 2.0;
    AvatarCircle {
        center_x,
        center_y,
        radius: center_x.min(center_y) - radius_inset,
    }
}

fn avatar_font_size(pixel_width: i32) -> f64 {
    f64::from(pixel_width) * 0.42
}

fn full_circle_radians() -> f64 {
    2.0 * std::f64::consts::PI
}

/// Extract up to two uppercase letters from `name` for use as avatar initials.
///
/// Splits `name` on whitespace and takes the first character from each of
/// the first two suitable words. Falls back to the first non-whitespace
/// character of `name`, or `"R"` if `name` is empty. A letter whose uppercase
/// is several letters, such as `ß`, stays as it is.
#[must_use]
pub fn extract_initials(name: &str) -> String {
    let initials: String = name
        .split_whitespace()
        .filter(|word| word.len() > 1 || word.chars().next().is_some_and(char::is_alphanumeric))
        .take(2)
        .filter_map(|word| word.chars().next())
        .map(uppercase_letter)
        .collect();
    if initials.is_empty() {
        uppercase_letter(name.chars().next().unwrap_or('R')).to_string()
    } else {
        initials
    }
}

fn uppercase_letter(letter: char) -> char {
    let mut uppercase = letter.to_uppercase();
    match (uppercase.next(), uppercase.next()) {
        (Some(single), None) => single,
        _ => letter,
    }
}

/// Convert an HSL color to an RGB tuple in `[0.0, 1.0]^3`.
///
/// `hue` is expected in `[0.0, 360.0)`, `saturation` and `lightness` in
/// `[0.0, 1.0]`. Derives the avatar colors from the hash-to-HSL mapping.
#[must_use]
pub fn hsl_to_rgb(hue: f64, saturation: f64, lightness: f64) -> (f64, f64, f64) {
    let c = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let h2 = hue / 60.0;
    let x = c * (1.0 - (h2 % 2.0 - 1.0).abs());
    let (r1, g1, b1) = match h2 as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = lightness - c / 2.0;
    (r1 + m, g1 + m, b1 + m)
}

fn color_for_name(name: &str) -> (f64, f64, f64) {
    let hue = big_os_kit::stable_hash::hash(&[name.as_bytes()]) % 360;
    circle_color(hue as f64)
}

/// Dark enough for white letters in every hue: yellow, the lightest, still
/// gives a contrast of 4.5 to 1.
fn circle_color(hue: f64) -> (f64, f64, f64) {
    hsl_to_rgb(hue, 0.45, 0.32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 0.01,
            "expected {actual} to be close to {expected}"
        );
    }

    fn assert_rgb_close(actual: (f64, f64, f64), expected: (f64, f64, f64)) {
        assert_close(actual.0, expected.0);
        assert_close(actual.1, expected.1);
        assert_close(actual.2, expected.2);
    }

    #[test]
    fn initials_cover_radio_station_name_examples() {
        assert_eq!(extract_initials("Big Radio"), "BR");
        assert_eq!(extract_initials("Jazz"), "J");
        assert_eq!(extract_initials(""), "R");
        assert_eq!(extract_initials("Classic Rock FM"), "CR");
        assert_eq!(extract_initials("Rádio Brasil"), "RB");
        assert_eq!(extract_initials("101.5 FM"), "1F");
        assert_eq!(extract_initials("   "), " ");
        assert_eq!(extract_initials("A B"), "AB");
        assert_eq!(extract_initials("-- Radio"), "-R");
        assert_eq!(extract_initials("! ?"), "!");
        assert_eq!(extract_initials("straße ßtadio"), "Sß");
        assert_eq!(extract_initials("\u{fb03}x"), "\u{fb03}");
    }

    #[test]
    fn avatar_layout_helpers_center_circle_and_text() {
        assert_eq!(
            avatar_circle(40, 30, 0.5),
            AvatarCircle {
                center_x: 20.0,
                center_y: 15.0,
                radius: 14.5,
            }
        );
        assert_eq!(avatar_texture_pixel_size(16), 32);
        assert_eq!(avatar_texture_stride(32), 128);
        assert_close(avatar_font_size(50), 21.0);
        assert_close(full_circle_radians(), 2.0 * std::f64::consts::PI);
    }

    /// Oracle: the contrast ratio and relative luminance of WCAG 2.
    #[test]
    fn white_letters_read_on_every_hue() {
        let linear = |channel: f64| {
            if channel <= 0.04045 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        };
        for hue in 0..360 {
            let (r, g, b) = circle_color(f64::from(hue));
            let luminance = 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b);
            let contrast = 1.05 / (luminance + 0.05);
            assert!(contrast >= 4.5, "hue {hue}: {contrast:.2}");
        }
    }

    #[test]
    fn wide_text_shrinks_into_the_circle() {
        assert_close(text_scale(20.0, 10.0, 100), 1.0);
        let scale = text_scale(120.0, 50.0, 100);
        assert!((120.0_f64.hypot(50.0) * scale) < 100.0);
    }

    // Cairo image surface creation is C FFI. The pure avatar geometry and color
    // helpers above remain covered by Miri; this rendered texture check runs normally.
    #[test]
    #[cfg_attr(miri, ignore)]
    fn initials_texture_returns_hidpi_square_texture() {
        let px = avatar_texture_pixel_size(16);
        let texture = circle_texture(px, color_for_name("Big Radio"), |_| {})
            .expect("avatar texture should render");
        assert_eq!(texture.width(), 32);
        assert_eq!(texture.height(), 32);
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn letters_are_drawn_inside_the_circle() {
        gtk::init().unwrap();
        for name in ["Big Radio", "WWW MMM", "\u{6771}\u{4eac} \u{653e}\u{9001}"] {
            let px = avatar_texture_pixel_size(24);
            let pixels = |texture: gtk::gdk::Texture| {
                let mut bytes = vec![0; (px * px * 4) as usize];
                texture.download(&mut bytes, avatar_texture_stride(px));
                bytes
            };
            let lettered = pixels(initials_texture(name, 24).unwrap());
            let blank = pixels(circle_texture(px, color_for_name(name), |_| {}).unwrap());
            assert_ne!(lettered, blank, "{name}");
            let alpha =
                |bytes: &[u8]| -> Vec<u8> { bytes.iter().skip(3).step_by(4).copied().collect() };
            assert_eq!(alpha(&lettered), alpha(&blank), "{name}");
        }
    }

    #[test]
    fn hsl_primary_and_neutral_colors() {
        assert_rgb_close(hsl_to_rgb(0.0, 1.0, 0.5), (1.0, 0.0, 0.0));
        assert_rgb_close(hsl_to_rgb(60.0, 1.0, 0.5), (1.0, 1.0, 0.0));
        assert_rgb_close(hsl_to_rgb(120.0, 1.0, 0.5), (0.0, 1.0, 0.0));
        assert_rgb_close(hsl_to_rgb(180.0, 1.0, 0.5), (0.0, 1.0, 1.0));
        assert_rgb_close(hsl_to_rgb(240.0, 1.0, 0.5), (0.0, 0.0, 1.0));
        assert_rgb_close(hsl_to_rgb(300.0, 1.0, 0.5), (1.0, 0.0, 1.0));
        assert_rgb_close(hsl_to_rgb(30.0, 1.0, 0.5), (1.0, 0.5, 0.0));
        assert_rgb_close(hsl_to_rgb(0.0, 0.0, 0.5), (0.5, 0.5, 0.5));
        assert_rgb_close(hsl_to_rgb(0.0, 1.0, 0.25), (0.5, 0.0, 0.0));
    }

    #[test]
    fn color_for_name_uses_bounded_deterministic_hue() {
        let color = color_for_name("Big Radio");
        let same_color = color_for_name("Big Radio");
        let other_color = color_for_name("Jazz Station");

        assert_eq!(color, same_color);
        assert_ne!(color, other_color);
        for channel in [color.0, color.1, color.2] {
            assert!((0.0..=1.0).contains(&channel));
        }

        // FNV-1a of "Big Radio" is 0x45a50b5b4f74827e, hue 142: the same on every build.
        assert_rgb_close(color, hsl_to_rgb(142.0, 0.45, 0.32));
    }
}
