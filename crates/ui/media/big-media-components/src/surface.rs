//! The window chrome of `big-media-widgets`, and fullscreen.

use gtk::prelude::*;

pub use big_media_widgets::layout::media_window::{
    BigMediaChrome, MediaNotice, add_media_layer, create_media_root, plain_banner,
};

/// Toggle fullscreen on the toplevel window that owns `widget`.
///
/// Returns the new fullscreen state, or `None` when the widget is not mounted in
/// a `gtk::Window` yet.
#[must_use]
pub fn toggle_surface_fullscreened(widget: &impl IsA<gtk::Widget>) -> Option<bool> {
    let window = widget.root().and_downcast::<gtk::Window>()?;
    let is_fullscreened = !window.is_fullscreen();
    #[expect(clippy::disallowed_methods, reason = "the owner of the toggle")]
    window.set_fullscreened(is_fullscreened);
    Some(is_fullscreened)
}
