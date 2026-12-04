//! A delay in seconds, set on a ruler that slides under a fixed needle.

use std::cell::{Cell, RefCell};

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk};

use big_media_components::text::decimal_text;

/// Height of the drawn ruler: ticks, then their labels.
const RULER_HEIGHT: i32 = 62;
const TICK_BOTTOM: f32 = 34.0;
const MAJOR_TOP: f32 = 12.0;
const MINOR_TOP: f32 = 20.0;
const LABEL_TOP: f32 = 40.0;
/// Part of each side over which the ruler fades out.
const FADE: f32 = 0.15;

mod imp {
    use super::*;

    pub struct SyncRuler {
        pub(super) value: Cell<f64>,
        pub(super) limit: Cell<f64>,
        /// Seconds an arrow key or wheel notch moves.
        pub(super) step: Cell<f64>,
        /// Seconds shown on each side of the needle.
        pub(super) span: Cell<f64>,
        /// Steps between labeled marks.
        pub(super) every: Cell<i64>,
        pub(super) digits: Cell<usize>,
        pub(super) drag_origin: Cell<f64>,
        pub(super) needle: gtk::Box,
        pub(super) band: gtk::Box,
        pub(super) describe: RefCell<Option<Box<dyn Fn(f64) -> String>>>,
        pub(super) changed: RefCell<Option<Box<dyn Fn(f64)>>>,
        pub(super) dragging: RefCell<Option<Box<dyn Fn(bool)>>>,
    }

