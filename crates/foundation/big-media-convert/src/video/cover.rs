//! Hiding a part of a picture, such as a face or an address, for a time.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use super::Crop;
use super::overlay::{Moment, SAME, Under, enabled, moments};
use super::source::Range;
use crate::error::Result;
use crate::filters::invalid;
use crate::media::Cut;

/// How far outside of the picture a cover may be, in sides of it.
const MOST: f64 = 4.0;

/// A box that hides what is under it, before anything is laid over the picture.
/// It stays over the same thing however the picture is then cropped and turned.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cover {
    /// Whether what it hides becomes a blur instead of black.
    pub is_blur: bool,
    /// When it is there, in seconds of the clip before anything is cut out of it.
    pub shown: Cut,
    /// Its width, as a part of that of the picture as its file has it, upright.
    pub width: f64,
    /// Its height, as a part of that of the same picture.
    pub height: f64,
    /// Where it is, in order of time. It goes from each place to the next, and
    /// before the first and after the last it stays.
    pub places: Vec<Place>,
}

/// Where a [`Cover`] is at a moment.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Place {
    /// The moment, in seconds of the clip before anything is cut out of it.
    pub second: f64,
    /// Where its left edge is, as a part of the width of the picture.
    pub left: f64,
    /// Where its top edge is, as a part of the height.
    pub top: f64,
}

/// What a picture with covers shows of that of its file.
#[derive(Debug, Clone, Copy)]
pub(super) struct Area {
    /// The part of it that is left.
    pub(super) crop: Crop,
    /// Width and height of the whole.
    pub(super) of: (u32, u32),
}

impl Area {
    /// All of a picture of this size.
    pub(super) const fn whole((width, height): (u32, u32)) -> Self {
        Self {
            crop: Crop {
                left: 0,
                top: 0,
                width,
                height,
            },
            of: (width, height),
        }
    }
}

/// One direction of a cover, in pixels of the picture it is on.
#[derive(Clone, Copy)]
struct Side {
    /// How long the cover is.
    length: f64,
    /// How much of that is hidden at once: no more than there is.
    hidden: f64,
    /// Takes a part of the picture of the file to pixels.
    scale: f64,
    /// How many of them were cropped away before the first.
    before: f64,
}

impl Side {
    fn new(length: f64, start: u32, kept: u32, of: u32, size: u32) -> Self {
        let size = f64::from(size);
        let scale = f64::from(of) * size / f64::from(kept);
        // Pixels come in pairs, and the one that starts it may be the second.
        let length = (length * scale / 2.0).ceil() * 2.0 + 2.0;
        Self {
            length,
            hidden: length.min((size / 2.0).floor() * 2.0).max(2.0),
            scale,
            before: f64::from(start) * size / f64::from(kept),
        }
    }

    fn pixels(self, place: f64) -> f64 {
        place * self.scale - self.before
    }

    /// FFmpeg's expression for where it starts at each time `t`.
    fn start(self, cover: &Cover, moments: &[Moment], place: fn(&Place) -> f64) -> String {
        let start = match cover.places.as_slice() {
            [one] => format!("{:.3}", self.pixels(place(one))),
            places => self.way(places, moments, place),
        };
        // One larger than the picture hides the part of it that is in sight.
        let start = if self.hidden < self.length {
            format!("max({start},min(0,{start}+{}))", self.length - self.hidden)
        } else {
            start
        };
        format!("2*floor(({start})/2)")
    }

    /// The sum of its way between each two `places`, of which one at a time is
    /// not 0.
    fn way(self, places: &[Place], moments: &[Moment], place: fn(&Place) -> f64) -> String {
        let first = places
            .first()
            .map(|first| (f64::NEG_INFINITY, first, first));
        let last = places.last().map(|last| (last.second, last, last));
        let between = places
            .windows(2)
            .filter_map(|pair| Some((pair.first()?.second, pair.first()?, pair.last()?)));
        let steps: Vec<_> = first.into_iter().chain(between).chain(last).collect();
        let mut way = String::from("0");
        for Moment { made, from } in moments {
            let later = made.start - from;
            for (at, (since, one, other)) in steps.iter().enumerate() {
                let until = match at {
                    0 => one.second,
                    _ if at + 1 == steps.len() => f64::INFINITY,
                    _ => other.second,
                };
                let start = (since + later).max(made.start);
                let stop = (until + later).min(made.stop);
                if start >= stop {
                    continue;
                }
                let (begin, end) = (self.pixels(place(one)), self.pixels(place(other)));
                let seconds = other.second - one.second;
                let speed = if seconds > 0.0 {
                    (end - begin) / seconds
                } else {
                    0.0
                };
                let _ = write!(
                    way,
                    "+gte(t,{start:.6})*lt(t,{stop:.6})*({begin:.3}+{speed:.6}*(t-({:.6})))",
                    one.second + later
                );
            }
        }
        way
    }
}

