//! The button that asks for files.

use gtk::prelude::*;

/// A button `name` with a plus beside it, for the action `win.add-files`, and
/// its face, whose label leaves in a narrow window.
#[must_use]
pub fn add_button(name: &str) -> (gtk::Button, adw::ButtonContent) {
    let face = adw::ButtonContent::builder()
        .icon_name("list-add-symbolic")
        .label(name)
        .build();
    let add = gtk::Button::builder()
        .child(&face)
        .action_name("win.add-files")
        .build();
    add.update_property(&[gtk::accessible::Property::Label(name)]);
    (add, face)
}
