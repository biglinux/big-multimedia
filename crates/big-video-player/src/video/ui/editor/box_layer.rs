//! Boxes on the picture: over what is hidden there, which mpv draws, or with a
//! photo, a video or a mark in them. A press chooses the one above the others; dragging
//! puts the chosen one elsewhere, whatever is over it, and its edges make it
//! larger. The choices beside the picture do the same from the keyboard.

use std::cell::{Cell, OnceCell, RefCell};

use big_video_converter::Mark;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk};

use super::crop::{Grip, Pull};

/// How far from an edge it can still be held, in points.
const REACH: f64 = 12.0;
/// How far the hand goes before a press is a drag, in points.
const STILL: f64 = 4.0;
const CORNER_SIZE: f64 = 16.0;
/// How near to the middle or to an edge of the picture a box stays there, in
/// points.
const HOLD: f64 = 8.0;
/// The least side of a box, as a part of that of the picture.
pub(super) const LEAST_SIDE: f64 = 0.02;

/// Left, top, width and height, in parts of the sides of the picture in sight.
pub(super) type Part = [f64; 4];

/// What is in a box.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Face {
    /// It is over what mpv hides.
    Hiding,
    /// It fills the box, cut alike at two of its sides.
    Photo(gdk::Texture),
    Mark(Mark),
    /// A widget of [`BoxLayer::take_in`] that plays.
    Video(gtk::Widget),
    /// A photo or a video that is not there.
    Nothing,
}

/// A box in sight.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Shown {
    /// Its place among those of the clip.
    pub(super) place: usize,
    pub(super) part: Part,
    pub(super) face: Face,
}

/// What a person does to a box, named by its place among those of the clip.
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
/// Answers for a point of the picture, in points.
pub(super) type AtPoint = Box<dyn Fn(f64, f64) -> bool>;

/// The pixels of a box, and of the shorter side of the picture.
type MarkSize = ((u32, u32), u32);

/// One that is held, and where it was then.
#[derive(Clone, Copy)]
struct Held {
    place: usize,
    grip: Grip,
    from: Part,
    pressed: (f64, f64),
    /// The hand went far enough for it to follow.
    follows: bool,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct BoxLayer {
        /// Where the picture is, in parts of this widget: more than all of it
        /// where the picture goes over its edges.
        pub(super) picture: Cell<Part>,
        /// The ones in sight; the last is above the others.
        pub(super) boxes: RefCell<Vec<Shown>>,
        pub(super) chosen: Cell<Option<usize>>,
        pub(super) held: Cell<Option<Held>>,
        /// The marks in sight, drawn for boxes and a picture of so many pixels.
        pub(super) marks: RefCell<Vec<(Mark, MarkSize, gdk::Texture)>>,
        /// The widgets that boxes have in them, those out of sight as well.
        pub(super) videos: RefCell<Vec<gtk::Widget>>,
        pub(super) handled: OnceCell<OnHandled>,
        /// Whether what is chosen under this layer is there.
        pub(super) chosen_below: OnceCell<AtPoint>,
        /// Chooses what another layer has there, over this one.
        pub(super) choose_above: OnceCell<AtPoint>,
        /// Around the chosen one.
        pub(super) edge: gtk::Box,
        pub(super) corners: [gtk::Box; 4],
    }

