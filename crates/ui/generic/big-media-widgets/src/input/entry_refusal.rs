// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! Why an entry row does not take the text typed in it.

use relm4::adw;
use relm4::adw::prelude::*;
use relm4::gtk;

/// Show `refusal` on `row`, or that its text is taken: then the row has its
/// own `title` again. The words go in the title, where touch and a screen
/// reader find them too.
pub fn show_refusal(row: &adw::EntryRow, title: &str, refusal: Option<&str>) {
    row.set_title(refusal.unwrap_or(title));
    if refusal.is_some() {
        row.add_css_class("error");
        row.update_state(&[gtk::accessible::State::Invalid(
            gtk::AccessibleInvalidState::True,
        )]);
    } else {
        row.remove_css_class("error");
        row.reset_state(gtk::AccessibleState::Invalid);
    }
}
