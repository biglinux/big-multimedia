//! Small pictures of the video along a stretch of time, for the editor's row.

use std::collections::BTreeMap;

use big_media_convert::{Crop, Turn};
use big_media_runtime::player::thumbnail::StripFrame;
use big_video_converter::{Edits, changed_size, still};
use gtk::prelude::*;
use gtk::{gdk, graphene};

/// Pictures kept, nearest the shown stretch first.
const MOST_KEPT: usize = 120;

fn key(time: f64) -> i64 {
    (time * 1000.0).round() as i64
}

struct Picture {
    texture: gdk::Texture,
    /// The frame at its time, not the key frame before it.
    is_exact: bool,
}

/// How the pictures of a file are shown, which has them `size` large.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Changed {
    size: (u32, u32),
    crop: Option<Crop>,
    /// With whether it is mirrored.
    turn: (Turn, bool),
}

impl Changed {
    pub(in crate::video::ui) fn by(edits: &Edits, size: (u32, u32)) -> Self {
        Self {
            size,
            crop: edits.crop,
            turn: (edits.turn, edits.is_mirrored),
        }
    }

    /// Whether they differ from the file's.
    pub(in crate::video::ui) fn is_any(&self) -> bool {
        self.crop.is_some() || self.turn != (Turn::None, false)
    }

    /// The width of what is shown over the height.
    pub(in crate::video::ui) fn aspect(&self) -> f64 {
        let (width, height) = changed_size(self.size, self.crop, self.turn.0);
        f64::from(width) / f64::from(height.max(1))
    }

    pub(in crate::video::ui) fn picture(&self, texture: &gdk::Texture) -> Option<gdk::Paintable> {
        still(texture, self.size, self.crop, self.turn)
    }
}

/// The pictures of one file by their time.
#[derive(Default)]
pub(in crate::video::ui) struct Shelf(BTreeMap<i64, Picture>);

impl Shelf {
    /// Those of `times` that it lacks, or has only near their time where they
    /// have to be `exact`.
    pub(in crate::video::ui) fn missing(
        &self,
        times: impl Iterator<Item = f64>,
        exact: bool,
    ) -> Vec<f64> {
        times
            .filter(|time| {
                let picture = self.0.get(&key(*time));
                picture.is_none_or(|picture| exact && !picture.is_exact)
            })
            .collect()
    }

    /// Keep `frame`, in place of the one farthest from `center` where there are
    /// too many. Returns its width over its height.
    pub(in crate::video::ui) fn keep(&mut self, frame: StripFrame, center: f64) -> f64 {
        let (at, is_exact) = (key(frame.time), frame.exact);
        let texture = frame.into_texture();
        let aspect = f64::from(texture.width()) / f64::from(texture.height());
        self.0.insert(
            at,
            Picture {
                texture: texture.upcast(),
                is_exact,
            },
        );
        if self.0.len() > MOST_KEPT {
            let center = key(center);
            let farthest = self.0.keys().copied().max_by_key(|at| (at - center).abs());
            if let Some(farthest) = farthest {
                self.0.remove(&farthest);
            }
        }
        aspect
    }

    /// The picture of `time`, or the nearest one.
    pub(in crate::video::ui) fn nearest(&self, time: f64) -> Option<&gdk::Texture> {
        let at = key(time);
        let before = self.0.range(..=at).next_back();
        let after = self.0.range(at..).next();
        let near = [before, after].into_iter().flatten();
        let (_, picture) = near.min_by_key(|(other, _)| (*other - at).abs())?;
        Some(&picture.texture)
    }
}

/// The time from `start` to `end` of a video, drawn `width` by `height`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::video::ui) struct Stretch {
    pub(in crate::video::ui) start: f64,
    pub(in crate::video::ui) end: f64,
    pub(in crate::video::ui) width: f64,
    pub(in crate::video::ui) height: f64,
    /// The video's length: no picture lies outside it.
    pub(in crate::video::ui) duration: f64,
}

