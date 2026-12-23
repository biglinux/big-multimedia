// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! Keyboard shortcut capture dialog.

use adw::prelude::*;
use relm4::gtk;
use relm4::gtk::{gdk, glib};
use std::cell::RefCell;
use std::rc::Rc;

use crate::layout::secondary_window::secondary_window;

/// Big Shortcut Validator alias.
pub type BigShortcutValidator = dyn Fn(&str) -> Option<String>;

fn no_shortcut_validation(_: &str) -> Option<String> {
    None
}

/// Localized strings the shortcut capture dialog needs at build
/// time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigShortcutCaptureLabels {
    /// The action in words, on the title bar and on the button that applies
    /// the captured keys.
    pub title: String,
    /// Instruction.
    pub instruction: String,
    /// Waiting.
    pub waiting: String,
    /// Reset to default.
    pub reset_to_default: String,
}

impl BigShortcutCaptureLabels {
    /// Creates a new instance.
    #[must_use]
    pub fn new(
        title: impl Into<String>,
        instruction: impl Into<String>,
        waiting: impl Into<String>,
        reset_to_default: impl Into<String>,
    ) -> Self {
        Self {
            title: title.into(),
            instruction: instruction.into(),
            waiting: waiting.into(),
            reset_to_default: reset_to_default.into(),
        }
    }
}

/// Closure bag wiring the shortcut capture dialog to the host
/// (binding formatting, validation, reset, apply).
pub struct BigShortcutCaptureHandlers<FK, FF, FR, FA> {
    /// Key to binding.
    pub key_to_binding: FK,
    /// Format binding.
    pub format_binding: FF,
    /// Validate binding.
    pub validate_binding: Rc<BigShortcutValidator>,
    /// On reset.
    pub on_reset: FR,
    /// On apply.
    pub on_apply: FA,
}

/// Present the shortcut capture dialog surface.
pub fn show_shortcut_capture_dialog<FK, FF, FR, FA>(
    transient_for: &impl IsA<gtk::Window>,
    display_name: &str,
    labels: BigShortcutCaptureLabels,
    key_to_binding: FK,
    format_binding: FF,
    on_reset: FR,
    on_apply: FA,
) where
    FK: Fn(gdk::Key, gdk::ModifierType) -> String + 'static,
    FF: Fn(&str) -> String + 'static,
    FR: Fn() + 'static,
    FA: Fn(String) + 'static,
{
    show_shortcut_capture_dialog_with_validator(
        transient_for,
        display_name,
        labels,
        BigShortcutCaptureHandlers {
            key_to_binding,
            format_binding,
            validate_binding: Rc::new(no_shortcut_validation),
            on_reset,
            on_apply,
        },
    );
}

/// Present the shortcut capture dialog with validator surface.
///
/// The keys shown apply through the button named by the title alone: Escape
/// and closing the window leave the shortcut as it was. While the field that
/// shows them has the focus it takes every key but Tab and Escape, so Space
/// and Enter can be shortcuts too; Tab goes on to the buttons.
pub fn show_shortcut_capture_dialog_with_validator<FK, FF, FR, FA>(
    transient_for: &impl IsA<gtk::Window>,
    display_name: &str,
    labels: BigShortcutCaptureLabels,
    handlers: BigShortcutCaptureHandlers<FK, FF, FR, FA>,
) where
    FK: Fn(gdk::Key, gdk::ModifierType) -> String + 'static,
    FF: Fn(&str) -> String + 'static,
    FR: Fn() + 'static,
    FA: Fn(String) + 'static,
{
    let capture_dialog = secondary_window(|builder| {
        builder
            .title(&labels.title)
            .default_width(360)
            .default_height(200)
            .transient_for(transient_for)
            .modal(true)
    });

    let toolbar_view = adw::ToolbarView::new();
    toolbar_view.add_top_bar(&big_relm4_components::layout::window_handle::header_bar(
        adw::HeaderBar::builder(),
    ));

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(16)
        .margin_start(24)
        .margin_end(24)
        .margin_top(24)
        .margin_bottom(24)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .build();

    let title = gtk::Label::builder().label(display_name).build();
    title.add_css_class("title-3");
    content.append(&title);

    let instruction = gtk::Label::builder().label(&labels.instruction).build();
    instruction.add_css_class("dim-label");
    content.append(&instruction);

    let current_display = gtk::Label::builder().label(&labels.waiting).build();
    current_display.add_css_class("monospace");
    current_display.add_css_class("title-2");
    // GtkLabel refuses the focus unless its text can be selected.
    let key_field = adw::Bin::builder()
        .child(&current_display)
        .focusable(true)
        .accessible_role(gtk::AccessibleRole::Group)
        .build();
    key_field.update_property(&[gtk::accessible::Property::Label(&labels.instruction)]);
    content.append(&key_field);

    let validation_label = gtk::Label::builder().visible(false).wrap(true).build();
    validation_label.add_css_class("error");
    content.append(&validation_label);

    let button_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .halign(gtk::Align::Center)
        .spacing(8)
        .margin_top(8)
        .build();
    let reset_button = gtk::Button::builder()
        .label(&labels.reset_to_default)
        .build();
    let set_button = gtk::Button::builder()
        .label(&labels.title)
        .sensitive(false)
        .css_classes(["suggested-action"])
        .build();
    button_box.append(&reset_button);
    button_box.append(&set_button);
    content.append(&button_box);

    toolbar_view.set_content(Some(&content));
    capture_dialog.set_content(Some(&toolbar_view));

    let captured_binding: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let BigShortcutCaptureHandlers {
        key_to_binding,
        format_binding,
        validate_binding,
        on_reset,
        on_apply,
    } = handlers;

    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed({
        let captured_binding = captured_binding.clone();
        let set_button = set_button.clone();
        move |keys, keyval, _keycode, state| {
            if is_modifier_key(keyval) || leaves_the_field(keyval, state) {
                return glib::Propagation::Proceed;
            }
            let binding = key_to_binding(keyval, state);
            let shown = format_binding(&binding);
            current_display.set_label(&shown);
            // A refused key is shown with the reason but never applied.
            let refusal = validate_binding(&binding);
            validation_label.set_label(refusal.as_deref().unwrap_or_default());
            validation_label.set_visible(refusal.is_some());
            set_button.set_sensitive(refusal.is_none());
            *captured_binding.borrow_mut() = refusal.is_none().then_some(binding);
            if let Some(field) = keys.widget() {
                field.announce(
                    refusal.as_deref().unwrap_or(&shown),
                    gtk::AccessibleAnnouncementPriority::Medium,
                );
            }
            glib::Propagation::Stop
        }
    });
    key_field.add_controller(keys);

    let dialog_weak = capture_dialog.downgrade();
    reset_button.connect_clicked({
        let dialog_weak = dialog_weak.clone();
        move |_| {
            on_reset();
            if let Some(dialog) = dialog_weak.upgrade() {
                dialog.close();
            }
        }
    });
    set_button.connect_clicked(move |_| {
        if let Some(binding) = captured_binding.take() {
            on_apply(binding);
        }
        if let Some(dialog) = dialog_weak.upgrade() {
            dialog.close();
        }
    });

    gtk::prelude::GtkWindowExt::set_focus(&capture_dialog, Some(&key_field));
    capture_dialog.present();
}

