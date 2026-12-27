//! Where the picture is cut, in the picture as the person sees it. No GTK.

use std::ops::Sub;

use big_media_convert::{Crop, Turn, VideoSource};
use big_video_converter::Edits;

use crate::video::ui::video_shell::edits::{Frame, Rectangle, degrees_of, turned};

/// The least side of what is left of a picture, in pixels.
const LEAST_SIDE: f64 = 16.0;
/// How far apart two pictures of one shape may be, as 1080 and 1088 lines are.
const SAME_SHAPE: f64 = 0.02;

/// The whole picture as it shows, turned by its file and by the person, and
/// mirrored.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Seen {
    /// Before the person turns it.
    upright: (i64, i64),
    degrees: i64,
    is_mirrored: bool,
    /// Pixels across and down.
    pub(super) size: (i64, i64),
    /// How much wider than tall a pixel is.
    pixel: f64,
}

impl Seen {
    pub(super) fn new(
        (width, height, file_degrees): Frame,
        pixel_aspect: f64,
        turn: Turn,
        is_mirrored: bool,
    ) -> Self {
        let degrees = degrees_of(turn);
        let is_quarter = |degrees: i64| degrees.rem_euclid(180) != 0;
        let turn_size = |(across, down), is_quarter| {
            if is_quarter {
                (down, across)
            } else {
                (across, down)
            }
        };
        let upright = turn_size((width, height), is_quarter(file_degrees));
        Self {
            upright,
            degrees,
            is_mirrored,
            size: turn_size(upright, is_quarter(degrees)),
            pixel: if is_quarter(file_degrees + degrees) {
                pixel_aspect.recip()
            } else {
                pixel_aspect
            },
        }
    }

    /// The picture of `source` as `edits` turn it.
    pub(super) fn of(source: &VideoSource, edits: &Edits) -> Self {
        let (width, height) = source.size();
        Self::new(
            (width.into(), height.into(), 0),
            source.pixel_aspect(),
            edits.turn,
            edits.is_mirrored,
        )
    }

    pub(super) fn whole(&self) -> Rectangle {
        [0, 0, self.size.0, self.size.1]
    }

    /// Where `crop` shows; all of the picture without one.
    pub(super) fn shown(&self, crop: Option<Crop>) -> Rectangle {
        crop.map_or(self.whole(), |crop| {
            let sides = [crop.left, crop.top, crop.width, crop.height];
            let sides = turned(sides.map(i64::from), self.upright, self.degrees);
            self.mirrored(sides, self.size.0)
        })
    }

    /// [`Self::shown`] backwards.
    pub(super) fn crop(&self, shown: Rectangle) -> Option<Crop> {
        if shown == self.whole() {
            return None;
        }
        let sides = turned(self.mirrored(shown, self.size.0), self.size, -self.degrees);
        let [left, top, width, height] = sides.map(|side| u32::try_from(side).unwrap_or(0));
        Some(Crop {
            left,
            top,
            width,
            height,
        })
    }

    /// Where `part` of the picture of the file is in what `crop` leaves of the
    /// one that shows. Both are parts of the sides of those.
    pub(super) fn part(&self, part: [f64; 4], crop: Option<Crop>) -> [f64; 4] {
        let [left, top, across, down] = self.mirrored(turned(part, (1.0, 1.0), self.degrees), 1.0);
        let [first, highest, all_across, all_down] = self.left(crop);
        [
            (left - first) / all_across,
            (top - highest) / all_down,
            across / all_across,
            down / all_down,
        ]
    }

    /// [`Self::part`] backwards.
    pub(super) fn part_of_file(&self, part: [f64; 4], crop: Option<Crop>) -> [f64; 4] {
        let [left, top, across, down] = part;
        let [first, highest, all_across, all_down] = self.left(crop);
        let shown = [
            first + left * all_across,
            highest + top * all_down,
            across * all_across,
            down * all_down,
        ];
        turned(self.mirrored(shown, 1.0), (1.0, 1.0), -self.degrees)
    }

    /// What `crop` leaves, in parts of the sides of the whole.
    fn left(&self, crop: Option<Crop>) -> [f64; 4] {
        let [left, top, across, down] = self.shown(crop).map(|side| side as f64);
        let (all_across, all_down) = (self.size.0 as f64, self.size.1 as f64);
        [
            left / all_across,
            top / all_down,
            across / all_across,
            down / all_down,
        ]
    }

