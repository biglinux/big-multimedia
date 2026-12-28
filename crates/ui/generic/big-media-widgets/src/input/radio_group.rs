// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! Toggle buttons of one group that the keyboard treats as a radio group, and
//! the tile such a choice may be.

use relm4::gtk;
use relm4::gtk::glib;
use relm4::gtk::prelude::*;
use std::rc::Rc;

/// Make `buttons`, toggle buttons already in one group, a single Tab stop:
/// the chosen one, or the first while none is. The arrow keys choose the
/// next or previous shown button, wrapping, as a click would, and the
/// buttons report checked as radio buttons do. Build them with
/// [`gtk::AccessibleRole::Radio`], which cannot change later.
pub fn make_radio_group(buttons: &[gtk::ToggleButton]) {
    let group: Rc<[glib::WeakRef<gtk::ToggleButton>]> =
        buttons.iter().map(ObjectExt::downgrade).collect();
    let refresh = {
        let group = Rc::clone(&group);
        move || {
            let buttons: Vec<gtk::ToggleButton> =
                group.iter().filter_map(glib::WeakRef::upgrade).collect();
            let none_chosen = !buttons.iter().any(ToggleButtonExt::is_active);
            for (index, button) in buttons.iter().enumerate() {
                let active = button.is_active();
                button.set_focusable(active || (none_chosen && index == 0));
                button.update_state(&[gtk::accessible::State::Checked(if active {
                    gtk::AccessibleTristate::True
                } else {
                    gtk::AccessibleTristate::False
                })]);
            }
        }
    };
    refresh();
    let refresh = Rc::new(refresh);
    for button in buttons {
        let refresh = Rc::clone(&refresh);
        button.connect_toggled(move |_| refresh());
        let keys = gtk::EventControllerKey::new();
        let group = Rc::clone(&group);
        keys.connect_key_pressed(move |keys, key, _, _| {
            let forward = match key {
                gtk::gdk::Key::Left
                | gtk::gdk::Key::KP_Left
                | gtk::gdk::Key::Up
                | gtk::gdk::Key::KP_Up => false,
                gtk::gdk::Key::Right
                | gtk::gdk::Key::KP_Right
                | gtk::gdk::Key::Down
                | gtk::gdk::Key::KP_Down => true,
                _ => return glib::Propagation::Proceed,
            };
            if let Some(from) = keys.widget() {
                choose_next(&group, &from, forward);
            }
            glib::Propagation::Stop
        });
        button.add_controller(keys);
    }
}

/// A choice shown by a picture: `scene` over `caption`, `spacing` apart, with a
/// check on the scene while chosen. A radio button named by the caption, for
/// [`make_radio_group`]. The program's stylesheet draws the classes
/// `choice-tile`, `tile-scene` and `tile-check`.
pub fn choice_tile(
    scene: &impl IsA<gtk::Widget>,
    caption: &gtk::Label,
    spacing: i32,
) -> gtk::ToggleButton {
    scene.add_css_class("tile-scene");
    let check = gtk::Image::builder()
        .icon_name("object-select-symbolic")
        .halign(gtk::Align::End)
        .valign(gtk::Align::Start)
        .margin_top(4)
        .margin_end(4)
        .css_classes(["tile-check"])
        .build();
    let overlay = gtk::Overlay::builder().child(scene).build();
    overlay.add_overlay(&check);
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(spacing)
        .build();
    content.append(&overlay);
    content.append(caption);
    let tile = gtk::ToggleButton::builder()
        .child(&content)
        .css_classes(["flat", "choice-tile"])
        .accessible_role(gtk::AccessibleRole::Radio)
        .build();
    tile.update_property(&[gtk::accessible::Property::Label(&caption.label())]);
    tile.bind_property("active", &check, "visible")
        .sync_create()
        .build();
    tile
}

/// Choose the shown button after `from` in `group`, or before it, wrapping,
/// and give it the keyboard.
fn choose_next(group: &[glib::WeakRef<gtk::ToggleButton>], from: &gtk::Widget, forward: bool) {
    let shown: Vec<gtk::ToggleButton> = group
        .iter()
        .filter_map(glib::WeakRef::upgrade)
        .filter(|button| button.is_mapped() && button.is_sensitive())
        .collect();
    let Some(current) = shown.iter().position(|button| button == from) else {
        return;
    };
    let next = if forward {
        (current + 1) % shown.len()
    } else {
        (current + shown.len() - 1) % shown.len()
    };
    if let Some(target) = shown.get(next) {
        if !target.is_active() {
            target.emit_clicked();
        }
        target.grab_focus();
    }
}
