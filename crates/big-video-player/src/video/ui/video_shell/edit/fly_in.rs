//! The opening of edit mode: its buttons fly out of the Edit button to their
//! places, so the eye follows them to where the work goes on. A layer over
//! the window draws a still image of each button along its path while the
//! button itself waits unseen; animations turned off show them in place.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene};

/// How long one button flies, in milliseconds.
const FLIGHT_MS: f64 = 450.0;
/// How much later each button leaves than the one before, in milliseconds.
const STAGGER_MS: f64 = 90.0;
/// The size a button leaves the Edit button at, against its own.
const START_SCALE: f32 = 0.4;

/// One button's flight: its image, where it ends, and when it leaves.
struct Flight {
    target: gtk::Widget,
    image: gdk::Paintable,
    end: graphene::Rect,
    delay: f64,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct FlyLayer {
        pub(super) origin: Cell<(f32, f32)>,
        pub(super) flights: RefCell<Vec<Flight>>,
        /// Milliseconds since the first button left.
        pub(super) elapsed: Cell<f64>,
        pub(super) animation: RefCell<Option<adw::TimedAnimation>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FlyLayer {
        const NAME: &'static str = "BigVideoFlyLayer";
        type Type = super::FlyLayer;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_accessible_role(gtk::AccessibleRole::Presentation);
        }
    }

    impl ObjectImpl for FlyLayer {}

    impl WidgetImpl for FlyLayer {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let (x0, y0) = self.origin.get();
            let elapsed = self.elapsed.get();
            for flight in self.flights.borrow().iter() {
                let t = ((elapsed - flight.delay) / FLIGHT_MS).clamp(0.0, 1.0);
                if t <= 0.0 || t >= 1.0 {
                    continue;
                }
                let eased = 1.0 - (1.0 - t).powi(3);
                let t = eased as f32;
                let scale = START_SCALE + (1.0 - START_SCALE) * t;
                let (width, height) = (flight.end.width() * scale, flight.end.height() * scale);
                let center_x = x0 + (flight.end.x() + flight.end.width() / 2.0 - x0) * t;
                let center_y = y0 + (flight.end.y() + flight.end.height() / 2.0 - y0) * t;
                snapshot.push_opacity((f64::from(t) * 4.0).min(1.0));
                snapshot.save();
                snapshot.translate(&graphene::Point::new(
                    center_x - width / 2.0,
                    center_y - height / 2.0,
                ));
                flight
                    .image
                    .snapshot(snapshot, f64::from(width), f64::from(height));
                snapshot.restore();
                snapshot.pop();
            }
        }
    }
}

glib::wrapper! {
    pub struct FlyLayer(ObjectSubclass<imp::FlyLayer>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

/// Frames to wait for every target to be drawn, about a second.
const FRAMES_TO_WAIT: u32 = 60;

/// Fly `targets` out of `from` to their places over `overlay`, once all of
/// them are laid out and drawn.
pub(super) fn fly_in(overlay: &gtk::Overlay, from: &gtk::Widget, targets: Vec<gtk::Widget>) {
    if !overlay.settings().is_gtk_enable_animations() {
        return;
    }
    let Some(clock) = overlay.frame_clock() else {
        return;
    };
    // A button is drawn once before its image can be taken: wait for the
    // frame that paints all of them.
    let waiting: Rc<RefCell<Option<glib::SignalHandlerId>>> = Rc::default();
    let targets: Vec<glib::WeakRef<gtk::Widget>> =
        targets.iter().map(ObjectExt::downgrade).collect();
    let frames = Cell::new(0_u32);
    let handler = clock.connect_after_paint({
        let (overlay, from, waiting) = (overlay.downgrade(), from.downgrade(), Rc::clone(&waiting));
        move |clock| {
            let stop = || {
                if let Some(handler) = waiting.take() {
                    clock.disconnect(handler);
                }
            };
            let (Some(overlay), Some(from)) = (overlay.upgrade(), from.upgrade()) else {
                stop();
                return;
            };
            let Some(targets) = targets
                .iter()
                .map(glib::WeakRef::upgrade)
                .collect::<Option<Vec<_>>>()
            else {
                stop();
                return;
            };
            // A target hidden meanwhile (edit mode left before it painted)
            // never maps; neither should the redraws go on looking for it.
            frames.set(frames.get() + 1);
            if frames.get() > FRAMES_TO_WAIT || targets.iter().any(|target| !target.is_visible()) {
                stop();
                return;
            }
            let drawn = targets
                .iter()
                .all(|target| target.is_mapped() && target.width() > 0);
            if !drawn {
                overlay.queue_draw();
                return;
            }
            stop();
            start(&overlay, &from, &targets);
        }
    });
    waiting.replace(Some(handler));
    overlay.queue_draw();
}

fn start(overlay: &gtk::Overlay, from: &gtk::Widget, targets: &[gtk::Widget]) {
    let Some(origin) = from.compute_bounds(overlay) else {
        return;
    };
    let mut flights = Vec::with_capacity(targets.len());
    for (index, target) in targets.iter().enumerate() {
        let Some(end) = target.compute_bounds(overlay) else {
            continue;
        };
        let image = gtk::WidgetPaintable::new(Some(target)).current_image();
        target.set_opacity(0.0);
        flights.push(Flight {
            target: target.clone(),
            image,
            end,
            delay: index as f64 * STAGGER_MS,
        });
    }
    if flights.is_empty() {
        return;
    }
    let total = FLIGHT_MS + STAGGER_MS * (flights.len() - 1) as f64;
    let layer: FlyLayer = glib::Object::builder()
        .property("can-target", false)
        .build();
    let imp = layer.imp();
    imp.origin.set((
        origin.x() + origin.width() / 2.0,
        origin.y() + origin.height() / 2.0,
    ));
    imp.flights.replace(flights);
    overlay.add_overlay(&layer);
    let target = adw::CallbackAnimationTarget::new({
        let layer = layer.downgrade();
        move |elapsed| {
            let Some(layer) = layer.upgrade() else {
                return;
            };
            layer.imp().elapsed.set(elapsed);
            for flight in layer.imp().flights.borrow().iter() {
                if elapsed >= flight.delay + FLIGHT_MS {
                    flight.target.set_opacity(1.0);
                }
            }
            layer.queue_draw();
        }
    });
    let animation = adw::TimedAnimation::builder()
        .widget(&layer)
        .value_from(0.0)
        .value_to(total)
        .duration(total as u32)
        .easing(adw::Easing::Linear)
        .target(&target)
        .build();
    animation.connect_done({
        let (overlay, layer) = (overlay.downgrade(), layer.downgrade());
        move |_| {
            let Some(layer) = layer.upgrade() else {
                return;
            };
            for flight in layer.imp().flights.take() {
                flight.target.set_opacity(1.0);
            }
            layer.imp().animation.take();
            if let Some(overlay) = overlay.upgrade() {
                overlay.remove_overlay(&layer);
            }
        }
    });
    imp.animation.replace(Some(animation.clone()));
    animation.play();
}
