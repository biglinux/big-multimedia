//! A picture as a video of another shape shows it: whole over a darker, blurred
//! copy of itself, or covering all of it.

use std::cell::{Cell, RefCell};

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene};

const PLAYHEAD: f32 = 3.0;
/// The line that marks stretches: how far from the top and how high, with a
/// dark one all along around it.
const MARK_TOP: f32 = 7.0;
const MARK: f32 = 5.0;
const MARK_EDGE: f32 = 2.0;
const BLUR: f64 = 8.0;
/// How much of its light the copy loses.
const DARKER: f32 = 0.3;
/// Drawn this much larger, the blur has no end inside the picture.
const LARGER: f32 = 1.1;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Shot {
        pub(super) picture: RefCell<Option<gdk::Paintable>>,
        pub(super) is_covering: Cell<bool>,
        /// The pixel the playhead is at.
        pub(super) playhead: Cell<Option<i32>>,
        /// From which share of the width to which.
        pub(super) marked: RefCell<Vec<(f64, f64)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Shot {
        const NAME: &'static str = "BigConverterShot";
        type Type = super::Shot;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("shot");
        }
    }

    impl ObjectImpl for Shot {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().set_overflow(gtk::Overflow::Hidden);
        }
    }

    impl WidgetImpl for Shot {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let shot = self.obj();
            let whole = graphene::Rect::new(0.0, 0.0, shot.width() as f32, shot.height() as f32);
            if let Some(picture) = &*self.picture.borrow() {
                let ratio = picture.intrinsic_aspect_ratio();
                let inside = contained(whole, ratio);
                let draw = |snapshot: &gtk::Snapshot| {
                    snapshot.translate(&graphene::Point::new(inside.x(), inside.y()));
                    picture.snapshot(snapshot, inside.width().into(), inside.height().into());
                };
                let covering =
                    (whole.width() / inside.width()).max(whole.height() / inside.height());
                snapshot.save();
                if self.is_covering.get() {
                    let (x, y) = (whole.width() / 2.0, whole.height() / 2.0);
                    snapshot.translate(&graphene::Point::new(x, y));
                    snapshot.scale(covering, covering);
                    snapshot.translate(&graphene::Point::new(-x, -y));
                } else if covering > 1.01 {
                    blurred(snapshot, whole, inside, BLUR, draw);
                }
                draw(snapshot);
                snapshot.restore();
            }
            let marked = self.marked.borrow();
            let line = |from: f64, until: f64, edge: f32| {
                let (from, until) = (from as f32 * whole.width(), until as f32 * whole.width());
                graphene::Rect::new(from, MARK_TOP - edge, until - from, MARK + 2.0 * edge)
            };
            if !marked.is_empty() {
                let dark = gdk::RGBA::BLACK.with_alpha(0.6);
                snapshot.append_color(&dark, &line(0.0, 1.0, MARK_EDGE));
            }
            for (from, until) in &*marked {
                snapshot.append_color(&shot.color(), &line(*from, *until, 0.0));
            }
            if let Some(x) = self.playhead.get() {
                let line = graphene::Rect::new(x as f32, 0.0, PLAYHEAD, whole.height());
                snapshot.append_color(&shot.color(), &line);
            }
        }
    }
}

glib::wrapper! {
    /// The picture, with the playhead while it plays.
    pub struct Shot(ObjectSubclass<imp::Shot>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for Shot {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl Shot {
    /// Show `picture`, all over where it `is_covering`.
    pub fn set_picture(&self, picture: Option<&gdk::Paintable>, is_covering: bool) {
        let shown = self.imp();
        if shown.picture.borrow().as_ref() != picture
            || shown.is_covering.replace(is_covering) != is_covering
        {
            shown.picture.replace(picture.cloned());
            shown.is_covering.set(is_covering);
            self.queue_draw();
        }
    }

    /// The one shown.
    #[must_use]
    pub fn picture(&self) -> Option<gdk::Paintable> {
        self.imp().picture.borrow().clone()
    }

    /// Mark these stretches near the top, each from one share of the width to
    /// another.
    pub fn set_marked(&self, marked: Vec<(f64, f64)>) {
        if *self.imp().marked.borrow() != marked {
            self.imp().marked.replace(marked);
            self.queue_draw();
        }
    }

    /// Put the playhead this far through the picture.
    pub fn set_playhead(&self, share: Option<f64>) {
        let room = f64::from(self.width()) - f64::from(PLAYHEAD);
        let pixel = share.map(|share| (share.clamp(0.0, 1.0) * room.max(0.0)).round() as i32);
        if self.imp().playhead.replace(pixel) != pixel {
            self.queue_draw();
        }
    }
}

/// Fill `whole` with a darker, blurred copy of what `draw` draws inside
/// `inside`.
pub fn blurred(
    snapshot: &gtk::Snapshot,
    whole: graphene::Rect,
    inside: graphene::Rect,
    blur: f64,
    draw: impl FnOnce(&gtk::Snapshot),
) {
    let across = whole.width() / inside.width();
    let covering = across.max(whole.height() / inside.height()) * LARGER;
    let (middle, center) = (whole.center(), inside.center());
    snapshot.push_clip(&whole);
    snapshot.push_blur(blur);
    snapshot.save();
    snapshot.translate(&middle);
    snapshot.scale(covering, covering);
    snapshot.translate(&graphene::Point::new(-center.x(), -center.y()));
    draw(snapshot);
    snapshot.restore();
    snapshot.pop();
    snapshot.append_color(&gdk::RGBA::new(0.0, 0.0, 0.0, DARKER), &whole);
    snapshot.pop();
}

/// The largest rectangle with this `ratio` in the middle of `whole`.
#[must_use]
pub fn contained(whole: graphene::Rect, ratio: f64) -> graphene::Rect {
    let ratio = if ratio > 0.0 { ratio as f32 } else { 1.0 };
    let width = whole.width().min(whole.height() * ratio);
    let height = width / ratio;
    graphene::Rect::new(
        whole.x() + (whole.width() - width) / 2.0,
        whole.y() + (whole.height() - height) / 2.0,
        width,
        height,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_stands_in_middle() {
        let whole = graphene::Rect::new(0.0, 0.0, 160.0, 90.0);
        let placed = |ratio| {
            let it = contained(whole, ratio);
            [it.x(), it.y(), it.width(), it.height()]
        };
        assert_eq!(placed(1.0), [35.0, 0.0, 90.0, 90.0]);
        assert_eq!(placed(4.0), [0.0, 25.0, 160.0, 40.0]);
    }
}