/// Tab moves the focus and a bare Escape closes the window; neither is captured.
fn leaves_the_field(keyval: gdk::Key, state: gdk::ModifierType) -> bool {
    let modified = |mask| state.intersects(mask);
    match keyval {
        gdk::Key::Tab | gdk::Key::ISO_Left_Tab => {
            !modified(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK)
        }
        gdk::Key::Escape => !modified(
            gdk::ModifierType::CONTROL_MASK
                | gdk::ModifierType::SHIFT_MASK
                | gdk::ModifierType::ALT_MASK,
        ),
        _ => false,
    }
}

pub use big_relm4_components::input::shortcut_editor::is_modifier_key;

#[cfg(test)]
mod tests {
    use super::*;
    use gtk::glib::translate::IntoGlib;

    /// The open prompt's window, its key field and its Set button.
    fn open_prompt(
        parent: &gtk::Window,
        applied: &Rc<RefCell<Vec<String>>>,
    ) -> (gtk::Window, gtk::EventControllerKey, gtk::Button) {
        let applied = applied.clone();
        show_shortcut_capture_dialog(
            parent,
            "Next Track",
            BigShortcutCaptureLabels::new("Set Shortcut", "Press keys", "Waiting", "Reset"),
            |key, _| key.name().unwrap_or_default().to_string(),
            str::to_owned,
            || {},
            move |binding| applied.borrow_mut().push(binding),
        );
        let window = gtk::Window::list_toplevels()
            .into_iter()
            .filter_map(|toplevel| toplevel.downcast::<gtk::Window>().ok())
            .find(|window| window.transient_for().as_ref() == Some(parent))
            .expect("the prompt is open");
        let keys = gtk::prelude::GtkWindowExt::focus(&window)
            .expect("the prompt has a focus")
            .observe_controllers()
            .iter::<glib::Object>()
            .flatten()
            .find_map(|controller| controller.downcast::<gtk::EventControllerKey>().ok())
            .expect("the first focus takes the keys");
        let set = big_gtk_kit::widget_tree::subtree(&window)
            .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
            .find(|button| button.label().as_deref() == Some("Set Shortcut"))
            .expect("a Set button");
        (window, keys, set)
    }

    fn press(keys: &gtk::EventControllerKey, key: gdk::Key) -> bool {
        let state = gdk::ModifierType::empty();
        keys.emit_by_name("key-pressed", &[&key.into_glib(), &0_u32, &state])
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn set_button_applies_captured_keys() {
        gtk::init().expect("isolated GTK session");
        adw::init().expect("libadwaita");
        let parent = gtk::Window::new();
        let applied = Rc::new(RefCell::new(Vec::new()));

        let (window, keys, set) = open_prompt(&parent, &applied);
        assert!(!set.is_sensitive());
        assert!(!press(&keys, gdk::Key::Tab), "Tab moves the focus");
        assert!(!press(&keys, gdk::Key::Escape), "Escape closes the window");
        assert!(press(&keys, gdk::Key::space), "Space can be a shortcut");
        assert!(set.is_sensitive());
        window.close();
        assert!(applied.borrow().is_empty(), "closing applies nothing");

        let (_, keys, set) = open_prompt(&parent, &applied);
        press(&keys, gdk::Key::F8);
        set.emit_clicked();
        assert_eq!(*applied.borrow(), ["F8"]);
        parent.destroy();
    }

    #[test]
    fn modifier_keys_are_ignored() {
        assert!(is_modifier_key(gdk::Key::Shift_L));
        assert!(is_modifier_key(gdk::Key::Control_R));
        assert!(is_modifier_key(gdk::Key::Alt_L));
        assert!(is_modifier_key(gdk::Key::Super_R));
        // AltGr: recorded as the shortcut's key before the kit's list.
        assert!(is_modifier_key(gdk::Key::ISO_Level3_Shift));
        assert!(!is_modifier_key(gdk::Key::a));
    }
}