    #[glib::object_subclass]
    impl ObjectSubclass for BoxLayer {
        const NAME: &'static str = "BigVideoBoxLayer";
        type Type = super::BoxLayer;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            class.set_css_name("box-layer");
            class.set_accessible_role(gtk::AccessibleRole::Presentation);
        }
    }

    impl ObjectImpl for BoxLayer {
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
            for video in self.videos.take() {
                video.unparent();
            }
        }
    }

    impl WidgetImpl for BoxLayer {
        /// Beside the boxes, and over what is chosen under them, a press is for
        /// what is there.
        fn contains(&self, x: f64, y: f64) -> bool {
            let is_below = || self.chosen_below.get().is_some_and(|below| below(x, y));
            self.held.get().is_some() || (self.obj().at(x, y).is_some() && !is_below())
        }

        fn size_allocate(&self, _: i32, _: i32, _: i32) {
            let place = |part: &gtk::Widget, [x, y, width, height]: [f64; 4]| {
                // Without this GTK warns that its size was never asked for.
                let _ = part.measure(gtk::Orientation::Horizontal, -1);
                let pixels = |length: f64| length.round() as i32;
                let place =
                    gtk::Allocation::new(pixels(x), pixels(y), pixels(width), pixels(height));
                part.size_allocate(&place, -1);
            };
            for shown in &*self.boxes.borrow() {
                if let Face::Video(video) = &shown.face {
                    place(video, self.obj().drawn(shown.part));
                }
            }
            let Some([left, top, width, height]) = self.obj().chosen() else {
                return;
            };
            place(self.edge.upcast_ref(), [left, top, width, height]);
            let ends = [left, left + width];
            let points = ends.into_iter().flat_map(|x| [(x, top), (x, top + height)]);
            for (corner, (x, y)) in self.corners.iter().zip(points) {
                let (x, y) = (x - CORNER_SIZE / 2.0, y - CORNER_SIZE / 2.0);
                place(corner.upcast_ref(), [x, y, CORNER_SIZE, CORNER_SIZE]);
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let layer = self.obj();
            let before = self.marks.take();
            for shown in &*self.boxes.borrow() {
                let part = layer.drawn(shown.part);
                match &shown.face {
                    Face::Hiding => {}
                    Face::Nothing => {
                        snapshot.append_color(&gdk::RGBA::new(0.0, 0.0, 0.0, 0.6), &rect(part));
                    }
                    Face::Photo(photo) => fill(snapshot, photo, part),
                    Face::Video(video) => layer.snapshot_child(video, snapshot),
                    Face::Mark(mark) => {
                        let size = layer.mark_size(part);
                        let known = before.iter().find(|(of, at, _)| (of, *at) == (mark, size));
                        let texture = known.map(|(.., texture)| texture.clone());
                        if let Some(texture) = texture.or_else(|| mark.drawn(size.0, size.1)) {
                            snapshot.append_texture(&texture, &rect(part));
                            self.marks.borrow_mut().push((*mark, size, texture));
                        }
                    }
                }
            }
            for part in std::iter::once(&self.edge).chain(&self.corners) {
                layer.snapshot_child(part, snapshot);
            }
        }
    }
}

