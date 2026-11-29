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
    let (width, height) = crate::preferences_window::saved_size(settings, size_keys, default_size);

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

    crate::preferences_window::keep_size_on_close(&win, settings, size_keys);

    win.present();
}
