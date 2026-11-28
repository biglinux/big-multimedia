//! The players' Appearance window. It stays an `adw::PreferencesWindow`
//! (libadwaita 1.6) rather than a `PreferencesDialog` because a dialog cannot
//! be resized, and the window keeps the size the person gave it.

use adw::prelude::*;
use big_media_data::settings::Settings;
use big_media_data::settings::keys::IntKey;

/// Present the Appearance window with `pages` at the size saved under
/// `size_keys` (width, height), each dimension `<= 0` taking `default_size`,
/// and save its size there on close.
#[allow(deprecated)]
pub fn show_appearance_window(
    parent: &impl IsA<gtk::Window>,
    settings: &Settings,
    size_keys: (IntKey, IntKey),
    default_size: (i32, i32),
    pages: &[adw::PreferencesPage],
) {
    let (width_key, height_key) = size_keys;
    let saved_size = (settings.get_int(width_key), settings.get_int(height_key));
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

    let settings = settings.clone();
    win.connect_close_request(move |w| {
        let _ = settings.put_int(width_key, w.width());
        let _ = settings.put_int(height_key, w.height());
        gtk::glib::Propagation::Proceed
    });

    win.present();
}
