//! Photos, videos and marks over the picture of a video for a time.

use std::path::{Path, PathBuf};

use big_media_convert::{Cut, Overlay, OverlayKind};
use gtk::prelude::*;
use gtk::{gdk, graphene, gsk};
use serde::{Deserialize, Serialize};

use crate::drawing::{SHORT, drawn, kept, rgba, soften};
use crate::unfinished::path_as_text;

/// The width of the line a mark is drawn with, in units.
const LINE: f64 = 18.0;
/// The soft edge of that line goes this far, in parts of its width.
const EDGE: f64 = 0.45;
/// The parts of the head of an arrow, in widths of its line.
const HEAD: f64 = 3.6;

/// What a mark has the shape of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MarkShape {
    /// It points right, turned clockwise by so many eighths of a turn.
    Arrow {
        eighths: u8,
    },
    Circle,
}

/// A line that has someone look at a part of the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    pub shape: MarkShape,
    /// Red, green and blue.
    pub color: [u8; 3],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum OnTopKind {
    Photo {
        #[serde(with = "path_as_text")]
        path: PathBuf,
    },
    Video {
        #[serde(with = "path_as_text")]
        path: PathBuf,
        /// The second of it that is seen first.
        from: f64,
        /// 0 leaves its sound out, 1 is as it was recorded.
        volume: f64,
    },
    Mark(Mark),
}

impl OnTopKind {
    /// The photo or the video that it shows.
    #[must_use]
    pub fn file(&self) -> Option<&Path> {
        match self {
            Self::Photo { path } | Self::Video { path, .. } => Some(path),
            Self::Mark(_) => None,
        }
    }
}

/// Something over the picture for a time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OnTop {
    pub kind: OnTopKind,
    /// When it shows, in seconds of the clip before anything is cut out of it.
    pub shown: Cut,
    /// Left, top, width and height, as parts of the sides of the new picture.
    pub place: [f64; 4],
}

impl Mark {
    /// It in a box of so many pixels, drawn for a picture that has `short` of
    /// them along its shorter side.
    #[must_use]
    pub fn drawn(self, pixels: (u32, u32), short: u32) -> Option<gdk::Texture> {
        let side = |pixels: u32| i32::try_from(pixels).ok();
        let (across, down) = (side(pixels.0)?, side(pixels.1)?);
        let sides = (f64::from(across), f64::from(down));
        drawn(&self.node(sides, short.into())?, (across, down), 1.0)
    }

    fn node(self, (width, height): (f64, f64), short: f64) -> Option<gsk::RenderNode> {
        let least = width.min(height);
        let line = (LINE * short / SHORT).min(least / 6.0);
        let inset = line * (0.5 + EDGE);
        let builder = gsk::PathBuilder::new();
        match self.shape {
            MarkShape::Circle => {
                let sides = (width - 2.0 * inset, height - 2.0 * inset);
                let bounds =
                    graphene::Rect::new(inset as f32, inset as f32, sides.0 as f32, sides.1 as f32);
                let corner = graphene::Size::new(sides.0 as f32 / 2.0, sides.1 as f32 / 2.0);
                builder.add_rounded_rect(&gsk::RoundedRect::new(
                    bounds, corner, corner, corner, corner,
                ));
            }
            MarkShape::Arrow { eighths } => {
                let (down, across) = (f64::from(eighths) * std::f64::consts::FRAC_PI_4).sin_cos();
                let half = |side: f64, along: f64| {
                    if along.abs() < 0.1 {
                        f64::INFINITY
                    } else {
                        (side / 2.0 - inset) / along.abs()
                    }
                };
                let half = half(width, across).min(half(height, down));
                let at = |along: f64, beside: f64| {
                    let x = width / 2.0 + across * along - down * beside;
                    let y = height / 2.0 + down * along + across * beside;
                    graphene::Point::new(x as f32, y as f32)
                };
                // Its head is as wide as the box at most.
                let head = (HEAD * line).min(half).min(least / 2.0 - inset);
                let (tail, tip) = (at(-half, 0.0), at(half, 0.0));
                builder.move_to(tail.x(), tail.y());
                builder.line_to(tip.x(), tip.y());
                let (one, other) = (at(half - head, -head), at(half - head, head));
                builder.move_to(one.x(), one.y());
                builder.line_to(tip.x(), tip.y());
                builder.line_to(other.x(), other.y());
            }
        }
        let path = builder.to_path();
        let snapshot = gtk::Snapshot::new();
        let widest = line * (1.0 + 2.0 * EDGE);
        soften(&snapshot, &path, self.color, (line, widest));
        let stroke = gsk::Stroke::new(line as f32);
        stroke.set_line_join(gsk::LineJoin::Round);
        stroke.set_line_cap(gsk::LineCap::Round);
        snapshot.append_stroke(&path, &stroke, &rgba(self.color));
        snapshot.to_node()
    }

