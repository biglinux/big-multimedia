// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! Debounced GTK input signal helpers.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use big_gtk_kit::timer::OnceTimer;
use relm4::gtk;
use relm4::gtk::prelude::*;

thread_local! {
    /// The controls whose change waits.
    static WAITING: RefCell<Vec<Resting>> = const { RefCell::new(Vec::new()) };
}

/// The change a control makes once it rests.
#[derive(Clone, Default)]
pub struct Resting {
    timer: OnceTimer,
    change: Rc<RefCell<Option<Box<dyn FnOnce()>>>>,
}

impl Resting {
    /// Run `change` once the control rests for `delay`, in place of the one
    /// that waits.
    pub fn arm(&self, delay: Duration, change: impl FnOnce() + 'static) {
        let waited = self.change.borrow_mut().replace(Box::new(change));
        if waited.is_none() {
            WAITING.with_borrow_mut(|waiting| waiting.push(self.clone()));
        }
        let resting = self.clone();
        self.timer.arm(delay, move || {
            WAITING.with_borrow_mut(|waiting| {
                waiting.retain(|other| !Rc::ptr_eq(&other.change, &resting.change));
            });
            resting.run();
        });
    }

    fn run(&self) {
        let change = self.change.take();
        if let Some(change) = change {
            change();
        }
    }
}

/// Make every change that waits now, before what the controls act on is
/// another.
pub fn finish_resting() {
    for resting in WAITING.take() {
        resting.timer.cancel();
        resting.run();
    }
}

/// Connect `adjustment.value-changed` so `on_value` only fires after
/// the user stops moving the control for `delay`. Avoids storms of
/// updates from sliders and spin buttons.
pub fn connect_debounced_adjustment(
    adjustment: &gtk::Adjustment,
    delay: Duration,
    on_value: impl Fn(f64) + 'static,
) {
    let resting = Resting::default();
    let on_value = Rc::new(on_value);
    adjustment.connect_value_changed(move |adjustment| {
        let value = adjustment.value();
        let on_value = on_value.clone();
        resting.arm(delay, move || on_value(value));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// Only the last change of each control is made, and once.
    #[test]
    fn waiting_changes_can_be_finished() {
        let made = Rc::new(RefCell::new(Vec::new()));
        let controls = [Resting::default(), Resting::default()];
        for (control, value) in [(0, 1), (1, 2), (0, 3)] {
            let made = Rc::clone(&made);
            let wait = Duration::from_secs(60);
            controls[control].arm(wait, move || made.borrow_mut().push(value));
        }
        finish_resting();
        finish_resting();
        assert_eq!(*made.borrow(), [3, 2]);

        let fired = Rc::new(Cell::new(0));
        let count = Rc::clone(&fired);
        controls[0].arm(Duration::ZERO, move || count.set(count.get() + 1));
        while fired.get() == 0 {
            gtk::glib::MainContext::default().iteration(true);
        }
        finish_resting();
        assert_eq!(fired.get(), 1);
    }
}
