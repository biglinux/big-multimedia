// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! Private shared row contracts.

use adw::prelude::*;
use relm4::gtk;

/// The action row every list row starts from, with `title` and `subtitle` as plain text.
/// The prefix icon is decorative: the title names the row.
pub(crate) fn action_row(
    title: &str,
    subtitle: Option<&str>,
    prefix_icon_name: Option<&str>,
    prefix_icon_pixel_size: Option<i32>,
) -> adw::ActionRow {
    let mut builder = adw::ActionRow::builder().title(plain(title));
    if let Some(subtitle) = subtitle {
        builder = builder.subtitle(plain(subtitle));
    }
    let row = builder.build();

    if let Some(icon_name) = prefix_icon_name {
        let icon = gtk::Image::from_icon_name(icon_name);
        icon.set_accessible_role(gtk::AccessibleRole::Presentation);
        if let Some(pixel_size) = prefix_icon_pixel_size {
            icon.set_pixel_size(pixel_size);
        }
        row.add_prefix(&icon);
    }
    row
}

/// `text` as a row shows it: an `AdwActionRow` reads its title and subtitle as
/// Pango markup, and shows nothing for a name with `&` or `<` in it.
pub(crate) fn plain(text: &str) -> gtk::glib::GString {
    gtk::glib::markup_escape_text(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_escapes_markup() {
        assert_eq!(plain("<b>A&B</b>"), "&lt;b&gt;A&amp;B&lt;/b&gt;");
    }
}
