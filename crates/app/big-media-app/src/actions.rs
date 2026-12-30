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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg_attr(miri, ignore)]
    fn install_action_runs_callback() {
        use std::cell::Cell;
        use std::rc::Rc;

        let group = gio::SimpleActionGroup::new();
        let called = Rc::new(Cell::new(false));
        let called_clone = called.clone();
        install_action(&group, "demo", move || called_clone.set(true));

        group.activate_action("demo", None);

        assert!(called.get());
    }
}
