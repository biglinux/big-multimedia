//! The players' Appearance window. It stays an `adw::PreferencesWindow`
//! (libadwaita 1.6) rather than a `PreferencesDialog` because a dialog cannot
//! be resized, and the window keeps the size the person gave it.

use adw::prelude::*;

/// Present the Appearance window with `pages`: restore the saved size (each
/// dimension `<= 0` takes `default_size`), and on close hand the final size to
/// `persist_size` before `on_closed` runs.
#[allow(deprecated)]
pub fn show_appearance_window(
    parent: &impl IsA<gtk::Window>,
    saved_size: (i32, i32),
    default_size: (i32, i32),
    pages: &[adw::PreferencesPage],
    persist_size: impl Fn(i32, i32) + 'static,
    on_closed: impl Fn() + 'static,
) {
    let width = if saved_size.0 > 0 {
        saved_size.0
    } else {
        default_size.0
    };
    let height = if saved_size.1 > 0 {
        saved_size.1
    } else {
        default_size.1
    };

    let win = adw::PreferencesWindow::builder()
        .title(big_media_data::i18n::i18n("Appearance"))
        .search_enabled(false)
        .default_width(width)
        .default_height(height)
        .transient_for(parent.as_ref())
        .modal(true)
        .build();

    for page in pages {
        win.add(page);
    }

    win.connect_close_request(move |w| {
        persist_size(w.width(), w.height());
        on_closed();
        gtk::glib::Propagation::Proceed
    });

    win.present();
}
