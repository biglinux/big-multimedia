// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! Tests for desktop integration helpers.

use super::*;
use gtk::prelude::*;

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
