//! The actions of a window, each telling the window what to do.

use gtk::prelude::*;
use gtk::{gio, glib};
use relm4::Sender;

/// The action `name`, which sends what `act` gives.
pub fn action<Message: 'static>(
    input: &Sender<Message>,
    name: &str,
    act: fn() -> Message,
) -> gio::ActionEntry<adw::ApplicationWindow> {
    let input = input.clone();
    gio::ActionEntry::builder(name)
        .activate(move |_: &adw::ApplicationWindow, _, _| {
            let _ = input.send(act());
        })
        .build()
}

/// The action `name`, which takes the id of what it is about.
pub fn action_on_id<Message: 'static>(
    input: &Sender<Message>,
    name: &str,
    act: impl Fn(u64) -> Message + 'static,
) -> gio::ActionEntry<adw::ApplicationWindow> {
    let input = input.clone();
    gio::ActionEntry::builder(name)
        .parameter_type(Some(glib::VariantTy::UINT64))
        .activate(move |_: &adw::ApplicationWindow, _, id| {
            if let Some(id) = id.and_then(glib::Variant::get) {
                let _ = input.send(act(id));
            }
        })
        .build()
}

/// The action `name`, which is on or off and says so with `act`.
pub fn switch_action<Message: 'static>(
    input: &Sender<Message>,
    name: &str,
    is_on: bool,
    act: fn(bool) -> Message,
) -> gio::ActionEntry<adw::ApplicationWindow> {
    let input = input.clone();
    gio::ActionEntry::builder(name)
        .state(is_on.to_variant())
        .change_state(move |_: &adw::ApplicationWindow, action, state| {
            if let Some(state) = state {
                action.set_state(state);
                let _ = input.send(act(state.get().unwrap_or(false)));
            }
        })
        .build()
}