    fn mirrored<T: Copy + Sub<Output = T>>(
        &self,
        [left, top, across, down]: [T; 4],
        width: T,
    ) -> [T; 4] {
        if self.is_mirrored {
            [width - left - across, top, across, down]
        } else {
            [left, top, across, down]
        }
    }

    /// How much wider than tall `shown` is on the screen.
    pub(super) fn ratio(&self, [_, _, across, down]: Rectangle) -> f64 {
        across as f64 * self.pixel / down as f64
    }

    /// As much of the picture as has `ratio` on the screen, near the middle of
    /// `shown`. All of it lies in `borderless` if `shown` does.
    pub(super) fn shaped(
        &self,
        ratio: f64,
        [left, top, across, down]: Rectangle,
        borderless: Option<Crop>,
    ) -> Rectangle {
        let room = self.shown(borderless);
        let is_inside = left >= room[0]
            && top >= room[1]
            && left + across <= room[0] + room[2]
            && top + down <= room[1] + room[3];
        let [first, highest, all_across, all_down] = if is_inside { room } else { self.whole() };
        let ratio = ratio / self.pixel;
        let width = (all_across as f64).min(all_down as f64 * ratio);
        let (width, height) = (
            even(width, all_across as f64),
            even(width / ratio, all_down as f64),
        );
        [
            (left + (across - width) / 2).clamp(first, first + all_across - width),
            (top + (down - height) / 2).clamp(highest, highest + all_down - height),
            width,
            height,
        ]
    }

    /// The crop of this picture that is as `crop` of `other`: the same part of
    /// it, or what has the same shape there where the pictures have not.
    pub(super) fn cropped_as(&self, other: &Self, crop: Option<Crop>) -> Option<Crop> {
        crop?;
        let (all_across, all_down) = self.size;
        let along = |from: f64, share: f64, all: i64| {
            let length = (share * all as f64).max(LEAST_SIDE.min(all as f64));
            let length = even(length, all as f64);
            let start = (from * all as f64).round() as i64;
            (start.min(all - length), length)
        };
        let [left, top, across, down] = other.left(crop);
        let (left, across) = along(left, across, all_across);
        let (top, down) = along(top, down, all_down);
        let part = [left, top, across, down];
        let shape = self.ratio(self.whole()) / other.ratio(other.whole());
        self.crop(if (shape - 1.0).abs() < SAME_SHAPE {
            part
        } else {
            self.shaped(other.ratio(other.shown(crop)), part, None)
        })
    }

    /// How far to drag the side `grip` of `shown` for `taken` pixels of the
    /// picture to be left out there.
    pub(super) fn pull_to_leave_out(
        self,
        [left, top, across, down]: Rectangle,
        grip: Grip,
        taken: i64,
    ) -> (f64, f64) {
        let along = |pull: Pull, start: i64, length: i64, all: i64| match pull {
            Pull::Start => (taken - start) as f64,
            Pull::Nothing => 0.0,
            Pull::End => (all - start - length - taken) as f64,
        };
        (
            along(grip.across, left, across, self.size.0),
            along(grip.down, top, down, self.size.1),
        )
    }

    /// `shown` once `grip` of it was dragged this far, in pixels. A corner
    /// keeps `ratio`, where there is one.
    pub(super) fn dragged(
        &self,
        shown: Rectangle,
        grip: Grip,
        (across, down): (f64, f64),
        ratio: Option<f64>,
    ) -> Rectangle {
        let [left, top, width, height] = shown;
        let (all_across, all_down) = self.size;
        if grip == Grip::INSIDE {
            let moved = |start: i64, by: f64, most: i64| (start + by.round() as i64).clamp(0, most);
            return [
                moved(left, across, all_across - width),
                moved(top, down, all_down - height),
                width,
                height,
            ];
        }
        let (wanted_width, most_width) = grip.across.pulled(left, width, all_across, across);
        let (wanted_height, most_height) = grip.down.pulled(top, height, all_down, down);
        let (new_width, new_height) = if let Some(ratio) = ratio {
            let ratio = ratio / self.pixel;
            let most = most_width.min(most_height * ratio);
            let least = LEAST_SIDE.max(LEAST_SIDE * ratio).min(most);
            let width = wanted_width.max(wanted_height * ratio).clamp(least, most);
            (width, width / ratio)
        } else {
            (
                wanted_width.clamp(LEAST_SIDE.min(most_width), most_width),
                wanted_height.clamp(LEAST_SIDE.min(most_height), most_height),
            )
        };
        let (new_width, new_height) = (even(new_width, most_width), even(new_height, most_height));
        [
            grip.across.start(left, width, new_width),
            grip.down.start(top, height, new_height),
            new_width,
            new_height,
        ]
    }
}

