// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! Debounced GTK input signal helpers.

use relm4::gtk;
use relm4::gtk::prelude::*;
use std::rc::Rc;
use std::time::Duration;

/// Connect `adjustment.value-changed` so `on_value` only fires after
/// the user stops moving the control for `delay`. Avoids storms of
/// updates from sliders and spin buttons.
pub fn connect_debounced_adjustment(
    adjustment: &gtk::Adjustment,
    delay: Duration,
    on_value: impl Fn(f64) + 'static,
) {
    let debouncer = big_gtk_kit::timer::OnceTimer::new();
    let on_value = Rc::new(on_value);
    adjustment.connect_value_changed(move |adjustment| {
        let value = adjustment.value();
        let on_value = on_value.clone();
        debouncer.arm(delay, move || on_value(value));
    });
}
