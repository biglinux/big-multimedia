//! The times a seek bar tells: where a click plays from, and where it stands
//! for a screen reader.

use std::cell::Cell;
use std::rc::Rc;

use gtk::prelude::*;

/// How far an arrow moves what plays, in seconds.
pub const SEEK_SHORT_SECS: f64 = 5.0;
/// How far Shift and an arrow, or Page Up and Page Down on the seek bar, do;
/// the shortcuts dialogs call it 30 s.
pub const SEEK_LONG_SECS: f64 = 30.0;

/// Have the keys move the focused `seek_bar` of a sound of `duration` seconds
/// as far as they move what plays from elsewhere.
pub fn set_key_steps(seek_bar: &gtk::Scale, duration: f64) {
    let upper = seek_bar.adjustment().upper();
    let step = |seconds: f64| {
        if duration > 0.0 {
            (seconds / duration).min(1.0) * upper
        } else {
            0.0
        }
    };
    seek_bar.set_increments(step(SEEK_SHORT_SECS), step(SEEK_LONG_SECS));
}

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

/// Have a screen reader say the time `seek_bar` stands at, in a sound of
/// `duration` seconds, when it gets the focus and when the person moves it.
///
/// A screen reader says each new value of the control in focus, so what plays
/// would be counted out loud over its own sound: with the focus, the bar keeps
/// for it the time last told.
pub fn tell_time(seek_bar: &gtk::Scale, duration: &Rc<Cell<f64>>) {
    let told = Rc::new(Cell::new(0.0));
    let is_moved = Rc::new(Cell::new(false));
    let tell = {
        let (told, duration) = (Rc::clone(&told), Rc::clone(duration));
        move |seek_bar: &gtk::Scale| {
            let value = seek_bar.value();
            let upper = seek_bar.adjustment().upper();
            let share = if upper > 0.0 { value / upper } else { 0.0 };
            told.set(value);
            seek_bar.update_property(&[
                gtk::accessible::Property::ValueNow(value),
                gtk::accessible::Property::ValueText(&crate::time::playback_time(
                    share * duration.get(),
                )),
            ]);
        }
    };
    seek_bar.connect_has_focus_notify({
        let tell = tell.clone();
        move |seek_bar| {
            if seek_bar.has_focus() {
                tell(seek_bar);
            } else {
                seek_bar.reset_property(gtk::AccessibleProperty::ValueText);
            }
        }
    });
    seek_bar.connect_change_value({
        let is_moved = Rc::clone(&is_moved);
        move |_, _, _| {
            is_moved.set(true);
            gtk::glib::Propagation::Proceed
        }
    });
    // The bar's own signal comes before GTK tells the new value.
    let bar = seek_bar.downgrade();
    seek_bar.adjustment().connect_value_changed(move |_| {
        let is_moved = is_moved.take();
        let Some(seek_bar) = bar.upgrade().filter(WidgetExt::has_focus) else {
            return;
        };
        if is_moved {
            tell(&seek_bar);
        } else {
            seek_bar.update_property(&[gtk::accessible::Property::ValueNow(told.get())]);
        }
    });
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
