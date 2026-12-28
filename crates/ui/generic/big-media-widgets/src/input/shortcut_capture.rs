// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! Keyboard shortcut capture dialog.

use adw::prelude::*;
use big_relm4_components::feedback::announce::announce_from_window;
use relm4::gtk;
use relm4::gtk::{gdk, glib};
use std::cell::RefCell;
use std::rc::Rc;

use crate::layout::secondary_window::secondary_window;

/// Why a binding cannot be used, or `None` when it can.
pub type BigShortcutValidator = dyn Fn(&str) -> Option<String>;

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
    /// Sentence naming the shortcut that already has the keys, with `{owner}`.
    pub conflict: String,
}

impl BigShortcutCaptureLabels {
    /// Creates a new instance.
    #[must_use]
    pub fn new(
        title: impl Into<String>,
        instruction: impl Into<String>,
        waiting: impl Into<String>,
        reset_to_default: impl Into<String>,
        conflict: impl Into<String>,
    ) -> Self {
        Self {
            title: title.into(),
            instruction: instruction.into(),
            waiting: waiting.into(),
            reset_to_default: reset_to_default.into(),
            conflict: conflict.into(),
        }
    }
}

/// Closure bag wiring the shortcut capture dialog to the host
/// (binding formatting, validation, reset, apply).
pub struct BigShortcutCaptureHandlers<FK, FF, FA> {
    /// Key to binding.
    pub key_to_binding: FK,
    /// Format binding.
    pub format_binding: FF,
    /// The binding that Reset to Default gives back.
    pub default_binding: String,
    /// Refuses a binding, the default one included, with the reason to show.
    pub validate_binding: Rc<BigShortcutValidator>,
    /// Takes the accepted binding, or the default one on Reset to Default.
    pub on_apply: FA,
}

/// Present the shortcut capture dialog surface.
///
/// The keys shown apply through the button named by the title alone: Escape
/// and closing the window leave the shortcut as it was. While the field that
/// shows them has the focus it takes every key but Tab and Escape, so Space
/// and Enter can be shortcuts too; Tab goes on to the buttons.
pub fn show_shortcut_capture_dialog<FK, FF, FA>(
    transient_for: &impl IsA<gtk::Window>,
    display_name: &str,
    labels: BigShortcutCaptureLabels,
    handlers: BigShortcutCaptureHandlers<FK, FF, FA>,
) where
    FK: Fn(gdk::Key, gdk::ModifierType) -> String + 'static,
    FF: Fn(&str) -> String + 'static,
    FA: Fn(String) + 'static,
{
    let prompt = capture_prompt(display_name, &labels);
    let capture_dialog = prompt_window(transient_for, &labels.title, &prompt.content);
    let captured_binding: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    // Shows a binding, or the reason it is refused, and captures one it accepts.
    let capture: Rc<dyn Fn(&gtk::Widget, String)> = Rc::new({
        let captured_binding = captured_binding.clone();
        let shown = prompt.shown.clone();
        move |focus, binding| {
            let refusal = (handlers.validate_binding)(&binding);
            shown.show(
                focus,
                &(handlers.format_binding)(&binding),
                refusal.as_deref(),
            );
            *captured_binding.borrow_mut() = refusal.is_none().then_some(binding);
        }
    });
    take_keys(&prompt.key_field, {
        let capture = capture.clone();
        move |field, keyval, state| capture(field, (handlers.key_to_binding)(keyval, state))
    });

    let dialog_weak = capture_dialog.downgrade();
    let apply_captured = Rc::new(move || {
        let Some(binding) = captured_binding.take() else {
            return;
        };
        (handlers.on_apply)(binding);
        if let Some(dialog) = dialog_weak.upgrade() {
            dialog.close();
        }
    });
    prompt.reset_button.connect_clicked({
        let apply_captured = apply_captured.clone();
        move |button| {
            // Another action may have taken the default keys since.
            capture(button.upcast_ref(), handlers.default_binding.clone());
            apply_captured();
        }
    });
    prompt
        .shown
        .set_button
        .connect_clicked(move |_| apply_captured());

    gtk::prelude::GtkWindowExt::set_focus(&capture_dialog, Some(&prompt.key_field));
    capture_dialog.present();
}

fn prompt_window(
    transient_for: &impl IsA<gtk::Window>,
    title: &str,
    content: &gtk::Box,
) -> adw::Window {
    let toolbar_view = adw::ToolbarView::new();
    toolbar_view.add_top_bar(&big_relm4_components::layout::window_handle::header_bar(
        adw::HeaderBar::builder(),
    ));
    toolbar_view.set_content(Some(content));
    let window = secondary_window(|builder| {
        builder
            .title(title)
            .default_width(360)
            .default_height(200)
            .transient_for(transient_for)
            .modal(true)
    });
    window.set_content(Some(&toolbar_view));
    window
}

/// Hands `captured` every key pressed on the field that does not leave it.
/// Keys with Super are the desktop's, and the players ignore Super.
fn take_keys(
    field: &gtk::Button,
    captured: impl Fn(&gtk::Widget, gdk::Key, gdk::ModifierType) + 'static,
) {
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |keys, keyval, _keycode, state| {
        if is_modifier_key(keyval)
            || leaves_the_field(keyval, state)
            || state.contains(gdk::ModifierType::SUPER_MASK)
        {
            return glib::Propagation::Proceed;
        }
        if let Some(field) = keys.widget() {
            captured(&field, keyval, state);
        }
        glib::Propagation::Stop
    });
    field.add_controller(keys);
}

