//! The keys of a converter's window, for it and for the person to look up.

use std::cell::Cell;

use adw::prelude::*;
use big_gtk_kit::widget_tree::descendants;
use big_media_app::keybindings::display_accel;
use big_media_data::i18n::{gettext_noop, i18n};

/// Keys as `adw::ShortcutsItem` takes them, and the untranslated name of what
/// they do.
pub type Named = (&'static str, &'static str);

/// An action of the window, with its group, and the key that does it.
pub type Key = (&'static str, Named);

/// What the keys do in the queue.
const IN_QUEUE: [Named; 2] = [
    ("<Alt>Up <Alt>Down", gettext_noop("Move the Selected Row")),
    ("Delete", gettext_noop("Remove from the List")),
];

/// List `keys` over `window`, those of the queue and then `more`.
pub fn show_shortcuts(window: &adw::ApplicationWindow, keys: &[Key], more: &[Named]) {
    let named = keys.iter().map(|(_, named)| named);
    show_keys(window, named.chain(&IN_QUEUE).chain(more).copied());
}

/// List `keys` over `window`.
pub fn show_keys<'keys>(
    window: &adw::ApplicationWindow,
    keys: impl IntoIterator<Item = (&'keys str, &'keys str)>,
) {
    big_gtk_kit::dialog::present_kept(window, || {
        let section = adw::ShortcutsSection::new(None);
        for (keys, name) in keys {
            section.add(adw::ShortcutsItem::new(&i18n(name), keys));
        }
        let dialog = adw::ShortcutsDialog::new();
        dialog.add(section);
        // The rows come with the window, and each search makes them anew.
        let is_followed = Cell::new(false);
        dialog.connect_map(move |dialog| {
            tell_keys(dialog);
            if !is_followed.replace(true) {
                follow_search(dialog);
            }
        });
        dialog
    });
}

fn follow_search(dialog: &adw::ShortcutsDialog) {
    let search = descendants(dialog).find_map(|part| part.downcast::<gtk::SearchEntry>().ok());
    if let Some(search) = search {
        let dialog = dialog.downgrade();
        search.connect_search_changed(move |_| {
            if let Some(dialog) = dialog.upgrade() {
                tell_keys(&dialog);
            }
        });
    }
}

/// Have each row of `dialog` say its keys, which it only draws.
fn tell_keys(dialog: &adw::ShortcutsDialog) {
    let labels = descendants(dialog).filter_map(|part| part.downcast::<adw::ShortcutLabel>().ok());
    for label in labels {
        let accelerators = label.accelerator();
        let keys: Vec<_> = accelerators.split_whitespace().map(display_accel).collect();
        if let Some(row) = label.ancestor(gtk::ListBoxRow::static_type()) {
            row.update_property(&[gtk::accessible::Property::Description(&keys.join(", "))]);
        }
    }
}
