//! Small pictures of the video along a stretch of time, for the strip of the
//! whole video and the one around an edge.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use big_media_runtime::player::thumbnail::{StripFrame, StripFrames};
use gtk::prelude::*;
use gtk::{gdk, glib, graphene};

/// Pictures kept, nearest the shown stretch first.
const MOST_KEPT: usize = 120;
/// The width over the height of a picture, until the first one came.
const USUAL_ASPECT: f64 = 16.0 / 9.0;

fn key(time: f64) -> i64 {
    (time * 1000.0).round() as i64
}

struct Picture {
    texture: gdk::Texture,
    /// The frame at its time, not the key frame before it.
    is_exact: bool,
}

/// The pictures of one file. Each stands for an equal share of the time, on a
/// grid from the video's start, so they slide with the stretch shown.
#[derive(Default)]
pub(super) struct Pictures {
    file: RefCell<Option<String>>,
    /// The width over the height of its pictures, known from the first one.
    aspect: Cell<Option<f64>>,
    /// Whether each picture has to be the frame at its time.
    is_exact: Cell<bool>,
    decoder: RefCell<Option<StripFrames>>,
    kept: RefCell<BTreeMap<i64, Picture>>,
    asked: RefCell<Vec<i64>>,
}

impl Pictures {
    /// Show the local `file`, or nothing; `arrived` gives a picture decoded
    /// for it to the owner's [`Self::keep`].
    pub(super) fn set_file(
        &self,
        file: Option<String>,
        is_exact: bool,
        arrived: impl Fn(StripFrame) + 'static,
    ) {
        if *self.file.borrow() == file {
            return;
        }
        self.is_exact.set(is_exact);
        self.aspect.set(None);
        self.kept.borrow_mut().clear();
        self.asked.borrow_mut().clear();
        // Dropped with no file to show, which ends its thread.
        self.decoder.replace(file.is_some().then(|| {
            let (sender, receiver) = async_channel::bounded::<StripFrame>(64);
            glib::spawn_future_local(async move {
                while let Ok(frame) = receiver.recv().await {
                    arrived(frame);
                }
            });
            StripFrames::new(sender)
        }));
        self.file.replace(file);
    }

    /// Keep `frame` for the `stretch` shown; `false` when it is of a file shown
    /// before.
    pub(super) fn keep(&self, frame: StripFrame, stretch: Stretch) -> bool {
        if self.file.borrow().as_deref() != Some(frame.file.as_str()) {
            return false;
        }
        let (at, is_exact) = (key(frame.time), frame.exact);
        let texture = frame.into_texture();
        if self.aspect.get().is_none() {
            let aspect = f64::from(texture.width()) / f64::from(texture.height());
            self.aspect.set(Some(aspect));
            // The first ones were asked for at the times of a usual picture.
            self.ask(stretch);
        }
        let mut kept = self.kept.borrow_mut();
        kept.insert(
            at,
            Picture {
                texture: texture.upcast(),
                is_exact,
            },
        );
        if kept.len() > MOST_KEPT {
            let center = key(f64::midpoint(stretch.start, stretch.end));
            let farthest = kept.keys().copied().max_by_key(|at| (at - center).abs());
            if let Some(farthest) = farthest {
                kept.remove(&farthest);
            }
        }
        true
    }

    fn places(&self, stretch: Stretch) -> impl Iterator<Item = Place> + use<> {
        stretch.places(self.aspect.get().unwrap_or(USUAL_ASPECT))
    }

    /// Ask for the pictures `stretch` still lacks at this size.
    pub(super) fn ask(&self, stretch: Stretch) {
        let file = self.file.borrow();
        let (Some(file), Some(decoder)) = (file.as_deref(), &*self.decoder.borrow()) else {
            return;
        };
        let is_exact = self.is_exact.get();
        let kept = self.kept.borrow();
        let missing: Vec<f64> = self
            .places(stretch)
            .map(|place| place.time)
            .filter(|time| {
                kept.get(&key(*time))
                    .is_none_or(|picture| is_exact && !picture.is_exact)
            })
            .collect();
        let keys: Vec<i64> = missing.iter().copied().map(key).collect();
        if missing.is_empty() || *self.asked.borrow() == keys {
            return;
        }
        self.asked.replace(keys);
        if is_exact {
            decoder.request_exact(file, missing);
        } else {
            decoder.request(file, missing);
        }
    }

    /// Draw `stretch` from the top left: each place has its picture, or the
    /// nearest one while it is decoded.
    pub(super) fn draw(&self, snapshot: &gtk::Snapshot, stretch: Stretch) {
        let kept = self.kept.borrow();
        for place in self.places(stretch) {
            let bounds = graphene::Rect::new(
                place.x as f32,
                0.0,
                place.width as f32 + 0.5,
                stretch.height as f32,
            );
            let at = key(place.time);
            let before = kept.range(..=at).next_back();
            let after = kept.range(at..).next();
            let nearest = [before, after]
                .into_iter()
                .flatten()
                .min_by_key(|(other, _)| (*other - at).abs());
            match nearest {
                Some((_, picture)) => snapshot.append_texture(&picture.texture, &bounds),
                None => snapshot.append_color(&gdk::RGBA::new(0.5, 0.5, 0.5, 0.2), &bounds),
            }
        }
    }
}

/// The time from `start` to `end` of a video, drawn `width` by `height`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Stretch {
    pub(super) start: f64,
    pub(super) end: f64,
    pub(super) width: f64,
    pub(super) height: f64,
    /// The video's length: no picture lies outside it.
    pub(super) duration: f64,
}

/// One picture's place in a [`Stretch`], and the time it is of.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    x: f64,
    width: f64,
    time: f64,
}

impl Stretch {
    pub(super) fn x_of(self, time: f64) -> f64 {
        if self.end <= self.start {
            return 0.0;
        }
        (time - self.start) / (self.end - self.start) * self.width
    }

    pub(super) fn time_of(self, x: f64) -> f64 {
        self.start + x * self.seconds_per_pixel()
    }

    pub(super) fn seconds_per_pixel(self) -> f64 {
        (self.end - self.start) / self.width.max(1.0)
    }

    /// Where pictures go that are `aspect` times as wide as high.
    fn places(self, aspect: f64) -> impl Iterator<Item = Place> {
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
                width: self.x_of(to) - self.x_of(from),
                time: f64::midpoint(from, to),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