/// What the prompt shows: the field that takes the keys and the two buttons.
struct CapturePrompt {
    content: gtk::Box,
    key_field: gtk::Button,
    reset_button: gtk::Button,
    shown: ShownKeys,
}

/// The widgets that follow the keys. The key field and the reset button hold
/// these in their handlers, so neither belongs here.
#[derive(Clone)]
struct ShownKeys {
    binding: gtk::Label,
    refusal_reason: gtk::Label,
    set_button: gtk::Button,
}

impl ShownKeys {
    /// Shows the keys and why they are refused, and says it from `focus`.
    fn show(&self, focus: &gtk::Widget, keys: &str, refusal: Option<&str>) {
        self.binding.set_label(keys);
        self.refusal_reason.set_label(refusal.unwrap_or_default());
        self.refusal_reason.set_visible(refusal.is_some());
        self.set_button.set_sensitive(refusal.is_none());
        announce_from_window(
            focus,
            refusal.unwrap_or(keys),
            gtk::AccessibleAnnouncementPriority::Medium,
        );
    }
}

fn capture_prompt(display_name: &str, labels: &BigShortcutCaptureLabels) -> CapturePrompt {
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

    let shown_binding = gtk::Label::builder().label(&labels.waiting).build();
    shown_binding.add_css_class("monospace");
    shown_binding.add_css_class("title-2");
    // Tab never stops at a focusable GtkBox or AdwBin: they pass the focus to
    // their child, and GtkLabel refuses it.
    let key_field = gtk::Button::builder()
        .child(&shown_binding)
        .halign(gtk::Align::Center)
        .css_classes(["flat"])
        .accessible_role(gtk::AccessibleRole::Group)
        .build();
    key_field.update_property(&[gtk::accessible::Property::Label(&labels.instruction)]);
    content.append(&key_field);

    let refusal_reason = gtk::Label::builder().visible(false).wrap(true).build();
    refusal_reason.add_css_class("error");
    content.append(&refusal_reason);

    let reset_button = gtk::Button::builder()
        .label(&labels.reset_to_default)
        .build();
    let set_button = gtk::Button::builder()
        .label(&labels.title)
        .sensitive(false)
        .css_classes(["suggested-action"])
        .build();
    content.append(&button_row(&reset_button, &set_button));

    CapturePrompt {
        content,
        key_field,
        reset_button,
        shown: ShownKeys {
            binding: shown_binding,
            refusal_reason,
            set_button,
        },
    }
}

fn button_row(reset_button: &gtk::Button, set_button: &gtk::Button) -> gtk::Box {
    let row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .halign(gtk::Align::Center)
        .spacing(8)
        .margin_top(8)
        .build();
    row.append(reset_button);
    row.append(set_button);
    row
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

    /// The open prompt's window, its key field and its Set button. Its default
    /// key, `e`, is taken.
    fn open_prompt(
        parent: &gtk::Window,
        applied: &Rc<RefCell<Vec<String>>>,
    ) -> (gtk::Window, gtk::EventControllerKey, gtk::Button) {
        let applied = applied.clone();
        show_shortcut_capture_dialog(
            parent,
            "Next Track",
            BigShortcutCaptureLabels::new(
                "Set Shortcut",
                "Press keys",
                "Waiting",
                "Reset",
                "{owner}",
            ),
            BigShortcutCaptureHandlers {
                key_to_binding: |key: gdk::Key, _| key.name().unwrap_or_default().to_string(),
                format_binding: str::to_owned,
                default_binding: "e".to_string(),
                validate_binding: Rc::new(|binding| (binding == "e").then(|| "taken".to_string())),
                on_apply: move |binding| applied.borrow_mut().push(binding),
            },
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
    #[ignore = "requires an isolated GTK session"]
    fn taken_keys_wait_for_others() {
        gtk::init().expect("isolated GTK session");
        adw::init().expect("libadwaita");
        let parent = gtk::Window::new();
        let applied = Rc::new(RefCell::new(Vec::new()));
        let (window, keys, set) = open_prompt(&parent, &applied);

        press(&keys, gdk::Key::F8);
        press(&keys, gdk::Key::e);
        assert!(!set.is_sensitive());
        let reset = set.prev_sibling().and_downcast::<gtk::Button>();
        reset.expect("the Reset button").emit_clicked();
        assert!(window.is_visible(), "the refusal stays on screen");

        // Tab follows where the widgets are, known once they are laid out.
        let field = keys.widget().expect("the key field");
        let start = std::time::Instant::now();
        while field.width() == 0 {
            assert!(start.elapsed().as_secs() < 5, "the window is not laid out");
            glib::MainContext::default().iteration(false);
        }
        let field = Some(field);
        let focus = || gtk::prelude::GtkWindowExt::focus(&window);
        assert!(window.child_focus(gtk::DirectionType::TabForward));
        assert_ne!(focus(), field, "Tab leaves the field");
        assert!(window.child_focus(gtk::DirectionType::TabBackward));
        assert_eq!(focus(), field, "Shift+Tab comes back to the field");

        press(&keys, gdk::Key::F9);
        set.emit_clicked();
        assert_eq!(*applied.borrow(), ["F9"]);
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