glib::wrapper! {
    pub struct BoxLayer(ObjectSubclass<imp::BoxLayer>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl BoxLayer {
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

    /// Leave a press to what `chosen_below` finds.
    pub(super) fn yield_to(&self, chosen_below: impl Fn(f64, f64) -> bool + 'static) {
        let _ = self.imp().chosen_below.set(Box::new(chosen_below));
    }

    /// Have a press that drags nothing try `choose_above` first.
    pub(super) fn ask_above(&self, choose_above: impl Fn(f64, f64) -> bool + 'static) {
        let _ = self.imp().choose_above.set(Box::new(choose_above));
    }

    pub(super) fn is_chosen_at(&self, x: f64, y: f64) -> bool {
        let chosen = self.imp().chosen.get();
        chosen.is_some() && self.at(x, y).map(|(place, _)| place) == chosen
    }

    /// Choose the box above the others at this point. Returns whether one is
    /// there.
    pub(super) fn choose_at(&self, x: f64, y: f64) -> bool {
        let found = self.top_at(x, y);
        if let Some(place) = found {
            self.tell(Handled::Chosen(place));
        }
        found.is_some()
    }

    /// Have the picture be here, in parts of this widget.
    pub(super) fn place(&self, picture: Part) {
        if self.imp().picture.replace(picture) != picture {
            self.boxes_changed();
        }
    }

    fn boxes_changed(&self) {
        self.queue_allocate();
        self.queue_draw();
    }

    /// Have these in the layer, out of sight until a box shows them.
    pub(super) fn take_in(&self, videos: Vec<gtk::Widget>) {
        let before = self.imp().videos.replace(videos.clone());
        for gone in before.iter().filter(|video| !videos.contains(video)) {
            let shows_it = |shown: &Shown| matches!(&shown.face, Face::Video(of) if of == gone);
            self.imp()
                .boxes
                .borrow_mut()
                .retain(|shown| !shows_it(shown));
            gone.unparent();
        }
        for new in videos.iter().filter(|video| !before.contains(video)) {
            new.set_can_target(false);
            new.set_child_visible(false);
            new.set_parent(self);
            // What it shows is made ready then.
            if self.is_realized() {
                new.realize();
            }
        }
    }

    /// Show these, with the one at `chosen` framed.
    pub(super) fn show(&self, boxes: Vec<Shown>, chosen: Option<usize>) {
        let imp = self.imp();
        // What is dragged is where the hand is.
        if imp.held.get().is_some_and(|held| held.follows) {
            return;
        }
        let is_framed = boxes.iter().any(|shown| Some(shown.place) == chosen);
        if imp.chosen.replace(chosen) != chosen || *imp.boxes.borrow() != boxes {
            for video in &*imp.videos.borrow() {
                let is_here = |shown: &Shown| matches!(&shown.face, Face::Video(of) if of == video);
                video.set_child_visible(boxes.iter().any(is_here));
            }
            imp.boxes.replace(boxes);
            self.boxes_changed();
        }
        for part in std::iter::once(&imp.edge).chain(&imp.corners) {
            part.set_visible(is_framed);
        }
    }

    #[cfg(test)]
    pub(super) fn boxes(&self) -> Vec<Shown> {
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

    fn mark_size(&self, [_, _, width, height]: [f64; 4]) -> MarkSize {
        let pixels = |points: f64| (points * f64::from(self.scale_factor())).round() as u32;
        let (across, down) = self.size();
        (
            (pixels(width).max(1), pixels(height).max(1)),
            pixels(across.min(down)),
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
        let found = boxes.iter().find(|shown| shown.place == place);
        found.map(|shown| shown.part)
    }

    /// Where the chosen one is drawn, if it is in sight.
    fn chosen(&self) -> Option<[f64; 4]> {
        let part = self.part_of(self.imp().chosen.get()?)?;
        Some(self.drawn(part))
    }

    /// The box at this point and what is held of it: the chosen one, by an edge
    /// or by all of it, or else the one above the others.
    fn at(&self, x: f64, y: f64) -> Option<(usize, Grip)> {
        let chosen = self.imp().chosen.get().zip(self.chosen());
        let chosen = chosen.and_then(|(place, drawn)| {
            // A small one is still held by its middle.
            let reach = REACH.min(drawn[2].min(drawn[3]) / 4.0);
            Some((place, Grip::at((x, y), drawn, reach, true)?))
        });
        chosen.or_else(|| Some((self.top_at(x, y)?, Grip::INSIDE)))
    }

    fn top_at(&self, x: f64, y: f64) -> Option<usize> {
        let boxes = self.imp().boxes.try_borrow().ok()?;
        let is_here = |shown: &&Shown| {
            let [left, top, width, height] = self.drawn(shown.part);
            (left..left + width).contains(&x) && (top..top + height).contains(&y)
        };
        boxes.iter().rev().find(is_here).map(|shown| shown.place)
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
            pressed: (x, y),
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
        let parts = |x: f64, y: f64| (x / across.max(1.0), y / down.max(1.0));
        let mut boxes = imp.boxes.borrow_mut();
        let found = boxes.iter_mut().find(|shown| shown.place == held.place)?;
        found.part = if found.face == Face::Hiding {
            dragged(held.from, held.grip, parts(x, y))
        } else if held.grip == Grip::INSIDE {
            let part = dragged(held.from, held.grip, parts(x, y));
            settled(part, parts(HOLD, HOLD))
        } else {
            pulled_alike(held.from, held.grip, parts(x, y))
        };
        self.boxes_changed();
        Some(found.part)
    }

    fn let_go(&self, x: f64, y: f64) {
        let part = self.drag_to(x, y);
        let imp = self.imp();
        imp.edge.remove_css_class("held");
        let Some(held) = imp.held.take() else {
            return;
        };
        match part {
            Some(part) if held.grip == Grip::INSIDE => self.tell(Handled::Moved(held.place, part)),
            Some(part) => self.tell(Handled::Resized(held.place, part)),
            None => {
                let (x, y) = held.pressed;
                let above = imp.choose_above.get();
                if !above.is_some_and(|choose| choose(x, y)) {
                    self.choose_at(x, y);
                }
            }
        }
    }
}

fn rect([left, top, width, height]: [f64; 4]) -> graphene::Rect {
    graphene::Rect::new(left as f32, top as f32, width as f32, height as f32)
}

/// Fill `part` with `photo`, cut alike at two of its sides.
fn fill(snapshot: &gtk::Snapshot, photo: &gdk::Texture, part: [f64; 4]) {
    let [left, top, width, height] = part;
    let sides = (f64::from(photo.width()), f64::from(photo.height()));
    let scale = (width / sides.0).max(height / sides.1);
    let (across, down) = (sides.0 * scale, sides.1 * scale);
    let first = (left + (width - across) / 2.0, top + (height - down) / 2.0);
    snapshot.push_clip(&rect(part));
    snapshot.append_scaled_texture(
        photo,
        gsk::ScalingFilter::Trilinear,
        &rect([first.0, first.1, across, down]),
    );
    snapshot.pop();
}

/// `part` with its middle in that of the picture, or its edge on one of it,
/// where it is no farther than `hold` from there.
fn settled([left, top, width, height]: Part, hold: (f64, f64)) -> Part {
    let near = |start: f64, length: f64, hold: f64| {
        let places = [(1.0 - length) / 2.0, 0.0, 1.0 - length];
        let far = |place: &f64| (place - start).abs();
        let near = places.into_iter().filter(|place| far(place) <= hold);
        near.min_by(|one, other| far(one).total_cmp(&far(other)))
            .unwrap_or(start)
    };
    [
        near(left, width, hold.0),
        near(top, height, hold.1),
        width,
        height,
    ]
}

/// [`dragged`] by an edge or a corner. A corner keeps the shape of the box.
fn pulled_alike(part: Part, grip: Grip, by: (f64, f64)) -> Part {
    let [left, top, width, height] = part;
    let [_, _, across, down] = dragged(part, grip, by);
    if grip.across == Pull::Nothing || grip.down == Pull::Nothing {
        return dragged(part, grip, by);
    }
    let room = |pull: Pull, start: f64, length: f64| {
        if pull == Pull::Start {
            start + length - start.min(0.0)
        } else {
            (start + length).max(1.0) - start
        }
    };
    let scale = (across / width)
        .max(down / height)
        .min(room(grip.across, left, width) / width)
        .min(room(grip.down, top, height) / height)
        .max(LEAST_SIDE / width.min(height));
    let side = |pull: Pull, start: f64, length: f64| {
        let scaled = length * scale;
        if pull == Pull::Start {
            (start + length - scaled, scaled)
        } else {
            (start, scaled)
        }
    };
    let (left, width) = side(grip.across, left, width);
    let (top, height) = side(grip.down, top, height);
    [left, top, width, height]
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

    fn is_near(to: Part, expected: Part) -> bool {
        to.iter()
            .zip(expected)
            .all(|(to, so)| (to - so).abs() < 1e-9)
    }

    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn a_video_leaves_with_its_box() {
        gtk::init().expect("GTK");
        let layer = BoxLayer::new(|_| {});
        let video = gtk::Label::new(None).upcast::<gtk::Widget>();
        let shown = Shown {
            place: 0,
            part: [0.0, 0.0, 1.0, 1.0],
            face: Face::Video(video.clone()),
        };
        layer.take_in(vec![video.clone()]);
        layer.show(vec![shown], None);
        layer.take_in(Vec::new());
        assert!(video.parent().is_none());
        assert!(layer.boxes().is_empty());
    }

    #[test]
    fn a_corner_keeps_the_shape() {
        let from = [0.25, 0.5, 0.25, 0.125];
        let corner = |across: Pull, down: Pull| Grip { across, down };
        for (grip, by, expected) in [
            (
                corner(Pull::End, Pull::End),
                (0.25, 0.0),
                [0.25, 0.5, 0.5, 0.25],
            ),
            (
                corner(Pull::Start, Pull::Start),
                (0.0, -0.125),
                [0.0, 0.375, 0.5, 0.25],
            ),
            // The edge of the picture ends it on both sides.
            (
                corner(Pull::Start, Pull::End),
                (-9.0, 0.0),
                [0.0, 0.5, 0.5, 0.25],
            ),
            (Grip::RIGHT, (0.25, 9.0), [0.25, 0.5, 0.5, 0.125]),
        ] {
            let to = pulled_alike(from, grip, by);
            assert!(is_near(to, expected), "{grip:?} by {by:?}: {to:?}");
        }
    }

    #[test]
    fn a_box_settles_in_the_middle_and_at_the_edges() {
        let hold = (0.02, 0.04);
        for (from, expected) in [
            ([0.36, 0.53, 0.25, 0.25], [0.375, 0.53, 0.25, 0.25]),
            ([-0.01, 0.78, 0.25, 0.25], [0.0, 0.75, 0.25, 0.25]),
            ([0.1, 0.1, 0.25, 0.25], [0.1, 0.1, 0.25, 0.25]),
        ] {
            assert!(is_near(settled(from, hold), expected), "{from:?}");
        }
    }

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
            assert!(is_near(to, expected), "{grip:?} by {by:?}: {to:?}");
        }
        // One edge is already outside of the picture, and stays there.
        let outside = [-0.5, 0.5, 1.0, 0.25];
        assert_eq!(dragged(outside, Grip::LEFT, (-0.25, 0.0)), outside);
    }
}