impl Cover {
    /// Where its left and top edges are at this `second` of the clip, before
    /// anything is cut out of that.
    #[must_use]
    pub fn at(&self, second: f64) -> (f64, f64) {
        let next = self.places.partition_point(|place| place.second <= second);
        let before = next.checked_sub(1).and_then(|last| self.places.get(last));
        match (before, self.places.get(next)) {
            (Some(one), Some(other)) => {
                let share = (second - one.second) / (other.second - one.second);
                let between = |one: f64, other: f64| one + (other - one) * share;
                (between(one.left, other.left), between(one.top, other.top))
            }
            (Some(only), None) | (None, Some(only)) => (only.left, only.top),
            (None, None) => (0.0, 0.0),
        }
    }

    pub(super) fn check(&self) -> Result<()> {
        let is_place = |share: f64| (-MOST..=MOST).contains(&share);
        let is_side = |share: f64| share > 0.0 && share <= MOST;
        let is_valid = self.shown.is_valid()
            && is_side(self.width)
            && is_side(self.height)
            && !self.places.is_empty()
            && self.places.iter().all(|place| {
                place.second.is_finite() && is_place(place.left) && is_place(place.top)
            })
            && self
                .places
                .is_sorted_by(|one, other| one.second < other.second);
        if is_valid { Ok(()) } else { Err(invalid()) }
    }

    /// The filters that hide what is under it in `[bare]`, during `moments`.
    fn filter(&self, number: usize, under: &Under<'_>, area: &Area, moments: &[Moment]) -> String {
        let (
            Crop {
                left,
                top,
                width,
                height,
            },
            of,
        ) = (area.crop, area.of);
        let across = Side::new(self.width, left, width, of.0, under.size.0);
        let down = Side::new(self.height, top, height, of.1, under.size.1);
        let x = across.start(self, moments, |place| place.left);
        let y = down.start(self, moments, |place| place.top);
        let (wide, high) = (across.hidden, down.hidden);
        let hide = if self.is_blur {
            // Of so few points that no letter is left to read in them.
            let point = (wide.min(high) / 4.0)
                .max(f64::from(under.size.0.min(under.size.1)) / 40.0)
                .max(2.0);
            let points = |length: f64| (length / point).ceil().max(2.0);
            format!(
                "scale={}:{}:flags=area,scale={wide}:{high}:flags=bilinear",
                points(wide),
                points(high)
            )
        } else {
            "drawbox=thickness=fill".to_owned()
        };
        format!(
            "split[bare{number}][seen{number}];[seen{number}]crop={wide}:{high}:'{x}':'{y}',{hide}\
             [hidden{number}];[bare{number}][hidden{number}]overlay='{x}':'{y}':format={}:\
             enable='{}'",
            under.together().1,
            enabled(moments)
        )
    }
}

/// The filters that hide what is under `covers` on a picture that shows `area`
/// during `parts` of its clip, or all of it. `None` where it shows no moment
/// that has any.
pub(super) fn hidden(
    covers: &[Cover],
    under: &Under<'_>,
    area: &Area,
    parts: &[Cut],
) -> Option<String> {
    let filters = filters(covers, under, area, parts)?;
    Some(format!("{},{filters}", under.ready()))
}

/// Whether any of `covers` is there for only some of the time that `parts` of
/// its clip last.
pub(super) fn come_and_go(covers: &[Cover], parts: &[Cut]) -> bool {
    let whole: f64 = parts.iter().map(|part| part.seconds()).sum();
    covers.iter().any(|cover| {
        let moments = moments(cover.shown, parts);
        let shown: f64 = moments.iter().map(|moment| moment.made.seconds()).sum();
        !moments.is_empty() && shown < whole - SAME
    })
}

/// The filters by which a player hides what is under `covers` as the new video
/// will: on the whole picture, of `size` and made of what FFmpeg calls `pixels`.
#[must_use]
pub fn cover_filters(covers: &[Cover], size: (u32, u32), pixels: &str) -> Option<String> {
    let is_any = |parts: [&str; 3]| parts.iter().any(|part| pixels.contains(part));
    let (pixels, or) = if is_any(["rgb", "bgr", "gbr"]) {
        ("gbrp", "|gbrap")
    } else if is_any(["10", "12", "16"]) {
        ("yuv420p10le", "")
    } else {
        ("yuv420p", "")
    };
    let under = Under {
        size,
        pixels,
        matrix: "",
        is_limited: false,
        range: Range::Standard,
    };
    let filters = filters(covers, &under, &Area::whole(size), &[])?;
    Some(format!("format={pixels}{or},{filters}"))
}

fn filters(covers: &[Cover], under: &Under<'_>, area: &Area, parts: &[Cut]) -> Option<String> {
    let filters: Vec<_> = covers
        .iter()
        .enumerate()
        .filter_map(|(number, cover)| {
            let moments = moments(cover.shown, parts);
            (!moments.is_empty()).then(|| cover.filter(number, under, area, &moments))
        })
        .collect();
    (!filters.is_empty()).then(|| filters.join(","))
}