    impl Default for SyncRuler {
        fn default() -> Self {
            Self {
                value: Cell::new(0.0),
                limit: Cell::new(10.0),
                step: Cell::new(0.1),
                span: Cell::new(2.0),
                every: Cell::new(5),
                digits: Cell::new(1),
                drag_origin: Cell::new(0.0),
                needle: gtk::Box::builder().css_classes(["needle"]).build(),
                band: gtk::Box::builder().css_classes(["offset-band"]).build(),
                describe: RefCell::default(),
                changed: RefCell::default(),
                dragging: RefCell::default(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SyncRuler {
        const NAME: &'static str = "BigVideoSyncRuler";
        type Type = super::SyncRuler;
        type ParentType = gtk::Widget;
        // GTK exposes the AT-SPI Value interface only on an AccessibleRange.
        type Interfaces = (gtk::AccessibleRange,);

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("sync-ruler");
            klass.set_accessible_role(gtk::AccessibleRole::Slider);
        }
    }

    impl ObjectImpl for SyncRuler {
        fn constructed(&self) {
            self.parent_constructed();
            let ruler = self.obj();
            ruler.set_focusable(true);
            ruler.set_hexpand(true);
            self.band.set_parent(&*ruler);
            self.needle.set_parent(&*ruler);
            ruler.connect_has_focus_notify(WidgetExt::queue_draw);
            ruler.install_controllers();
        }

        fn dispose(&self) {
            self.band.unparent();
            self.needle.unparent();
        }
    }

    impl WidgetImpl for SyncRuler {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            match orientation {
                gtk::Orientation::Horizontal => (240, 560, -1, -1),
                _ => (RULER_HEIGHT, RULER_HEIGHT, -1, -1),
            }
        }

        fn size_allocate(&self, width: i32, _height: i32, _baseline: i32) {
            let center = width / 2;
            self.needle
                .size_allocate(&gtk::Allocation::new(center - 2, 4, 4, 34), -1);
            let zero = self.obj().x_of(0.0, width).round() as i32;
            let (start, end) = (
                zero.clamp(0, width).min(center),
                zero.clamp(0, width).max(center),
            );
            self.band.set_child_visible(end > start);
            self.band.size_allocate(
                &gtk::Allocation::new(start, TICK_BOTTOM as i32 - 4, end - start, 4),
                -1,
            );
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let ruler = self.obj();
            let width = ruler.width() as f32;
            let color = ruler.color();
            let bounds = graphene::Rect::new(0.0, 0.0, width, RULER_HEIGHT as f32);

            snapshot.push_mask(gsk::MaskMode::Alpha);
            let opaque = gdk::RGBA::BLACK;
            let clear = gdk::RGBA::new(0.0, 0.0, 0.0, 0.0);
            snapshot.append_linear_gradient(
                &bounds,
                &graphene::Point::new(0.0, 0.0),
                &graphene::Point::new(width, 0.0),
                &[
                    gsk::ColorStop::new(0.0, clear),
                    gsk::ColorStop::new(FADE, opaque),
                    gsk::ColorStop::new(1.0 - FADE, opaque),
                    gsk::ColorStop::new(1.0, clear),
                ],
            );
            snapshot.pop();
            ruler.draw_ticks(snapshot, width, color);
            snapshot.pop();
            ruler.draw_labels(snapshot, width, color);

            ruler.snapshot_child(&self.band, snapshot);
            ruler.snapshot_child(&self.needle, snapshot);
            if ruler.has_visible_focus() {
                snapshot.append_border(
                    &gsk::RoundedRect::from_rect(bounds, 9.0),
                    &[2.0; 4],
                    &[color; 4],
                );
            }
        }
    }

    impl AccessibleImpl for SyncRuler {}
    impl AccessibleRangeImpl for SyncRuler {
        fn set_current_value(&self, value: f64) -> bool {
            self.obj().set_by_person(value);
            true
        }
    }
}

glib::wrapper! {
    /// Assistive technology reads it as a slider whose value text says the
    /// delay in words; the keys, the wheel, a drag or a click move it.
    pub struct SyncRuler(ObjectSubclass<imp::SyncRuler>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::AccessibleRange, gtk::Buildable, gtk::ConstraintTarget;
}

/// The ruler's scale: how far it reaches, what one step is, and its marks.
pub(super) struct RulerScale {
    /// Largest delay either way, in seconds.
    pub limit: f64,
    /// Seconds one key press or wheel notch moves.
    pub step: f64,
    /// Seconds visible on each side of the needle.
    pub span: f64,
    /// Steps between labeled marks.
    pub every: i64,
    /// Decimal places of the labels.
    pub digits: usize,
}

impl SyncRuler {
    /// A ruler at `value`, named `label`; `describe` puts a delay in words
    /// for the value text.
    pub(super) fn new(
        label: &str,
        scale: &RulerScale,
        value: f64,
        describe: impl Fn(f64) -> String + 'static,
    ) -> Self {
        let ruler: Self = glib::Object::new();
        let imp = ruler.imp();
        imp.limit.set(scale.limit);
        imp.step.set(scale.step);
        imp.span.set(scale.span);
        imp.every.set(scale.every.max(1));
        imp.digits.set(scale.digits);
        imp.describe.replace(Some(Box::new(describe)));
        ruler.update_property(&[
            gtk::accessible::Property::Label(label),
            gtk::accessible::Property::ValueMin(-scale.limit),
            gtk::accessible::Property::ValueMax(scale.limit),
        ]);
        ruler.show_value(value);
        ruler
    }

    pub(super) fn value(&self) -> f64 {
        self.imp().value.get()
    }

    /// Show `value` from elsewhere (a reset, the subtitle stepping), without
    /// calling back.
    pub(super) fn show_value(&self, value: f64) {
        let imp = self.imp();
        let value = snap(value, imp.step.get()).clamp(-imp.limit.get(), imp.limit.get());
        imp.value.set(value);
        let text = imp
            .describe
            .borrow()
            .as_ref()
            .map_or_else(String::new, |describe| describe(value));
        self.update_property(&[
            gtk::accessible::Property::ValueNow(value),
            gtk::accessible::Property::ValueText(&text),
        ]);
        self.queue_allocate();
        self.queue_draw();
    }

    /// Called with each value the person sets.
    pub(super) fn connect_changed(&self, changed: impl Fn(f64) + 'static) {
        self.imp().changed.replace(Some(Box::new(changed)));
    }

    /// Called with `true` when a drag starts and `false` when it ends.
    pub(super) fn connect_dragging(&self, dragging: impl Fn(bool) + 'static) {
        self.imp().dragging.replace(Some(Box::new(dragging)));
    }

    fn set_by_person(&self, value: f64) {
        let before = self.value();
        self.show_value(value);
        let after = self.value();
        if (after - before).abs() > f64::EPSILON
            && let Some(changed) = self.imp().changed.borrow().as_ref()
        {
            changed(after);
        }
    }

    fn pixels_per_second(&self, width: i32) -> f64 {
        f64::from(width) / 2.0 / self.imp().span.get()
    }

    /// Where `seconds` falls on the drawn ruler, `width` wide.
    fn x_of(&self, seconds: f64, width: i32) -> f64 {
        f64::from(width) / 2.0 + (seconds - self.value()) * self.pixels_per_second(width)
    }

    fn draw_ticks(&self, snapshot: &gtk::Snapshot, width: f32, color: gdk::RGBA) {
        let imp = self.imp();
        let step = imp.step.get();
        let faded = |share: f32| {
            gdk::RGBA::new(
                color.red(),
                color.green(),
                color.blue(),
                color.alpha() * share,
            )
        };
        let (minor, major) = (faded(0.35), faded(0.65));
        let width_px = width as i32;
        for tick in tick_range(self.value(), imp.span.get(), step) {
            let x = self.x_of(tick as f64 * step, width_px) as f32;
            let (top, thickness, tint) = if tick % imp.every.get() == 0 {
                (MAJOR_TOP, 2.0, &major)
            } else {
                (MINOR_TOP, 1.5, &minor)
            };
            snapshot.append_color(
                tint,
                &graphene::Rect::new(x - thickness / 2.0, top, thickness, TICK_BOTTOM - top),
            );
        }
    }

    /// The labeled marks' numbers, each faded as a whole by where it stands,
    /// so the fade never cuts one in half; a number that would cross an end
    /// is left out.
    fn draw_labels(&self, snapshot: &gtk::Snapshot, width: f32, color: gdk::RGBA) {
        let imp = self.imp();
        let step = imp.step.get();
        let width_px = width as i32;
        for tick in tick_range(self.value(), imp.span.get(), step) {
            if tick % imp.every.get() != 0 {
                continue;
            }
            let seconds = tick as f64 * step;
            let layout = self.create_pango_layout(Some(&mark_text(seconds, imp.digits.get())));
            let label_width = layout.pixel_extents().1.width() as f32;
            let x = self.x_of(seconds, width_px) as f32;
            let left = x - label_width / 2.0;
            if left < 0.0 || left + label_width > width {
                continue;
            }
            let tint = gdk::RGBA::new(
                color.red(),
                color.green(),
                color.blue(),
                color.alpha() * edge_fade(x / width),
            );
            snapshot.save();
            snapshot.translate(&graphene::Point::new(left, LABEL_TOP));
            snapshot.append_layout(&layout, &tint);
            snapshot.restore();
        }
    }

    fn install_controllers(&self) {
        self.install_drag();
        self.install_scroll_and_keys();
    }

    fn install_drag(&self) {
        let drag = gtk::GestureDrag::new();
        drag.connect_drag_begin(glib::clone!(
            #[weak(rename_to = ruler)]
            self,
            move |_, _, _| {
                ruler.imp().drag_origin.set(ruler.value());
                ruler.grab_focus();
                if let Some(dragging) = ruler.imp().dragging.borrow().as_ref() {
                    dragging(true);
                }
            }
        ));
        drag.connect_drag_update(glib::clone!(
            #[weak(rename_to = ruler)]
            self,
            move |_, dx, _| {
                // Toward "Later" on the right is later, as the words under
                // the ruler say: the marks slide the other way under the needle.
                let seconds = dx / ruler.pixels_per_second(ruler.width());
                ruler.set_by_person(ruler.imp().drag_origin.get() + seconds);
            }
        ));
        drag.connect_drag_end(glib::clone!(
            #[weak(rename_to = ruler)]
            self,
            move |gesture, dx, dy| {
                // A press that did not move is a click on a mark: go there.
                if dx.abs() < 3.0
                    && dy.abs() < 3.0
                    && let Some((x, _)) = gesture.start_point()
                {
                    let width = ruler.width();
                    let seconds = (x - f64::from(width) / 2.0) / ruler.pixels_per_second(width);
                    ruler.set_by_person(ruler.imp().drag_origin.get() + seconds);
                }
                if let Some(dragging) = ruler.imp().dragging.borrow().as_ref() {
                    dragging(false);
                }
            }
        ));
        self.add_controller(drag);
    }

    fn install_scroll_and_keys(&self) {
        let scroll = gtk::EventControllerScroll::new(
            gtk::EventControllerScrollFlags::BOTH_AXES | gtk::EventControllerScrollFlags::DISCRETE,
        );
        scroll.connect_scroll(glib::clone!(
            #[weak(rename_to = ruler)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, dx, dy| {
                // Up or right is later, as on any slider.
                let notches = if dx.abs() > dy.abs() { dx } else { -dy };
                ruler.set_by_person(ruler.value() + notches.signum() * ruler.imp().step.get());
                glib::Propagation::Stop
            }
        ));
        self.add_controller(scroll);

        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = ruler)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, _| {
                let step = ruler.imp().step.get();
                let delta = match key {
                    gdk::Key::Left | gdk::Key::KP_Left | gdk::Key::Down | gdk::Key::KP_Down => {
                        -step
                    }
                    gdk::Key::Right | gdk::Key::KP_Right | gdk::Key::Up | gdk::Key::KP_Up => step,
                    gdk::Key::Page_Down | gdk::Key::KP_Page_Down => -step * 10.0,
                    gdk::Key::Page_Up | gdk::Key::KP_Page_Up => step * 10.0,
                    _ => return glib::Propagation::Proceed,
                };
                ruler.set_by_person(ruler.value() + delta);
                glib::Propagation::Stop
            }
        ));
        self.add_controller(keys);
    }
}