/// `side` as the converter can make it, an even count of pixels, unless it is
/// all there is room for.
fn even(side: f64, room: f64) -> i64 {
    let whole = side.round() as i64;
    if side >= room {
        whole
    } else {
        whole - whole % 2
    }
}

/// What is pulled of a rectangle in one direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pull {
    Start,
    Nothing,
    End,
}

impl Pull {
    /// The length wanted once it was pulled `by`, and the most there is room
    /// for, of what is `length` from `start` in a picture of `all`.
    fn pulled(self, start: i64, length: i64, all: i64, by: f64) -> (f64, f64) {
        let wanted = length as f64;
        match self {
            Self::Start => (wanted - by, (start + length) as f64),
            Self::Nothing => (wanted, wanted),
            Self::End => (wanted + by, (all - start) as f64),
        }
    }

    /// Where it starts once it is `now` instead of `length` long.
    fn start(self, start: i64, length: i64, now: i64) -> i64 {
        match self {
            Self::Start => start + length - now,
            Self::Nothing | Self::End => start,
        }
    }
}

/// What a person holds of the frame: a corner, a side, or all of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Grip {
    pub(super) across: Pull,
    pub(super) down: Pull,
}

impl Grip {
    pub(super) const INSIDE: Self = Self {
        across: Pull::Nothing,
        down: Pull::Nothing,
    };
    pub(super) const TOP: Self = Self {
        across: Pull::Nothing,
        down: Pull::Start,
    };
    pub(super) const BOTTOM: Self = Self {
        across: Pull::Nothing,
        down: Pull::End,
    };
    pub(super) const LEFT: Self = Self {
        across: Pull::Start,
        down: Pull::Nothing,
    };
    pub(super) const RIGHT: Self = Self {
        across: Pull::End,
        down: Pull::Nothing,
    };

    pub(super) fn is_corner(self) -> bool {
        self.across != Pull::Nothing && self.down != Pull::Nothing
    }

    /// The nearest of what is within `reach` of (`x`, `y`) on a frame drawn at
    /// `left`, `top` of `width` by `height`. Sides count only `with_sides`.
    pub(super) fn at(
        (x, y): (f64, f64),
        [left, top, width, height]: [f64; 4],
        reach: f64,
        with_sides: bool,
    ) -> Option<Self> {
        let pull = |at: f64, start: f64, length: f64| {
            let (from_start, from_end) = ((at - start).abs(), (at - start - length).abs());
            if from_start.min(from_end) > reach {
                Pull::Nothing
            } else if from_start < from_end {
                Pull::Start
            } else {
                Pull::End
            }
        };
        let is_between = |at: f64, start: f64, length: f64| {
            (start - reach..=start + length + reach).contains(&at)
        };
        if !is_between(x, left, width) || !is_between(y, top, height) {
            return None;
        }
        let grip = Self {
            across: pull(x, left, width),
            down: pull(y, top, height),
        };
        if grip.is_corner() || with_sides {
            return Some(grip);
        }
        let is_inside = |at: f64, start: f64, length: f64| (start..=start + length).contains(&at);
        (is_inside(x, left, width) && is_inside(y, top, height)).then_some(Self::INSIDE)
    }

