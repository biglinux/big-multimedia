// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! Private shared row contracts.

use adw::prelude::*;
use relm4::gtk;

/// The action row every list row starts from, with escaped `title` and `subtitle`.
/// The prefix icon is decorative: the title names the row.
pub(crate) fn action_row(
    title: &str,
    subtitle: Option<&str>,
    prefix_icon_name: Option<&str>,
    prefix_icon_pixel_size: Option<i32>,
) -> adw::ActionRow {
    let mut builder = adw::ActionRow::builder().title(title);
    if let Some(subtitle) = subtitle {
        builder = builder.subtitle(subtitle);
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

#[must_use]
pub(crate) fn row_text(text: &str, allow_markup: bool) -> String {
    if allow_markup {
        text.to_string()
    } else {
        gtk::glib::markup_escape_text(text).into()
    }
}

#[must_use]
pub(crate) fn action_label_or_title(label: &Option<String>, title: &str) -> String {
    label.clone().unwrap_or_else(|| title.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_text_escapes_markup_by_default() {
        assert_eq!(row_text("<b>Audio</b>", false), "&lt;b&gt;Audio&lt;/b&gt;");
    }

    #[test]
    fn row_text_allows_markup_explicitly() {
        assert_eq!(row_text("<b>Audio</b>", true), "<b>Audio</b>");
    }

    #[test]
    fn action_label_falls_back_to_raw_title() {
        assert_eq!(action_label_or_title(&None, "<b>Audio</b>"), "<b>Audio</b>");
        assert_eq!(
            action_label_or_title(&Some("Open audio".to_owned()), "Audio"),
            "Open audio"
        );
    }
}
