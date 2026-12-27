//! The keys of a converter's window, for it and for the person to look up.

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
        dialog
    });
}
