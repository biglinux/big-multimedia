//! The boxes that hide something in the picture. A press chooses one; dragging
//! puts it elsewhere, and its edges make it larger. mpv draws what they hide,
//! and the choices beside the picture do the same from the keyboard.

use std::cell::{Cell, OnceCell, RefCell};

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use super::crop::{Grip, Pull};

/// How far from an edge it can still be held, in points.
const REACH: f64 = 12.0;
/// How far the hand goes before a press is a drag, in points.
const STILL: f64 = 4.0;
const CORNER_SIZE: f64 = 16.0;
/// The least side of a box, as a part of that of the picture.
pub(super) const LEAST_SIDE: f64 = 0.02;

/// Left, top, width and height, in parts of the sides of the picture in sight.
pub(super) type Part = [f64; 4];

/// What a person does to a cover on the picture, named by its place among those
/// of the clip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Handled {
    Chosen(usize),
    /// It follows the hand from here on.
    Grasped(usize),
    /// It was put here.
    Moved(usize, Part),
    /// Its edges were.
    Resized(usize, Part),
}

type OnHandled = Box<dyn Fn(Handled)>;

/// One that is held, and where it was then.
#[derive(Clone, Copy)]
struct Held {
    place: usize,
    grip: Grip,
    from: Part,
    /// The hand went far enough for it to follow.
    follows: bool,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct CoverLayer {
        /// Where the picture is, in parts of this widget: more than all of it
        /// where the picture goes over its edges.
        pub(super) picture: Cell<Part>,
        /// The ones in sight; the last is above the others.
        pub(super) boxes: RefCell<Vec<(usize, Part)>>,
        pub(super) chosen: Cell<Option<usize>>,
        pub(super) held: Cell<Option<Held>>,
        pub(super) handled: OnceCell<OnHandled>,
        /// Around the chosen one.
        pub(super) edge: gtk::Box,
        pub(super) corners: [gtk::Box; 4],
    }

    #[glib::object_subclass]
    impl ObjectSubclass for CoverLayer {
        const NAME: &'static str = "BigVideoCoverLayer";
        type Type = super::CoverLayer;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            class.set_css_name("cover-layer");
            class.set_accessible_role(gtk::AccessibleRole::Presentation);
        }
    }

    impl ObjectImpl for CoverLayer {
        fn constructed(&self) {
            self.parent_constructed();
            let layer = self.obj();
            layer.set_overflow(gtk::Overflow::Hidden);
            self.edge.add_css_class("edge");
            for corner in &self.corners {
                corner.add_css_class("corner");
            }
            for part in std::iter::once(&self.edge).chain(&self.corners) {
                part.set_can_target(false);
                part.set_visible(false);
                part.set_parent(&*layer);
            }
        }

        fn dispose(&self) {
            for part in std::iter::once(&self.edge).chain(&self.corners) {
                part.unparent();
            }
        }
    }

    impl WidgetImpl for CoverLayer {
        /// Beside the boxes a press is for what is under them.
        fn contains(&self, x: f64, y: f64) -> bool {
            self.held.get().is_some() || self.obj().at(x, y).is_some()
        }

        fn size_allocate(&self, _: i32, _: i32, _: i32) {
            let Some([left, top, width, height]) = self.obj().chosen() else {
                return;
            };
            let place = |part: &gtk::Box, [x, y, width, height]: [f64; 4]| {
                // Without this GTK warns that its size was never asked for.
                let _ = part.measure(gtk::Orientation::Horizontal, -1);
                let pixels = |length: f64| length.round() as i32;
                let place =
                    gtk::Allocation::new(pixels(x), pixels(y), pixels(width), pixels(height));
                part.size_allocate(&place, -1);
            };
            place(&self.edge, [left, top, width, height]);
            let ends = [left, left + width];
            let points = ends.into_iter().flat_map(|x| [(x, top), (x, top + height)]);
            for (corner, (x, y)) in self.corners.iter().zip(points) {
                let (x, y) = (x - CORNER_SIZE / 2.0, y - CORNER_SIZE / 2.0);
                place(corner, [x, y, CORNER_SIZE, CORNER_SIZE]);
            }
        }
    }
}