/// One picture's place in a [`Stretch`], and the time it is of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::video::ui) struct Place {
    x: f64,
    /// All of a picture, which the video's end may cut short.
    width: f64,
    pub(in crate::video::ui) time: f64,
}

impl Place {
    /// Draw `picture` there, all of it: the video's end may cut its place short.
    pub(in crate::video::ui) fn draw(
        &self,
        snapshot: &gtk::Snapshot,
        picture: &gdk::Paintable,
        height: f64,
    ) {
        snapshot.save();
        snapshot.translate(&graphene::Point::new(self.x as f32, 0.0));
        // A little over the next one: no line between them.
        picture.snapshot(snapshot, self.width + 0.5, height);
        snapshot.restore();
    }
}

impl Stretch {
    pub(in crate::video::ui) fn x_of(self, time: f64) -> f64 {
        if self.end <= self.start {
            return 0.0;
        }
        (time - self.start) / (self.end - self.start) * self.width
    }

    /// Where pictures go that are `aspect` times as wide as high.
    pub(in crate::video::ui) fn places(self, aspect: f64) -> impl Iterator<Item = Place> {
        let shown = self.end - self.start;
        let is_empty = shown <= 0.0 || self.width < 1.0 || self.height < 1.0;
        let across = (self.width / (self.height.max(1.0) * aspect))
            .round()
            .max(1.0);
        let share = if is_empty { 1.0 } else { shown / across };
        let first = (self.start.max(0.0) / share).floor() as u32;
        let last = if is_empty {
            first
        } else {
            // Whole shares only, or a rounding error adds an empty one.
            (self.end.min(self.duration) / share - 1e-6).ceil().max(0.0) as u32
        };
        (first..last).map(move |index| {
            let from = f64::from(index) * share;
            let to = (from + share).min(self.duration);
            Place {
                x: self.x_of(from),
                width: self.x_of(from + share) - self.x_of(from),
                time: f64::midpoint(from, to),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const USUAL_ASPECT: f64 = 16.0 / 9.0;

    fn stretch(start: f64, end: f64) -> Stretch {
        Stretch {
            start,
            end,
            width: 1280.0,
            height: 72.0,
            duration: 100.0,
        }
    }

    /// 1280 by 72 holds ten pictures of 128 by 72.
    #[test]
    fn pictures_fill_the_whole_video() {
        let places: Vec<Place> = stretch(0.0, 100.0).places(USUAL_ASPECT).collect();
        assert_eq!(places.len(), 10);
        assert_eq!((places[0].x, places[0].time), (0.0, 5.0));
        assert_eq!((places[9].x, places[9].time), (1152.0, 95.0));
    }

    /// 1280 by 72 holds 32 upright pictures of 40.5 by 72.
    #[test]
    fn upright_pictures_stand_closer() {
        let places: Vec<Place> = stretch(0.0, 100.0).places(9.0 / 16.0).collect();
        assert_eq!((places.len(), places[1].x), (32, 40.0));
    }

    /// Moved by a second, the same pictures stand a twentieth further left.
    #[test]
    fn pictures_slide_with_the_time() {
        let times = |from: f64| -> Vec<f64> {
            stretch(from, from + 20.0)
                .places(USUAL_ASPECT)
                .map(|place| place.time)
                .collect()
        };
        assert_eq!(times(40.0).len(), 10);
        assert_eq!(times(41.0)[..10], times(40.0)[..]);
        assert_eq!(
            stretch(41.0, 61.0).places(USUAL_ASPECT).next().unwrap().x,
            -64.0
        );
    }

    #[test]
    fn no_picture_lies_outside_the_video() {
        let before = stretch(-10.0, 10.0).places(USUAL_ASPECT).next().unwrap();
        assert_eq!((before.x, before.time), (640.0, 1.0));
        let after = stretch(90.0, 110.0).places(USUAL_ASPECT).last().unwrap();
        assert_eq!((after.x + after.width, after.time), (640.0, 99.0));
        assert_eq!(stretch(0.0, 0.0).places(USUAL_ASPECT).count(), 0);
    }
}