/// The ruler's opacity at `share` of its width: clear at the ends, full
/// [`FADE`] in from them, as the ticks' mask.
fn edge_fade(share: f32) -> f32 {
    (share.min(1.0 - share) / FADE).clamp(0.0, 1.0)
}

/// `value` on the nearest whole `step`, so repeated steps never drift.
fn snap(value: f64, step: f64) -> f64 {
    (value / step).round() * step
}

/// The step numbers whose marks fall within `span` of `value`, edges
/// included despite rounding (0.3 - 2.0 is not quite -1.7).
fn tick_range(value: f64, span: f64, step: f64) -> std::ops::RangeInclusive<i64> {
    const SLACK: f64 = 1e-6;
    let first = ((value - span) / step - SLACK).ceil() as i64;
    let last = ((value + span) / step + SLACK).floor() as i64;
    first..=last
}

/// A mark's label: signed, with the locale's decimal separator; zero bare.
fn mark_text(seconds: f64, digits: usize) -> String {
    if seconds.abs() < 1e-9 {
        return "0".to_owned();
    }
    let sign = if seconds > 0.0 { "+" } else { "−" };
    format!("{sign}{}", decimal_text(seconds.abs(), digits))
}

#[cfg(test)]
mod tests {
    use super::{FADE, edge_fade, mark_text, snap, tick_range};

