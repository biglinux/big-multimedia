//! Dragging what is drawn over the picture: boxes, titles and the crop's frame.

use gtk::prelude::*;

/// How far the hand goes before a press is a drag, in points.
pub(super) const STILL: f64 = 4.0;
/// How near to the middle or to an edge of the picture what is dragged stays
/// there, in points.
pub(super) const HOLD: f64 = 8.0;

/// Follow a hand on `widget` once `hold` finds something where it presses; the
/// other presses go to what is under `widget`. `moved` and `let_go` take how
/// far the hand is from where it pressed.
pub(super) fn follow<W: IsA<gtk::Widget>>(
    widget: &W,
    hold: impl Fn(&W, f64, f64) -> bool + 'static,
    moved: impl Fn(&W, f64, f64) + 'static,
    let_go: impl Fn(&W, f64, f64) + 'static,
) {
    let of = |drag: &gtk::GestureDrag| drag.widget().and_downcast::<W>();
    let drag = gtk::GestureDrag::new();
    drag.connect_drag_begin(move |drag, x, y| {
        let is_held = of(drag).is_some_and(|widget| hold(&widget, x, y));
        drag.set_state(if is_held {
            gtk::EventSequenceState::Claimed
        } else {
            gtk::EventSequenceState::Denied
        });
    });
    drag.connect_drag_update(move |drag, x, y| {
        if let Some(widget) = of(drag) {
            moved(&widget, x, y);
        }
    });
    drag.connect_drag_end(move |drag, x, y| {
        if let Some(widget) = of(drag) {
            let_go(&widget, x, y);
        }
    });
    widget.add_controller(drag);
}
