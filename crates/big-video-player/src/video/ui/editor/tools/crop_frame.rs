//! The frame over the picture: what is inside it stays. It is dragged by its
//! corners, by its sides and from inside. The numbers beside the picture do the
//! same from the keyboard.

use std::cell::{Cell, OnceCell};

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{glib, graphene};

use super::crop::{Grip, Seen};
use crate::video::ui::video_shell::edits::Rectangle;

/// How far from a corner or a side it can still be held.
const REACH: f64 = 12.0;
const CORNER_SIZE: i32 = 16;

type Changed = Box<dyn Fn(Rectangle, bool)>;

mod imp {
    use super::Cell;
    use super::Changed;
    use super::Grip;
    use super::OnceCell;
    use super::Rectangle;
    use super::Seen;
    use super::WidgetExt;
    use super::WidgetImpl;
    use super::WidgetImplExt;
    use super::glib;
    use super::graphene;
    use gtk::prelude::*;
    use gtk::subclass::prelude::*;

    #[derive(Default)]
    pub struct CropFrame {
        pub(super) seen: Cell<Option<Seen>>,
        pub(super) shown: Cell<Rectangle>,
        /// Kept while a corner is dragged; without one the sides move too.
        pub(super) ratio: Cell<Option<f64>>,
        /// What is held, and where the frame was then.
        pub(super) held: Cell<Option<(Grip, Rectangle)>>,
        pub(super) changed: OnceCell<Changed>,
        /// The edge of what stays, and its corners.
        pub(super) edge: gtk::Box,
        pub(super) corners: [gtk::Box; 4],
    }

    #[glib::object_subclass]
    impl ObjectSubclass for CropFrame {
        const NAME: &'static str = "BigVideoCropFrame";
        type Type = super::CropFrame;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            class.set_css_name("crop-frame");
            class.set_accessible_role(gtk::AccessibleRole::Presentation);
        }
    }

    impl ObjectImpl for CropFrame {
        fn constructed(&self) {
            self.parent_constructed();
            let frame = self.obj();
            self.edge.add_css_class("edge");
            self.edge.set_parent(&*frame);
            for corner in &self.corners {
                corner.add_css_class("corner");
                corner.set_parent(&*frame);
            }
        }

        fn dispose(&self) {
            self.edge.unparent();
            for corner in &self.corners {
                corner.unparent();
            }
        }
    }

    impl WidgetImpl for CropFrame {
        fn size_allocate(&self, _: i32, _: i32, _: i32) {
            let [left, top, width, height] = self.obj().drawn();
            let place = |widget: &gtk::Box, [x, y, width, height]: [f64; 4]| {
                let pixels = |length: f64| length.round() as i32;
                let (least_width, ..) = widget.measure(gtk::Orientation::Horizontal, -1);
                let (least_height, ..) = widget.measure(gtk::Orientation::Vertical, -1);
                let place = gtk::Allocation::new(
                    pixels(x),
                    pixels(y),
                    pixels(width).max(least_width),
                    pixels(height).max(least_height),
                );
                widget.size_allocate(&place, -1);
            };
            place(&self.edge, [left, top, width, height]);
            let size = f64::from(super::CORNER_SIZE);
            let ends = [left, left + width];
            let points = ends.into_iter().flat_map(|x| [(x, top), (x, top + height)]);
            for (corner, (x, y)) in self.corners.iter().zip(points) {
                place(corner, [x - size / 2.0, y - size / 2.0, size, size]);
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let frame = self.obj();
            let [left, top, width, height] = frame.drawn().map(|length| length as f32);
            let (all_across, all_down) = (frame.width() as f32, frame.height() as f32);
            let veil = frame.color();
            for [x, y, width, height] in [
                [0.0, 0.0, all_across, top],
                [0.0, top + height, all_across, all_down - top - height],
                [0.0, top, left, height],
                [left + width, top, all_across - left - width, height],
            ] {
                snapshot.append_color(&veil, &graphene::Rect::new(x, y, width, height));
            }
            self.parent_snapshot(snapshot);
        }
    }
}

glib::wrapper! {
    /// The frame of what stays of a picture, over all of the picture.
    pub struct CropFrame(ObjectSubclass<imp::CropFrame>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl CropFrame {
    /// `changed` takes where the frame is while it is dragged, and whether the
    /// person let go of it.
    pub fn new(changed: impl Fn(Rectangle, bool) + 'static) -> Self {
        let frame: Self = glib::Object::new();
        let _ = frame.imp().changed.set(Box::new(changed));
        let motion = gtk::EventControllerMotion::new();
        motion.connect_motion(|motion, x, y| {
            let frame = motion.widget().and_downcast::<Self>();
            if let Some(frame) = frame.filter(|frame| frame.imp().held.get().is_none()) {
                frame.set_cursor_from_name(frame.grip_at(x, y).map(Grip::cursor));
            }
        });
        frame.add_controller(motion);
        let drag = gtk::GestureDrag::new();
        drag.connect_drag_begin(|drag, x, y| {
            let Some(frame) = drag.widget().and_downcast::<Self>() else {
                return;
            };
            let grip = frame.grip_at(x, y);
            let held = grip.map(|grip| (grip, frame.imp().shown.get()));
            frame.imp().held.set(held);
            drag.set_state(if held.is_some() {
                gtk::EventSequenceState::Claimed
            } else {
                gtk::EventSequenceState::Denied
            });
        });
        drag.connect_drag_update(|drag, x, y| {
            if let Some(frame) = drag.widget().and_downcast::<Self>() {
                frame.drag_to(x, y, false);
            }
        });
        drag.connect_drag_end(|drag, x, y| {
            if let Some(frame) = drag.widget().and_downcast::<Self>() {
                frame.drag_to(x, y, true);
                frame.imp().held.set(None);
            }
        });
        frame.add_controller(drag);
        frame
    }

    /// Show the frame at `shown` of the picture `seen`.
    pub fn show(&self, seen: Seen, shown: Rectangle, ratio: Option<f64>) {
        let imp = self.imp();
        imp.ratio.set(ratio);
        let before = (imp.seen.replace(Some(seen)), imp.shown.replace(shown));
        if before != (Some(seen), shown) {
            self.queue_allocate();
            self.queue_draw();
        }
    }

    /// Points of this widget to a pixel of the picture, across and down.
    fn scale(&self) -> (f64, f64) {
        let size = self.imp().seen.get().map_or((1, 1), |seen| seen.size);
        (
            f64::from(self.width()) / size.0 as f64,
            f64::from(self.height()) / size.1 as f64,
        )
    }

    /// The frame in this widget's own points.
    fn drawn(&self) -> [f64; 4] {
        let (across, down) = self.scale();
        let [left, top, width, height] = self.imp().shown.get().map(|side| side as f64);
        [left * across, top * down, width * across, height * down]
    }

    fn grip_at(&self, x: f64, y: f64) -> Option<Grip> {
        Grip::at(
            (x, y),
            self.drawn(),
            REACH,
            self.imp().ratio.get().is_none(),
        )
    }

    fn drag_to(&self, x: f64, y: f64, is_over: bool) {
        let imp = self.imp();
        let (Some((grip, from)), Some(seen), Some(changed)) =
            (imp.held.get(), imp.seen.get(), imp.changed.get())
        else {
            return;
        };
        let (across, down) = self.scale();
        let ratio = imp.ratio.get().filter(|_| grip.is_corner());
        let shown = seen.dragged(from, grip, (x / across, y / down), ratio);
        self.show(seen, shown, imp.ratio.get());
        changed(shown, is_over);
    }
}
