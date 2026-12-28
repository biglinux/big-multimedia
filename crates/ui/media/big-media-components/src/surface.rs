//! Canonical media surface API for BigLinux media apps.
//!
//! This module names the existing shared media-window implementation as the
//! media-domain surface contract. Apps should import from here when migrating
//! fullscreen, OSD, overlay layering or idle chrome instead of rebuilding those
//! policies locally.

use gtk::prelude::*;

pub use big_media_widgets::layout::media_window::{
    BigMediaChrome, BigMediaChromePlacement, BigMediaOverlayStack, MediaNotice, create_media_root,
    plain_banner,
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
