//! Sections of menu models.

use relm4::gtk::gio;

/// Append the section `key` with `items`, each a label and its action, to
/// `menu`. Every menu with this section has the same items.
pub fn append_items(menu: &gio::Menu, key: &'static str, items: &[(String, &str)]) {
    big_gtk_kit::menu::append_shared_section(menu, None, key, || {
        let section = gio::Menu::new();
        for (label, action) in items {
            section.append(Some(label), Some(action));
        }
        section
    });
}