    /// The picture of it that goes over a part of one of `size` pixels.
    fn file(self, (across, down): (f64, f64), size: (u32, u32)) -> Option<PathBuf> {
        let side = |share: f64, all: u32| (share * f64::from(all)).round().max(1.0) as u32;
        let pixels = (side(across, size.0), side(down, size.1));
        let short = size.0.min(size.1);
        let look = format!("{self:?} {pixels:?} {short}");
        kept(&[look.as_bytes()], || self.drawn(pixels, short))
    }
}

impl OnTop {
    /// It over a picture of `size` pixels.
    pub(crate) fn overlay(&self, size: (u32, u32)) -> Option<Overlay> {
        let [left, top, width, height] = self.place;
        let (path, kind) = match &self.kind {
            OnTopKind::Photo { path } => (path.clone(), OverlayKind::Photo),
            OnTopKind::Video { path, from, volume } => {
                let (from, volume) = (*from, *volume);
                (path.clone(), OverlayKind::Video { from, volume })
            }
            OnTopKind::Mark(mark) => (mark.file((width, height), size)?, OverlayKind::Drawn),
        };
        Some(Overlay {
            path,
            kind,
            shown: self.shown,
            left,
            top,
            width,
            height,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether anything is drawn in each ninth of a square box with it.
    fn ninths(shape: MarkShape) -> [bool; 9] {
        let mark = Mark {
            shape,
            color: [255, 0, 0],
        };
        let texture = mark.drawn((300, 300), 1000).expect("a picture");
        let mut downloader = gdk::TextureDownloader::new(&texture);
        downloader.set_format(gdk::MemoryFormat::R8g8b8a8);
        let (bytes, row) = downloader.download_bytes();
        let alpha = |x: usize, y: usize| bytes[y * row + x * 4 + 3];
        let edge =
            (0..300).flat_map(|at| [alpha(at, 0), alpha(at, 299), alpha(0, at), alpha(299, at)]);
        assert!(edge.max() < Some(64), "{shape:?} is cut off");
        std::array::from_fn(|ninth| {
            let (left, top) = (ninth % 3 * 100, ninth / 3 * 100);
            let mut pixels = (top..top + 100).flat_map(|y| (left..left + 100).map(move |x| (x, y)));
            pixels.any(|(x, y)| alpha(x, y) > 200)
        })
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn a_mark_stays_in_its_box() {
        gtk::init().expect("GTK");
        let on = |rows: [&str; 3]| {
            let mut marks = rows.iter().flat_map(|row| row.chars());
            std::array::from_fn(|_| marks.next() == Some('#'))
        };
        for (shape, expected) in [
            (MarkShape::Circle, ["###", "#.#", "###"]),
            (MarkShape::Arrow { eighths: 0 }, ["..#", "###", "..#"]),
            (MarkShape::Arrow { eighths: 2 }, [".#.", ".#.", "###"]),
        ] {
            assert_eq!(ninths(shape), on(expected), "{shape:?}");
        }
        for eighths in 0..8 {
            ninths(MarkShape::Arrow { eighths });
        }
    }
}
