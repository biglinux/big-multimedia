//! Words over the picture of a video. They are drawn here, for the screen and
//! for the new video alike, so that what is seen is what is saved.

use big_media_convert::{Cut, Overlay, OverlayKind};
use gtk::prelude::*;
use gtk::{gdk, graphene, gsk, pango};
use serde::{Deserialize, Serialize};

use crate::drawing::{SHORT, behind, drawn, kept, rgba, soften};

/// How near a title comes to the edge of the picture.
const MARGIN: f64 = 40.0;
/// Room around the words, in parts of their size.
const AROUND: f64 = 0.3;
/// The width of the line around them, in parts of their size.
const LINE: f64 = 0.12;
/// Pictures of one shape are rounded to whole pixels: their widths are the same
/// to so many units, or the lines would break elsewhere on the screen.
const SAME_WIDTH: f64 = 20.0;
/// Words too many for the picture become no smaller than this.
const LEAST_SIZE: f64 = 16.0;

/// How large the words are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TitleSize {
    Small,
    Medium,
    Large,
}

impl TitleSize {
    fn units(self) -> f64 {
        match self {
            Self::Small => 60.0,
            Self::Medium => 90.0,
            Self::Large => 140.0,
        }
    }
}

/// Words over the picture for a time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Title {
    pub text: String,
    /// When they show, in seconds of the clip before anything is cut out of it.
    pub shown: Cut,
    /// Where their middle is, as parts of the width and of the height of the new
    /// picture. They never leave it: 0 is as near to the edge as they come.
    pub center: (f64, f64),
    pub size: TitleSize,
    /// The family of the letters; empty is that of the desktop.
    pub family: String,
    /// Red, green and blue.
    pub color: [u8; 3],
    /// They are on a band instead of having a line around them.
    pub has_band: bool,
}

/// A title drawn for a picture.
#[derive(Debug, Clone)]
pub struct DrawnTitle {
    pub texture: gdk::Texture,
    /// Width and height of the picture, in pixels.
    picture: (u32, u32),
}

impl DrawnTitle {
    /// Where it goes with its middle at `center`, as [`Title::center`] has it:
    /// both in parts of the width and of the height of the picture.
    #[must_use]
    pub fn place(&self, center: (f64, f64)) -> graphene::Rect {
        let pixels = (self.texture.width(), self.texture.height());
        place(pixels, self.picture, center)
    }
}

/// The words laid out for a picture, in units.
struct Laid {
    layout: pango::Layout,
    /// The size of the letters.
    size: f64,
    /// Where `layout` is in what is drawn.
    inset: (f64, f64),
    /// Width and height of what is drawn.
    drawn: (f64, f64),
    /// Width and height of the picture.
    picture: (f64, f64),
}

impl Laid {
    /// How many pixels it takes of a picture of `size`.
    fn pixels(&self, (width, height): (u32, u32)) -> (i32, i32) {
        let pixels = |side: f64, of: f64, all: u32| (side / of * f64::from(all)).ceil() as i32;
        (
            pixels(self.drawn.0, self.picture.0, width),
            pixels(self.drawn.1, self.picture.1, height),
        )
    }
}

/// Which part of a picture of `width` by `height` those `pixels` take with their
/// middle at `center`, or as near to it as leaves a margin.
fn place(pixels: (i32, i32), (width, height): (u32, u32), center: (f64, f64)) -> graphene::Rect {
    let margin = MARGIN / SHORT * f64::from(width.min(height));
    let side = |pixels: i32, all: u32, center: f64| {
        let (all, share) = (f64::from(all), f64::from(pixels) / f64::from(all));
        let margin = (margin / all).min((1.0 - share) / 2.0).max(0.0);
        let start = (center - share / 2.0).min(1.0 - margin - share);
        (start.max(margin) as f32, share as f32)
    };
    let (left, wide) = side(pixels.0, width, center.0);
    let (top, high) = side(pixels.1, height, center.1);
    graphene::Rect::new(left, top, wide, high)
}

impl Title {
    /// Draw it for a picture of `size` pixels; nothing where it has no words.
    #[must_use]
    pub fn drawn(&self, size: (u32, u32)) -> Option<DrawnTitle> {
        let laid = self.laid(size)?;
        Some(DrawnTitle {
            texture: self.texture(&laid, size)?,
            picture: size,
        })
    }

    /// The picture of it that goes over one of `size` pixels, drawn where it is
    /// not kept from before.
    pub(crate) fn overlay(&self, size: (u32, u32)) -> Option<Overlay> {
        let laid = self.laid(size)?;
        let pixels = laid.pixels(size);
        let place = place(pixels, size, self.center);
        let look = format!(
            "{:?} {:?} {} {size:?} {pixels:?} {}",
            self.size, self.color, self.has_band, self.family
        );
        let path = kept(&[self.text.as_bytes(), look.as_bytes()], || {
            self.texture(&laid, size)
        })?;
        Some(Overlay {
            path,
            kind: OverlayKind::Drawn,
            shown: self.shown,
            left: place.x().into(),
            top: place.y().into(),
            width: place.width().into(),
            height: place.height().into(),
        })
    }