glib::wrapper! {
    pub struct CoverLayer(ObjectSubclass<imp::CoverLayer>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl CoverLayer {
    pub(super) fn new(handled: impl Fn(Handled) + 'static) -> Self {
        let layer: Self = glib::Object::new();
        let _ = layer.imp().handled.set(Box::new(handled));
        let motion = gtk::EventControllerMotion::new();
        motion.connect_motion(|motion, x, y| {
            let layer = motion.widget().and_downcast::<Self>();
            if let Some(layer) = layer.filter(|layer| layer.imp().held.get().is_none()) {
                layer.set_cursor_from_name(layer.at(x, y).map(|(_, grip)| grip.cursor()));
            }
        });
        layer.add_controller(motion);
        let drag = gtk::GestureDrag::new();
        drag.connect_drag_begin(|drag, x, y| {
            let layer = drag.widget().and_downcast::<Self>();
            let is_held = layer.is_some_and(|layer| layer.hold(x, y));
            drag.set_state(if is_held {
                gtk::EventSequenceState::Claimed
            } else {
                gtk::EventSequenceState::Denied
            });
        });
        drag.connect_drag_update(|drag, x, y| {
            if let Some(layer) = drag.widget().and_downcast::<Self>() {
                layer.drag_to(x, y);
            }
        });
        drag.connect_drag_end(|drag, x, y| {
            if let Some(layer) = drag.widget().and_downcast::<Self>() {
                layer.let_go(x, y);
            }
        });
        layer.add_controller(drag);
        layer
    }

    /// Have the picture be here, in parts of this widget.
    pub(super) fn place(&self, picture: Part) {
        if self.imp().picture.replace(picture) != picture {
            self.queue_allocate();
        }
    }

    /// Show these, with the one at `chosen` framed.
    pub(super) fn show(&self, boxes: Vec<(usize, Part)>, chosen: Option<usize>) {
        let imp = self.imp();
        // What is dragged is where the hand is.
        if imp.held.get().is_some_and(|held| held.follows) {
            return;
        }
        let is_framed = boxes.iter().any(|(place, _)| Some(*place) == chosen);
        let before = (imp.chosen.replace(chosen), imp.boxes.replace(boxes));
        if before != (chosen, imp.boxes.borrow().clone()) {
            self.queue_allocate();
        }
        for part in std::iter::once(&imp.edge).chain(&imp.corners) {
            part.set_visible(is_framed);
        }
    }

    #[cfg(test)]
    pub(super) fn boxes(&self) -> Vec<(usize, Part)> {
        self.imp().boxes.borrow().clone()
    }

    fn tell(&self, handled: Handled) {
        if let Some(tell) = self.imp().handled.get() {
            tell(handled);
        }
    }

    /// The size of the picture, in points.
    fn size(&self) -> (f64, f64) {
        let [_, _, width, height] = self.imp().picture.get();
        (
            width * f64::from(self.width()),
            height * f64::from(self.height()),
        )
    }

    /// A box in this widget's own points.
    fn drawn(&self, [left, top, width, height]: Part) -> [f64; 4] {
        let [first, highest, ..] = self.imp().picture.get();
        let (across, down) = self.size();
        [
            first * f64::from(self.width()) + left * across,
            highest * f64::from(self.height()) + top * down,
            width * across,
            height * down,
        ]
    }

    fn part_of(&self, place: usize) -> Option<Part> {
        let boxes = self.imp().boxes.try_borrow().ok()?;
        let found = boxes.iter().find(|(of, _)| *of == place);
        found.map(|(_, part)| *part)
    }

    /// Where the chosen one is drawn, if it is in sight.
    fn chosen(&self) -> Option<[f64; 4]> {
        let part = self.part_of(self.imp().chosen.get()?)?;
        Some(self.drawn(part))
    }

    /// The box at this point and what is held of it: an edge of the chosen one,
    /// or else all of the one above the others.
    fn at(&self, x: f64, y: f64) -> Option<(usize, Grip)> {
        let edge = self.imp().chosen.get().zip(self.chosen());
        let edge = edge.and_then(|(place, drawn)| {
            // A small one is still held by its middle.
            let reach = REACH.min(drawn[2].min(drawn[3]) / 4.0);
            Some((place, Grip::at((x, y), drawn, reach, true)?))
        });
        edge.or_else(|| {
            let boxes = self.imp().boxes.try_borrow().ok()?;
            let is_here = |(_, part): &&(usize, Part)| {
                let [left, top, width, height] = self.drawn(*part);
                (left..left + width).contains(&x) && (top..top + height).contains(&y)
            };
            let found = boxes.iter().rev().find(is_here);
            found.map(|(place, _)| (*place, Grip::INSIDE))
        })
    }

    fn hold(&self, x: f64, y: f64) -> bool {
        let Some((place, grip)) = self.at(x, y) else {
            return false;
        };
        let Some(from) = self.part_of(place) else {
            return false;
        };
        self.imp().held.set(Some(Held {
            place,
            grip,
            from,
            follows: false,
        }));
        self.tell(Handled::Chosen(place));
        true
    }

    /// Put what is held this far from where it was. Returns where it is then,
    /// unless the hand is still where it pressed.
    fn drag_to(&self, x: f64, y: f64) -> Option<Part> {
        let imp = self.imp();
        let mut held = imp.held.get()?;
        if !held.follows {
            if x.hypot(y) < STILL {
                return None;
            }
            held.follows = true;
            imp.held.set(Some(held));
            imp.edge.add_css_class("held");
            self.tell(Handled::Grasped(held.place));
        }
        let (across, down) = self.size();
        let by = (x / across.max(1.0), y / down.max(1.0));
        let part = dragged(held.from, held.grip, by);
        let mut boxes = imp.boxes.borrow_mut();
        let found = boxes.iter_mut().find(|(place, _)| *place == held.place)?;
        found.1 = part;
        self.queue_allocate();
        Some(part)
    }

    fn let_go(&self, x: f64, y: f64) {
        let part = self.drag_to(x, y);
        let imp = self.imp();
        imp.edge.remove_css_class("held");
        if let (Some(held), Some(part)) = (imp.held.take(), part) {
            self.tell(if held.grip == Grip::INSIDE {
                Handled::Moved(held.place, part)
            } else {
                Handled::Resized(held.place, part)
            });
        }
    }
}

/// `part` once `grip` of it was dragged so many parts of the picture. Its
/// middle stays in the picture, and so does an edge.
fn dragged(part: Part, grip: Grip, (across, down): (f64, f64)) -> Part {
    let [left, top, width, height] = part;
    if grip == Grip::INSIDE {
        let moved = |start: f64, length: f64, by: f64| {
            let half = length / 2.0;
            (start + by + half).clamp(0.0, 1.0) - half
        };
        return [
            moved(left, width, across),
            moved(top, height, down),
            width,
            height,
        ];
    }
    let pulled = |pull: Pull, start: f64, length: f64, by: f64| {
        let end = start + length;
        match pull {
            Pull::Start => {
                let start = (start + by).max(start.min(0.0)).min(end - LEAST_SIDE);
                (start, end - start)
            }
            Pull::Nothing => (start, length),
            Pull::End => {
                let end = (end + by).min(end.max(1.0)).max(start + LEAST_SIDE);
                (start, end - start)
            }
        }
    };
    let (left, width) = pulled(grip.across, left, width, across);
    let (top, height) = pulled(grip.down, top, height, down);
    [left, top, width, height]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_keeps_the_box_in_reach() {
        let from = [0.25, 0.5, 0.25, 0.25];
        let corner = Grip {
            across: Pull::End,
            down: Pull::Start,
        };
        for (grip, by, expected) in [
            (Grip::INSIDE, (0.25, -0.25), [0.5, 0.25, 0.25, 0.25]),
            (Grip::INSIDE, (-9.0, 9.0), [-0.125, 0.875, 0.25, 0.25]),
            (Grip::LEFT, (-0.125, 9.0), [0.125, 0.5, 0.375, 0.25]),
            (corner, (9.0, -9.0), [0.25, 0.0, 0.75, 0.75]),
            (corner, (0.125, 0.125), [0.25, 0.625, 0.375, 0.125]),
            (Grip::RIGHT, (-9.0, 0.0), [0.25, 0.5, LEAST_SIDE, 0.25]),
        ] {
            let to = dragged(from, grip, by);
            let is_near = to
                .iter()
                .zip(expected)
                .all(|(to, so)| (to - so).abs() < 1e-9);
            assert!(is_near, "{grip:?} by {by:?}: {to:?}");
        }
        // One edge is already outside of the picture, and stays there.
        let outside = [-0.5, 0.5, 1.0, 0.25];
        assert_eq!(dragged(outside, Grip::LEFT, (-0.25, 0.0)), outside);
    }
}
