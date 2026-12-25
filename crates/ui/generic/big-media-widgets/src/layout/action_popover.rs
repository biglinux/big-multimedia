// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! The players' flat action popovers: an icon button that opens the rows of
//! big-gtk-kit's `hamburger_menu::build_flat_action_popover`, and the same items
//! as a `GMenuModel`.

use std::cell::Cell;
use std::rc::Rc;

use relm4::gtk;
use relm4::gtk::prelude::*;
use relm4::gtk::{gio, glib};

const ACTION_POPOVER_QDATA_KEY: &str = "big-action-popover";

use big_relm4_components::layout::hamburger_menu::{BigMenuActionItem, build_flat_action_popover};

/// Specification for a native hamburger menu button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigHamburgerMenuSpec {
    /// Symbolic icon name shown inside the button.
    pub icon_name: String,
    /// Tooltip and accessible label for the icon-only button.
    pub label: String,
    /// CSS classes applied to the menu button.
    pub css_classes: Vec<String>,
    /// Flat ordered menu items.
    pub items: Vec<BigMenuActionItem>,
}

/// Accessible button that opens a flat action popover.
#[derive(Debug, Clone)]
pub struct BigActionPopoverButton {
    root: gtk::Box,
    popover: gtk::Popover,
}

impl BigActionPopoverButton {
    /// The root container that must be inserted into the widget tree.
    #[must_use]
    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    /// The popover opened by the button.
    #[must_use]
    pub fn popover(&self) -> &gtk::Popover {
        &self.popover
    }
}

impl BigHamburgerMenuSpec {
    /// Create a standard hamburger spec with the `open-menu-symbolic` icon.
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            icon_name: "open-menu-symbolic".to_owned(),
            label: label.into(),
            css_classes: Vec::new(),
            items: Vec::new(),
        }
    }

    /// Override the symbolic icon name.
    #[must_use]
    pub fn icon_name(mut self, icon_name: impl Into<String>) -> Self {
        self.icon_name = icon_name.into();
        self
    }

    /// Replace the CSS class list.
    #[must_use]
    pub fn css_classes<I, S>(mut self, classes: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.css_classes = classes.into_iter().map(Into::into).collect();
        self
    }

    /// Replace the menu item list.
    #[must_use]
    pub fn items<I>(mut self, items: I) -> Self
    where
        I: IntoIterator<Item = BigMenuActionItem>,
    {
        self.items = items.into_iter().collect();
        self
    }
}

/// Build a flat native `GMenuModel` from ordered action items.
#[must_use]
pub fn build_flat_menu_model(items: &[BigMenuActionItem]) -> gio::Menu {
    let menu = gio::Menu::new();
    for item in items {
        menu.append(Some(&item.label), Some(&item.action));
    }
    menu
}

/// Build an AT-SPI-actionable button that opens a flat action popover.
#[must_use]
pub fn build_flat_action_popover_button(spec: &BigHamburgerMenuSpec) -> BigActionPopoverButton {
    let class_refs = spec
        .css_classes
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    let button = big_gtk_kit::tooltip::icon_button(&spec.icon_name, &spec.label, &class_refs);
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    root.set_valign(gtk::Align::Center);
    root.append(&button);
    let popover = build_flat_action_popover(&button, &spec.items);
    return_focus_on_choice(&button, &popover);
    attach_popover_to_button_with_parent(&root, &button, &popover);
    BigActionPopoverButton { root, popover }
}

/// Give the keyboard back to `button`, which opens the menu, before a row's
/// action opens a dialog, which returns it to who had it.
fn return_focus_on_choice(button: &gtk::Button, popover: &gtk::Popover) {
    let Some(rows) = popover.child() else {
        return;
    };
    for row in big_gtk_kit::widget_tree::children(&rows).filter_map(|row| row.downcast().ok()) {
        let row: gtk::Button = row;
        let button = button.downgrade();
        row.connect_clicked(move |_| {
            if let Some(button) = button.upgrade() {
                button.grab_focus();
            }
        });
    }
}

/// Parent `popover` to `button` and open it when the button is activated.
pub fn attach_popover_to_button(button: &gtk::Button, popover: &gtk::Popover) {
    attach_popover_to_button_with_parent(button, button, popover);
}

/// Parent `popover` to a layout-managed root and open it from `button`, which
/// gets the keyboard back when Escape closes it.
pub fn attach_popover_to_button_with_parent(
    popover_parent: &impl IsA<gtk::Widget>,
    button: &gtk::Button,
    popover: &gtk::Popover,
) {
    popover.set_parent(popover_parent.as_ref());
    unsafe {
        // SAFETY: this module is the only writer for ACTION_POPOVER_QDATA_KEY,
        // and the value is always a strong gtk::Popover reference tied to the
        // parent lifetime. GLib drops the stored value when the parent finalizes.
        popover_parent
            .as_ref()
            .set_data(ACTION_POPOVER_QDATA_KEY, popover.clone());
    }
    big_relm4_components::feedback::popover_lifecycle::unparent_popover_on_parent_teardown(
        popover_parent.as_ref(),
        popover,
    );
    {
        let popover = popover.clone();
        button.connect_clicked(move |_| {
            if popover.is_mapped() {
                popover.popdown();
            } else {
                popover.popup();
            }
        });
    }
    return_focus_on_escape(button, popover);
}

fn return_focus_on_escape(button: &gtk::Button, popover: &gtk::Popover) {
    let dismissed = Rc::new(Cell::new(false));
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed({
        let dismissed = Rc::clone(&dismissed);
        move |_, key, _, _| {
            dismissed.set(key == gtk::gdk::Key::Escape);
            glib::Propagation::Proceed
        }
    });
    popover.add_controller(keys);
    let button = button.downgrade();
    popover.connect_closed(move |_| {
        if !dismissed.take() {
            return;
        }
        // GTK moves the focus itself after this signal.
        let button = button.clone();
        glib::idle_add_local_once(move || {
            if let Some(button) = button.upgrade() {
                button.grab_focus();
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn chosen_row_runs_its_action_and_returns_the_focus() {
        gtk::init().unwrap();
        let window = gtk::Window::new();
        let ran = Rc::new(Cell::new(false));
        let action = gio::SimpleAction::new("open", None);
        action.connect_activate({
            let ran = ran.clone();
            move |_, _| ran.set(true)
        });
        let group = gio::SimpleActionGroup::new();
        group.add_action(&action);
        window.insert_action_group("test", Some(&group));
        let item = BigMenuActionItem::new("Open", "test.open");
        let menu =
            build_flat_action_popover_button(&BigHamburgerMenuSpec::new("Menu").items([item]));
        window.set_child(Some(&menu.root));
        window.present();
        let context = glib::MainContext::default();
        while !window.is_mapped() {
            context.iteration(true);
        }
        menu.popover.popup();
        let row = menu.popover.child().unwrap().first_child();
        row.and_downcast::<gtk::Button>().unwrap().emit_clicked();
        while !ran.get() {
            context.iteration(true);
        }
        assert_eq!(
            gtk::prelude::GtkWindowExt::focus(&window),
            menu.root.first_child(),
            "the button that opened the menu"
        );
        window.destroy();
    }

    #[test]
    fn hamburger_spec_defaults_to_open_menu_icon() {
        let spec = BigHamburgerMenuSpec::new("Main Menu");

        assert_eq!(spec.icon_name, "open-menu-symbolic");
        assert_eq!(spec.label, "Main Menu");
        assert!(spec.css_classes.is_empty());
        assert!(spec.items.is_empty());
    }
}
