// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! Keys of a `GtkListBox` whose rows act instead of being selected.

use relm4::gtk;
use relm4::gtk::prelude::*;

/// Have Space activate the focused row of `list`, as Return does. GTK toggles
/// the selection with it, which a list without one ignores.
pub fn activate_rows_on_space(list: &gtk::ListBox) {
    let activate = gtk::CallbackAction::new(|list, _| {
        let row = list.focus_child().filter(gtk::Widget::has_focus);
        row.is_some_and(|row| row.activate()).into()
    });
    let keys = gtk::ShortcutController::new();
    for key in ["space", "KP_Space"] {
        let trigger = gtk::ShortcutTrigger::parse_string(key);
        keys.add_shortcut(gtk::Shortcut::new(trigger, Some(activate.clone())));
    }
    list.add_controller(keys);
}