    /// Names the side in the steps to go back.
    pub(super) fn level(self) -> Option<&'static str> {
        match (self.across, self.down) {
            (Pull::Start, Pull::Nothing) => Some("crop left"),
            (Pull::End, Pull::Nothing) => Some("crop right"),
            (Pull::Nothing, Pull::Start) => Some("crop top"),
            (Pull::Nothing, Pull::End) => Some("crop bottom"),
            _ => None,
        }
    }

    pub(super) fn cursor(self) -> &'static str {
        match (self.across, self.down) {
            (Pull::Nothing, Pull::Nothing) => "move",
            (Pull::Nothing, _) => "ns-resize",
            (_, Pull::Nothing) => "ew-resize",
            (Pull::Start, Pull::Start) | (Pull::End, Pull::End) => "nwse-resize",
            (Pull::Start, Pull::End) | (Pull::End, Pull::Start) => "nesw-resize",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Frame = (1920, 1080, 0);
    const CORNER: Grip = Grip {
        across: Pull::End,
        down: Pull::End,
    };

    /// A point of the picture stays the same point, however it is turned.
    #[test]
    fn a_crop_shows_where_it_is_taken() {
        let crop = Crop {
            left: 100,
            top: 40,
            width: 600,
            height: 500,
        };
        for (turn, is_mirrored, expected) in [
            (Turn::None, false, [100, 40, 600, 500]),
            (Turn::None, true, [1220, 40, 600, 500]),
            (Turn::Right, false, [540, 100, 500, 600]),
            (Turn::Right, true, [40, 100, 500, 600]),
            (Turn::Half, false, [1220, 540, 600, 500]),
            (Turn::Left, false, [40, 1220, 500, 600]),
        ] {
            let seen = Seen::new(FRAME, 1.0, turn, is_mirrored);
            assert_eq!(seen.shown(Some(crop)), expected, "{turn:?} {is_mirrored}");
            assert_eq!(seen.crop(expected), Some(crop), "{turn:?} {is_mirrored}");
            assert_eq!(seen.crop(seen.shown(None)), None);
        }
        // The file itself turns it.
        let seen = Seen::new((1920, 1080, 90), 1.0, Turn::None, false);
        assert_eq!(seen.size, (1080, 1920));
        assert_eq!(seen.shown(Some(crop)), [100, 40, 600, 500]);
    }

    #[test]
    fn another_picture_is_cropped_the_same() {
        let crop = |left, top, width, height| {
            Some(Crop {
                left,
                top,
                width,
                height,
            })
        };
        let seen = |width, height, turn| Seen::new((width, height, 0), 1.0, turn, false);
        let from = seen(1920, 1080, Turn::None);
        let tall = crop(960, 0, 608, 1080);
        for (what, other, taken, expected) in [
            (
                "smaller",
                seen(1280, 720, Turn::None),
                tall,
                crop(640, 0, 404, 720),
            ),
            // The same shape, near the same place, as large as it can be.
            (
                "upright",
                seen(1080, 1920, Turn::None),
                tall,
                crop(0, 1, 1080, 1918),
            ),
            (
                "turned",
                seen(1080, 1920, Turn::Right),
                tall,
                crop(0, 352, 1080, 608),
            ),
            (
                "tiny",
                seen(32, 18, Turn::None),
                crop(1900, 0, 20, 20),
                crop(16, 0, 16, 16),
            ),
            ("whole", seen(1280, 720, Turn::None), None, None),
        ] {
            assert_eq!(other.cropped_as(&from, taken), expected, "{what}");
        }
    }

    #[test]
    fn a_part_shows_where_it_is_taken() {
        let part = [0.125, 0.25, 0.5, 0.125];
        for (turn, is_mirrored, expected) in [
            (Turn::None, false, part),
            (Turn::None, true, [0.375, 0.25, 0.5, 0.125]),
            (Turn::Right, false, [0.625, 0.125, 0.125, 0.5]),
            (Turn::Right, true, [0.25, 0.125, 0.125, 0.5]),
            (Turn::Half, false, [0.375, 0.625, 0.5, 0.125]),
            (Turn::Left, false, [0.25, 0.375, 0.125, 0.5]),
        ] {
            let seen = Seen::new(FRAME, 1.0, turn, is_mirrored);
            assert_eq!(seen.part(part, None), expected, "{turn:?} {is_mirrored}");
            assert_eq!(seen.part_of_file(expected, None), part);
        }
        let right_half = Crop {
            left: 960,
            top: 0,
            width: 960,
            height: 1080,
        };
        let seen = Seen::new(FRAME, 1.0, Turn::None, false);
        let expected = [-0.75, 0.25, 1.0, 0.125];
        assert_eq!(seen.part(part, Some(right_half)), expected);
        assert_eq!(seen.part_of_file(expected, Some(right_half)), part);
    }

    #[test]
    fn a_shape_is_as_large_as_fits() {
        let seen = Seen::new(FRAME, 1.0, Turn::None, false);
        assert_eq!(seen.shaped(1.0, seen.whole(), None), [420, 0, 1080, 1080]);
        assert_eq!(seen.shaped(1.0, [0, 0, 200, 200], None), [0, 0, 1080, 1080]);
        assert_eq!(seen.shaped(16.0 / 9.0, seen.whole(), None), seen.whole());
        let borderless = Some(Crop {
            left: 0,
            top: 140,
            width: 1920,
            height: 800,
        });
        let inside = seen.shown(borderless);
        assert_eq!(seen.shaped(1.0, inside, borderless), [560, 140, 800, 800]);
        assert_eq!(
            seen.shaped(1.0, seen.whole(), borderless),
            [420, 0, 1080, 1080]
        );
        // 720×576 shown at 16:9, whose pixels are wider than tall.
        let wide = Seen::new((720, 576, 0), 64.0 / 45.0, Turn::None, false);
        assert_eq!(wide.shaped(1.0, wide.whole(), None), [158, 0, 404, 576]);
        let turned = Seen::new((720, 576, 0), 64.0 / 45.0, Turn::Right, false);
        assert!((turned.ratio(turned.whole()) - 9.0 / 16.0).abs() < 1e-9);
    }

    #[test]
    fn a_drag_stays_in_the_picture() {
        let seen = Seen::new(FRAME, 1.0, Turn::None, false);
        let from = [100, 100, 400, 200];
        let wide = Some(2.0);
        for (grip, by, ratio, expected) in [
            (Grip::INSIDE, (30.4, -50.0), None, [130, 50, 400, 200]),
            (Grip::INSIDE, (-900.0, 9000.0), wide, [0, 880, 400, 200]),
            (CORNER, (10.0, 21.0), None, [100, 100, 410, 220]),
            (CORNER, (9000.0, 9000.0), None, [100, 100, 1820, 980]),
            (CORNER, (-900.0, -900.0), None, [100, 100, 16, 16]),
            (CORNER, (100.0, 0.0), wide, [100, 100, 500, 250]),
            (CORNER, (0.0, 100.0), wide, [100, 100, 600, 300]),
            (CORNER, (9000.0, 0.0), wide, [100, 100, 1820, 910]),
            (CORNER, (-900.0, -900.0), wide, [100, 100, 32, 16]),
            (Grip::LEFT, (-60.0, 70.0), None, [40, 100, 460, 200]),
            (Grip::TOP, (-60.0, -9000.0), None, [100, 0, 400, 300]),
        ] {
            let to = seen.dragged(from, grip, by, ratio);
            assert_eq!(to, expected, "{grip:?} by {by:?}");
        }
    }

    #[test]
    fn a_side_leaves_out_what_is_asked() {
        let seen = Seen::new(FRAME, 1.0, Turn::None, false);
        let from = [100, 100, 400, 200];
        for (grip, expected) in [
            (Grip::LEFT, [50, 100, 450, 200]),
            (Grip::RIGHT, [100, 100, 1770, 200]),
            (Grip::TOP, [100, 50, 400, 250]),
            (Grip::BOTTOM, [100, 100, 400, 930]),
        ] {
            let by = seen.pull_to_leave_out(from, grip, 50);
            assert_eq!(seen.dragged(from, grip, by, None), expected, "{grip:?}");
        }
    }

    #[test]
    fn corners_come_before_sides() {
        let drawn = [100.0, 100.0, 200.0, 100.0];
        let at = |point, with_sides| Grip::at(point, drawn, 12.0, with_sides);
        assert_eq!(at((305.0, 195.0), true), Some(CORNER));
        assert_eq!(at((200.0, 105.0), true), Some(Grip::TOP));
        assert_eq!(at((200.0, 105.0), false), Some(Grip::INSIDE));
        assert_eq!(at((200.0, 95.0), false), None);
        assert_eq!(at((200.0, 150.0), true), Some(Grip::INSIDE));
        assert_eq!(at((20.0, 150.0), true), None);
    }
}
