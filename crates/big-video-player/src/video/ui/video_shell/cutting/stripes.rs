//! The stripes over what leaves the video.

use gtk::prelude::*;
use gtk::{gdk, graphene, gsk};

/// From one stripe to the next, in pixels across them.
const PERIOD: f32 = 11.0;
/// The share of a period under the darker color.
const DARK_SHARE: f32 = 9.0 / 11.0;
const DARK: gdk::RGBA = gdk::RGBA::new(0.0, 0.0, 0.0, 0.68);
const LIGHT: gdk::RGBA = gdk::RGBA::new(0.62, 0.62, 0.62, 0.9);

/// Cover `bounds`. The stripes run on from one covered stretch to the next.
pub(super) fn draw(snapshot: &gtk::Snapshot, bounds: graphene::Rect) {
    if bounds.width() <= 0.0 {
        return;
    }
    let across = PERIOD * std::f32::consts::FRAC_1_SQRT_2;
    snapshot.append_repeating_linear_gradient(
        &bounds,
        &graphene::Point::new(0.0, 0.0),
        &graphene::Point::new(across, across),
        &[
            gsk::ColorStop::new(0.0, DARK),
            gsk::ColorStop::new(DARK_SHARE, DARK),
            gsk::ColorStop::new(DARK_SHARE, LIGHT),
            gsk::ColorStop::new(1.0, LIGHT),
        ],
    );
}