    fn laid(&self, (width, height): (u32, u32)) -> Option<Laid> {
        if self.text.trim().is_empty() || width == 0 || height == 0 {
            return None;
        }
        let unit = SHORT / f64::from(width.min(height));
        let picture = (f64::from(width) * unit, f64::from(height) * unit);
        let context = gtk::Label::new(None).create_pango_context();
        // Any scale has the same lines.
        context.set_round_glyph_positions(false);
        let layout = pango::Layout::new(&context);
        layout.set_text(&self.text);
        layout.set_alignment(pango::Alignment::Center);
        layout.set_wrap(pango::WrapMode::WordChar);
        let mut font = pango::FontDescription::new();
        let family = Some(&*self.family).filter(|family| !family.is_empty());
        font.set_family(family.unwrap_or("Sans"));
        font.set_weight(pango::Weight::Bold);
        let mut size = self.size.units();
        loop {
            font.set_absolute_size(size * f64::from(pango::SCALE));
            layout.set_font_description(Some(&font));
            let around = size * AROUND;
            let room = (picture.0 / SAME_WIDTH).round() * SAME_WIDTH - 2.0 * (MARGIN + around);
            layout.set_width(pango::units_from_double(room));
            // Letters may lean out of the lines they are on.
            let (ink, lines) = layout.extents();
            let from = |ink: i32, lines: i32| pango::units_to_double(ink.min(lines));
            let to = |ink: i32, lines: i32| pango::units_to_double(ink.max(lines));
            let left = from(ink.x(), lines.x());
            let top = from(ink.y(), lines.y());
            let right = to(ink.x() + ink.width(), lines.x() + lines.width());
            let bottom = to(ink.y() + ink.height(), lines.y() + lines.height());
            let drawn = (right - left + 2.0 * around, bottom - top + 2.0 * around);
            if drawn.1 <= picture.1 - 2.0 * MARGIN || size <= LEAST_SIZE {
                return Some(Laid {
                    layout,
                    size,
                    inset: (around - left, around - top),
                    drawn: (drawn.0.min(picture.0), drawn.1.min(picture.1)),
                    picture,
                });
            }
            size *= 0.9;
        }
    }

    fn texture(&self, laid: &Laid, size: (u32, u32)) -> Option<gdk::Texture> {
        let scale = f64::from(size.0.min(size.1)) / SHORT;
        drawn(&self.node(laid)?, laid.pixels(size), scale)
    }

    fn node(&self, laid: &Laid) -> Option<gsk::RenderNode> {
        let snapshot = gtk::Snapshot::new();
        if self.has_band {
            let band = graphene::Rect::new(0.0, 0.0, laid.drawn.0 as f32, laid.drawn.1 as f32);
            snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(
                band,
                (laid.size * AROUND) as f32,
            ));
            snapshot.append_color(&behind(self.color, 0.65), &band);
            snapshot.pop();
        }
        snapshot.translate(&graphene::Point::new(
            laid.inset.0 as f32,
            laid.inset.1 as f32,
        ));
        if !self.has_band {
            let letters = gsk::PathBuilder::new();
            letters.add_layout(&laid.layout);
            let letters = letters.to_path();
            let line = laid.size * LINE;
            soften(&snapshot, &letters, self.color, (line, 3.0 * line));
        }
        snapshot.append_layout(&laid.layout, &rgba(self.color));
        snapshot.to_node()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn title(text: &str, center: (f64, f64)) -> Title {
        Title {
            text: text.to_owned(),
            shown: Cut {
                start: 0.0,
                stop: 5.0,
            },
            center,
            size: TitleSize::Medium,
            family: String::new(),
            color: [255; 3],
            has_band: false,
        }
    }

    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn a_title_stays_in_the_picture() {
        gtk::init().expect("GTK");
        let long = "Natal da família ".repeat(30);
        for size in [(1920, 1080), (1080, 1920), (160, 160)] {
            for text in ["Natal 🎄", &long] {
                for center in [(0.5, 0.5), (0.0, 0.0), (1.0, 1.0), (-3.0, 9.0)] {
                    let drawn = title(text, center).drawn(size).expect("a title");
                    let place = drawn.place(center);
                    assert!(place.x() >= 0.0 && place.y() >= 0.0, "{size:?} {place:?}");
                    let end = place.bottom_right();
                    assert!(end.x() <= 1.0 && end.y() <= 1.0, "{size:?} {place:?}");
                    let across = place.width() * size.0 as f32;
                    assert!((across - drawn.texture.width() as f32).abs() < 0.01);
                }
            }
        }
        assert!(title("  ", (0.5, 0.5)).drawn((1920, 1080)).is_none());
        // Every size of the picture breaks the lines alike.
        let share = |size| {
            let drawn = title(&long[..60], (0.5, 0.5)).drawn(size);
            drawn.expect("a title").place((0.5, 0.5)).height()
        };
        assert!((share((1920, 1080)) - share((640, 360))).abs() < 0.004);
    }

    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn a_title_goes_over_the_video() {
        gtk::init().expect("GTK");
        let title = title("Natal", (0.5, 1.0));
        let one = title.overlay((640, 360)).expect("a picture");
        let texture = gdk::Texture::from_filename(&one.path).expect("a picture");
        assert_eq!(
            f64::from(texture.width()),
            (one.width * 640.0).round(),
            "drawn as large as it shows"
        );
        // Moved it is the same picture, elsewhere.
        let moved = Title {
            center: (0.5, 0.0),
            ..title.clone()
        };
        let moved = moved.overlay((640, 360)).expect("a picture");
        assert_eq!(moved.path, one.path);
        assert!(
            moved.top < 0.1 && one.top > 0.7,
            "{} {}",
            moved.top,
            one.top
        );
        let other = Title {
            color: [255, 0, 0],
            ..title
        };
        assert_ne!(other.overlay((640, 360)).expect("a picture").path, one.path);
    }
}
