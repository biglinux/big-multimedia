//! A field that shows a time and takes another one typed.

use std::cell::RefCell;
use std::rc::Rc;

use big_media_components::time::parse_playback_time;
use gtk::prelude::*;

use super::super::keyboard::undo_from_entry;
use super::CutAction;
use super::clock::clock_text;

/// Room for "0:00:00.0", so the time does not move its row.
pub(super) const TIME_CHARS: i32 = 9;

/// Enter, or leaving the field, takes the time typed; a text that is no time
/// stays marked for the person to correct.
#[derive(Clone)]
pub(in crate::video::ui) struct TimeEntry {
    pub(in crate::video::ui) entry: gtk::Entry,
    /// The time as last written, rounded: any other text was typed.
    shown: Rc<RefCell<String>>,
    typed: Rc<dyn Fn(f64)>,
}

impl TimeEntry {
    /// `typed` takes the seconds, and `act` undo and redo while nothing typed
    /// waits in the field called `name`.
    pub(in crate::video::ui) fn new(
        name: &str,
        act: impl Fn(CutAction) + 'static,
        typed: impl Fn(f64) + 'static,
    ) -> Self {
        let entry = gtk::Entry::builder()
            .css_classes(["numeric"])
            .width_chars(TIME_CHARS)
            .max_width_chars(TIME_CHARS)
            .xalign(0.5)
            .build();
        entry.update_property(&[gtk::accessible::Property::Label(name)]);
        let field = Self {
            entry,
            shown: Rc::default(),
            typed: Rc::new(typed),
        };
        let commit = {
            let (shown, typed) = (Rc::clone(&field.shown), Rc::clone(&field.typed));
            move |entry: &gtk::Entry| commit(entry, &shown, &*typed)
        };
        field.entry.connect_activate(commit.clone());
        let focus = gtk::EventControllerFocus::new();
        focus.connect_leave({
            let entry = field.entry.downgrade();
            move |_| {
                if let Some(entry) = entry.upgrade() {
                    commit(&entry);
                }
            }
        });
        field.entry.add_controller(focus);
        let shown = Rc::clone(&field.shown);
        let is_untouched = move |entry: &gtk::Entry| *shown.borrow() == entry.text().as_str();
        undo_from_entry(&field.entry, is_untouched, act);
        field
    }

    pub(in crate::video::ui) fn show(&self, time: f64) {
        let text = clock_text(time);
        if self.entry.text() != text {
            self.entry.set_text(&text);
        }
        self.shown.replace(text);
        self.entry.remove_css_class("error");
    }

    /// Show a time that goes on by itself, unless another one is being typed.
    pub(in crate::video::ui) fn follow(&self, time: f64) {
        let is_held = self.entry.focus_child().is_some();
        if is_held && *self.shown.borrow() != self.entry.text().as_str() {
            return;
        }
        let was = self.entry.text();
        self.show(time);
        // Typing replaces all of it, wherever it was when the first key came.
        if is_held && self.entry.text() != was {
            self.entry.select_region(0, -1);
        }
    }

    /// The seconds in the field, shown or typed.
    pub(in crate::video::ui) fn second(&self) -> Option<f64> {
        parse_playback_time(&self.entry.text())
    }

    /// Take what is typed. A click on a button leaves the focus, and so a time
    /// just typed, in the field.
    pub(in crate::video::ui) fn commit(&self) {
        commit(&self.entry, &self.shown, &*self.typed);
    }
}

fn commit(entry: &gtk::Entry, shown: &RefCell<String>, typed: &dyn Fn(f64)) {
    let text = entry.text();
    if *shown.borrow() == text.as_str() {
        return;
    }
    match parse_playback_time(&text) {
        Some(time) => typed(time),
        None => entry.add_css_class("error"),
    }
}
