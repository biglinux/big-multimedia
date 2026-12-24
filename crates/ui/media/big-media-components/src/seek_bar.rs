//! The time a click on a seek bar plays from.

use std::cell::Cell;
use std::rc::Rc;

use gtk::prelude::*;

/// Show above the seek bar, following the pointer, the time a click there
/// plays from, in a sound of `duration` seconds.
pub fn show_time_under_pointer(seek_bar: &gtk::Scale, duration: &Rc<Cell<f64>>) {
    let time = gtk::Label::builder().css_classes(["numeric"]).build();
    let popover = gtk::Popover::builder()
        .autohide(false)
        .can_focus(false)
        .position(gtk::PositionType::Top)
        .child(&time)
        .build();
    popover.set_parent(seek_bar);
    big_relm4_components::feedback::popover_lifecycle::unparent_popover_on_parent_teardown(
        seek_bar.upcast_ref(),
        &popover,
    );
    let motion = gtk::EventControllerMotion::new();
    let follow = {
        // Weak: the controller lives on the scale.
        let seek_bar = seek_bar.downgrade();
        let (popover, duration) = (popover.clone(), Rc::clone(duration));
        move |x: f64| {
            let Some(seek_bar) = seek_bar.upgrade() else {
                return;
            };
            let duration = duration.get();
            let Some(fraction) = click_fraction(&seek_bar, x).filter(|_| duration > 0.0) else {
                popover.popdown();
                return;
            };
            time.set_label(&crate::time::playback_time(fraction * duration));
            popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, 0, 1, 1)));
            popover.popup();
        }
    };
    let enter = follow.clone();
    motion.connect_enter(move |_, x, _| enter(x));
    motion.connect_motion(move |_, x, _| follow(x));
    motion.connect_leave(move |_| popover.popdown());
    seek_bar.add_controller(motion);
}

/// Where along its range, from 0 to 1, a primary click at `x` (in `scale`'s
/// coordinates) puts `scale`: a GtkScale's slider has a fixed size, so GtkRange
/// maps the pointer's place in the trough straight onto the range, after
/// dropping the fraction of a pixel from `x`.
fn click_fraction(scale: &gtk::Scale, x: f64) -> Option<f64> {
    let mut child = scale.first_child();
    let trough = loop {
        let widget = child?;
        if widget.css_name() == "trough" {
            break widget;
        }
        child = widget.next_sibling();
    };
    let width = f64::from(trough.width());
    if width <= 0.0 {
        return None;
    }
    let at = scale.compute_point(&trough, &gtk::graphene::Point::new(x.trunc() as f32, 0.0))?;
    let fraction = (f64::from(at.x()) / width).clamp(0.0, 1.0);
    let rtl = scale.direction() == gtk::TextDirection::Rtl;
    Some(if scale.is_inverted() == (scale.is_flippable() && rtl) {
        fraction
    } else {
        1.0 - fraction
    })
}