    #[test]
    fn steps_never_drift_off_grid() {
        let mut value = 0.0;
        for _ in 0..7 {
            value = snap(value + 0.1, 0.1);
        }
        assert!((value - 0.7).abs() < 1e-12, "{value}");
        assert!((snap(0.26, 0.05) - 0.25).abs() < 1e-12);
    }

    #[test]
    fn ticks_cover_visible_span() {
        assert_eq!(tick_range(0.0, 2.0, 0.1), -20..=20);
        assert_eq!(tick_range(0.3, 2.0, 0.1), -17..=23);
        assert_eq!(tick_range(0.25, 1.0, 0.05), -15..=25);
    }

    #[test]
    fn labels_fade_like_the_ticks() {
        assert_eq!(edge_fade(0.0), 0.0);
        assert_eq!(edge_fade(1.0), 0.0);
        assert_eq!(edge_fade(FADE / 2.0), 0.5);
        assert_eq!(edge_fade(FADE), 1.0);
        assert_eq!(edge_fade(0.5), 1.0);
    }

    #[test]
    fn marks_signed_zero_bare() {
        assert_eq!(mark_text(0.0, 1), "0");
        assert_eq!(mark_text(-0.0, 2), "0");
        assert_eq!(mark_text(1.5, 1), "+1.5");
        assert_eq!(mark_text(-0.25, 2), "−0.25");
    }
}
