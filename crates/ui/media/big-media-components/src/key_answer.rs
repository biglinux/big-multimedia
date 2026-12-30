// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! What a screen reader is told of a key that changes what plays: the place
//! or the level it left, which the controls show and nothing says.

use std::time::Duration;

use big_gtk_kit::timer::OnceTimer;
use big_relm4_components::feedback::announce::announce_from_window;
use gtk::prelude::*;

/// How long the keys rest before their answer is said.
const RESTED: Duration = Duration::from_millis(300);

/// Says where a row of keys ended, not every step of a key held down.
#[derive(Clone, Default)]
pub struct KeyAnswer(OnceTimer);

impl KeyAnswer {
    /// Say what `answer` reads from `widget` once the keys rest, if anything,
    /// in place of the answer that waits.
    pub fn say_rested<W: IsA<gtk::Widget>>(
        &self,
        widget: &W,
        answer: impl FnOnce(&W) -> Option<String> + 'static,
    ) {
        let widget = widget.downgrade();
        self.0.arm(RESTED, move || {
            if let Some(widget) = widget.upgrade()
                && let Some(answer) = answer(&widget)
            {
                announce(&widget, &answer);
            }
        });
    }

    /// Say `answer` at once, in place of the one that waits.
    pub fn say(&self, widget: &impl IsA<gtk::Widget>, answer: &str) {
        self.0.cancel();
        announce(widget, answer);
    }
}

fn announce(widget: &impl IsA<gtk::Widget>, text: &str) {
    announce_from_window(widget, text, gtk::AccessibleAnnouncementPriority::Medium);
}
