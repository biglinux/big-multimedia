//! What shows beside a picture of another shape than the video: a darker,
//! blurred copy of it, as the new video will have. Drawn over the video, where
//! that leaves its surface empty, from a small picture that a card makes in no
//! time.

use std::cell::{Cell, RefCell};

use big_converter_ui::{blurred, contained};
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk};

use crate::video::ui::video_shell::dialogs::video_frame;

/// The longer side of the small picture.
const LONGEST: f32 = 192.0;
/// How far it is blurred.
const BLUR: f64 = 9.0;
const OVER: f32 = 1.0;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Sides {
        /// Width by height of the picture in the middle; 0 without sides.
        pub(super) ratio: Cell<f64>,
        pub(super) copy: RefCell<Option<gdk::Texture>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Sides {
        const NAME: &'static str = "BigVideoEditorSides";
        type Type = super::Sides;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Sides {}

    impl WidgetImpl for Sides {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let copy = self.copy.borrow();
            let Some(copy) = &*copy else {
                return;
            };
            let sides = self.obj();
            let whole = graphene::Rect::new(0.0, 0.0, sides.width() as f32, sides.height() as f32);
            let inside = contained(whole, self.ratio.get());
            // mpv puts the picture on whole pixels: they go over its edge.
            let bands = if inside.x() > inside.y() {
                let wide = inside.x() + OVER;
                [
                    (0.0, 0.0, wide, whole.height()),
                    (whole.width() - wide, 0.0, wide, whole.height()),
                ]
            } else {
                let high = inside.y() + OVER;
                [
                    (0.0, 0.0, whole.width(), high),
                    (0.0, whole.height() - high, whole.width(), high),
                ]
            };
            for (x, y, width, height) in bands {
                snapshot.push_clip(&graphene::Rect::new(x, y, width, height));
                snapshot.append_scaled_texture(copy, gsk::ScalingFilter::Linear, &whole);
                snapshot.pop();
            }
        }
    }
}

glib::wrapper! {
    pub struct Sides(ObjectSubclass<imp::Sides>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Sides {
    pub(super) fn new() -> Self {
        let sides: Self = glib::Object::new();
        sides.set_can_target(false);
        sides
    }

    /// Draw them beside a picture this many times as wide as high; without one
    /// there are none.
    pub(super) fn show(&self, ratio: Option<f64>) {
        let ratio = ratio.unwrap_or(0.0);
        if self.imp().ratio.replace(ratio) != ratio {
            self.imp().copy.take();
            self.queue_draw();
        }
    }

    #[cfg(test)]
    pub(super) fn is_drawn(&self) -> bool {
        self.imp().copy.borrow().is_some()
    }

    /// Copy the picture that `video` shows now.
    pub(super) fn refresh(&self, video: &gtk::Overlay) {
        let (width, height) = (self.width() as f32, self.height() as f32);
        if self.imp().ratio.get() == 0.0 || width < 1.0 || height < 1.0 {
            return;
        }
        let renderer = self.native().and_then(|native| native.renderer());
        let (Some(renderer), Some(video)) = (renderer, video_frame(video)) else {
            return;
        };
        let scale = LONGEST / width.max(height);
        let (width, height) = ((width * scale).round(), (height * scale).round());
        let small = graphene::Rect::new(0.0, 0.0, width, height);
        let inside = contained(small, self.imp().ratio.get());
        let snapshot = gtk::Snapshot::new();
        blurred(&snapshot, small, inside, BLUR, |snapshot| {
            video.snapshot(snapshot, small.width().into(), small.height().into());
        });
        if let Some(node) = snapshot.to_node() {
            let copy = renderer.render_texture(node, Some(&small));
            self.imp().copy.replace(Some(copy));
            self.queue_draw();
        }
    }
}
