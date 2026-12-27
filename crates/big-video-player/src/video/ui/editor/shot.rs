//! The picture of a card: a photo or a video as the new one will show it, with
//! the playhead while it plays.

use std::cell::{Cell, RefCell};

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene};

use super::sides::{blurred, contained};

const PLAYHEAD: f32 = 3.0;
const BLUR: f64 = 8.0;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Shot {
        pub(super) picture: RefCell<Option<gdk::Paintable>>,
        pub(super) is_covering: Cell<bool>,
        /// The pixel the playhead is at.
        pub(super) playhead: Cell<Option<i32>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Shot {
        const NAME: &'static str = "BigVideoEditorShot";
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
                } else {
                    blurred(snapshot, whole, inside, BLUR, draw);
                }
                draw(snapshot);
                snapshot.restore();
            }
            if let Some(x) = self.playhead.get() {
                let line = graphene::Rect::new(x as f32, 0.0, PLAYHEAD, whole.height());
                snapshot.append_color(&shot.color(), &line);
            }
        }
    }
}

glib::wrapper! {
    pub struct Shot(ObjectSubclass<imp::Shot>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Shot {
    pub(super) fn new() -> Self {
        glib::Object::new()
    }

    /// Show `picture`, all of the card where it `is_covering`.
    pub(super) fn set_picture(&self, picture: Option<&gdk::Paintable>, is_covering: bool) {
        let shown = self.imp();
        if shown.picture.borrow().as_ref() != picture
            || shown.is_covering.replace(is_covering) != is_covering
        {
            shown.picture.replace(picture.cloned());
            shown.is_covering.set(is_covering);
            self.queue_draw();
        }
    }

    /// Put the playhead this far through the picture.
    pub(super) fn set_playhead(&self, share: Option<f64>) {
        let room = f64::from(self.width()) - f64::from(PLAYHEAD);
        let pixel = share.map(|share| (share.clamp(0.0, 1.0) * room.max(0.0)).round() as i32);
        if self.imp().playhead.replace(pixel) != pixel {
            self.queue_draw();
        }
    }
}
