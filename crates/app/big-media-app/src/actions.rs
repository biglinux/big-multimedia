// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! GIO action and accelerator installers.

use gtk::gio;
use gtk::prelude::*;
use relm4::gtk;

/// Register a parameterless [`gio::SimpleAction`], enabled, on `action_map`.
/// [`gio::SimpleAction::set_enabled`] on the returned action drives the
/// sensitivity of every widget bound to it.
pub fn install_action(
    action_map: &impl IsA<gio::ActionMap>,
    name: &str,
    on_activate: impl Fn() + 'static,
) -> gio::SimpleAction {
    let action = gio::SimpleAction::new(name, None);
    action.connect_activate(move |_, _| on_activate());
    action_map.add_action(&action);
    action
}
