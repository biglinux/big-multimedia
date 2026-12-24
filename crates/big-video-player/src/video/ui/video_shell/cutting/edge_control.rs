//! What the edges on the strip of the whole video and the strip around one
//! have in common: the keys that move them and what they tell assistive
//! technology.

use gtk::prelude::*;
use gtk::{gdk, glib};

use super::super::edit::clock::clock_text;
use super::super::edit::parts::Edge;
use crate::i18n::i18n;

/// How far an edge moves at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EdgeStep {
    Seconds(i32),
    Frames(i32),
}

/// Left and Right move an edge by a second, by a frame with Shift.
fn step_of(key: gdk::Key, state: gdk::ModifierType) -> Option<EdgeStep> {
    let direction = match key {
        gdk::Key::Left | gdk::Key::KP_Left => -1,
        gdk::Key::Right | gdk::Key::KP_Right => 1,
        _ => return None,
    };
    Some(if state.contains(gdk::ModifierType::SHIFT_MASK) {
        EdgeStep::Frames(direction)
    } else {
        EdgeStep::Seconds(direction)
    })
}

/// Give `widget` the keys that move an edge.
pub(super) fn follow_keys<W: IsA<gtk::Widget>>(widget: &W, moved: impl Fn(&W, EdgeStep) + 'static) {
    let keys = gtk::EventControllerKey::new();
    let weak = widget.downgrade();
    keys.connect_key_pressed(move |_, key, _, state| {
        let (Some(widget), Some(step)) = (weak.upgrade(), step_of(key, state)) else {
            return glib::Propagation::Proceed;
        };
        moved(&widget, step);
        glib::Propagation::Stop
    });
    widget.add_controller(keys);
}

/// Say that `widget` is the `edge` of the `number`th part, at `time` of a
/// video of `duration` seconds.
pub(super) fn describe(
    widget: &impl IsA<gtk::Accessible>,
    number: usize,
    edge: Edge,
    time: f64,
    duration: f64,
) {
    let label = match edge {
        Edge::Start => i18n("Start of part {number}"),
        Edge::End => i18n("End of part {number}"),
    };
    widget.update_property(&[
        gtk::accessible::Property::Label(&label.replace("{number}", &number.to_string())),
        gtk::accessible::Property::ValueMin(0.0),
        gtk::accessible::Property::ValueMax(duration),
        gtk::accessible::Property::ValueNow(time),
        gtk::accessible::Property::ValueText(&clock_text(time)),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_move_seconds_and_frames() {
        let (none, shift) = (gdk::ModifierType::empty(), gdk::ModifierType::SHIFT_MASK);
        assert_eq!(step_of(gdk::Key::Left, none), Some(EdgeStep::Seconds(-1)));
        assert_eq!(step_of(gdk::Key::Right, shift), Some(EdgeStep::Frames(1)));
        assert_eq!(step_of(gdk::Key::Up, none), None);
    }
}
