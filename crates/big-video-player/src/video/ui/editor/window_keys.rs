//! The keys and the actions of the editor's window.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use big_converter_ui::{Key, Named, action, action_on_id, show_keys};
use big_media_data::i18n::gettext_noop;
use big_media_data::settings::{Settings, keys};
use big_media_runtime::playback_shortcuts::ShortcutKeys;
use gtk::{gdk, gio, glib};

use super::Input;
use super::row::timeline::Timeline;
use crate::video::keybindings::{SHORTCUTS, build_single_key_map, resolve_accels};
use crate::video::ui::video_shell::keyboard::{
    activate_on_space, arrow_direction, cutting_action, playback_action,
};

/// What the window's keys do, beside those of the video.
pub(super) const KEYS: [Key; 5] = [
    (
        "win.add",
        ("<Control>o", gettext_noop("Add Photos and Videos")),
    ),
    ("win.save", ("<Control>s", gettext_noop("Save New Video"))),
    ("window.close", ("<Control>w", gettext_noop("Close"))),
    ("window.close", ("<Control>q", gettext_noop("Close"))),
    (
        "win.show-shortcuts",
        ("<Control>question", gettext_noop("Keyboard Shortcuts")),
    ),
];

const NAMED: [Named; 12] = [
    ("<Control>o", gettext_noop("Add Photos and Videos")),
    ("i", gettext_noop("Mark From Here")),
    ("o", gettext_noop("Up to Here")),
    ("Delete", gettext_noop("Unmark the Chosen Segment")),
    ("Delete", gettext_noop("Remove the Photo or Video")),
    (
        "<Alt>Left <Alt>Right",
        gettext_noop("Move the Photo or Video in the Row"),
    ),
    ("<Control>z", gettext_noop("Undo")),
    ("<Control><Shift>z", gettext_noop("Redo")),
    ("Escape", gettext_noop("Leave the Tool")),
    ("<Control>s", gettext_noop("Save New Video")),
    ("<Control>w", gettext_noop("Close")),
    ("<Control>question", gettext_noop("Keyboard Shortcuts")),
];

pub(super) fn add_actions(
    root: &adw::ApplicationWindow,
    settings: &Settings,
    input: &relm4::Sender<Input>,
) {
    let settings = settings.clone();
    let act = |name: &str, message: fn() -> Input| action(input, name, message);
    root.add_action_entries([
        act("add", || Input::ChooseFiles),
        act("save", || Input::Save),
        act("home", || Input::GoHome),
        action_on_id(input, "forget", Input::Forget),
        act("clear", || Input::Clear),
        act("clear-clip", || Input::Clear),
        gio::ActionEntry::builder("show-shortcuts")
            .activate(move |root: &adw::ApplicationWindow, _, _| {
                let playback =
                    resolve_accels(SHORTCUTS, &settings.get_string(keys::CUSTOM_KEYBINDINGS));
                let playback = playback
                    .iter()
                    .filter(|(shortcut, _)| playback_action(shortcut.action).is_some())
                    .map(|(shortcut, accel)| (accel.as_str(), shortcut.display_name));
                show_keys(root, playback.chain(NAMED));
            })
            .build(),
    ]);
}

/// The keys the video, all of it in `column`, is played and marked with, where
/// what has the focus has no use for them. In the tools the arrows move between
/// the controls.
pub(super) fn follow_keys(
    root: &adw::ApplicationWindow,
    column: &gtk::Box,
    side: &impl IsA<gtk::Widget>,
    timeline: &Timeline,
    settings: &Settings,
    input: &relm4::Sender<Input>,
) {
    let shortcuts = ShortcutKeys::new(settings.clone(), build_single_key_map);
    let side = side.upcast_ref().downgrade();
    let timeline = timeline.downgrade();
    let input = input.clone();
    let press = Rc::new(
        move |focus: Option<&gtk::Widget>, key: gdk::Key, state: gdk::ModifierType| {
            if matches!(key, gdk::Key::space | gdk::Key::KP_Space)
                && focus.is_some_and(activate_on_space)
            {
                return glib::Propagation::Stop;
            }
            let is_in_tools = side
                .upgrade()
                .is_some_and(|side| focus.is_some_and(|focus| focus.is_ancestor(&side)));
            let message = cutting_action(key, state).map(Input::Cut);
            let message = message
                .or_else(|| moving(key, state, &timeline))
                .or_else(|| {
                    let is_free = arrow_direction(key).is_none() || !is_in_tools;
                    let action = shortcuts.action_for(key, state).filter(|_| is_free)?;
                    playback_action(&action).map(Input::Cut)
                });
            let Some(message) = message else {
                return glib::Propagation::Proceed;
            };
            let _ = input.send(message);
            glib::Propagation::Stop
        },
    );
    // The window's own bindings take Space and the arrows, so the keys are
    // read under it, or before it where nothing has the focus.
    let unfocused = gtk::EventControllerKey::new();
    unfocused.set_propagation_phase(gtk::PropagationPhase::Capture);
    unfocused.connect_key_pressed({
        let press = Rc::clone(&press);
        let column = column.downgrade();
        move |keys, key, _, state| {
            let has_video = column.upgrade().is_some_and(|column| column.is_visible());
            match focus_beside(keys) {
                None if has_video => press(None, key, state),
                _ => glib::Propagation::Proceed,
            }
        }
    });
    root.add_controller(unfocused);
    let focused = gtk::EventControllerKey::new();
    focused.connect_key_pressed(move |keys, key, _, state| {
        press(focus_beside(keys).as_ref(), key, state)
    });
    column.add_controller(focused);
}

/// Leave the focus nowhere after a dialog that found it nowhere, or the next
/// Space would press the first button instead of playing.
pub(super) fn give_keys_back(root: &adw::ApplicationWindow) {
    let was_free = Rc::new(Cell::new(true));
    root.connect_focus_widget_notify({
        let was_free = Rc::clone(&was_free);
        move |root| {
            if root.visible_dialog().is_none() {
                was_free.set(GtkWindowExt::focus(root).is_none());
            }
        }
    });
    root.connect_visible_dialog_notify(move |root| {
        if root.visible_dialog().is_none() && was_free.get() {
            let root = root.downgrade();
            glib::idle_add_local_once(move || {
                if let Some(root) = root.upgrade() {
                    GtkWindowExt::set_focus(&root, None::<&gtk::Widget>);
                }
            });
        }
    });
}

/// Alt with an arrow moves the open photo or video that way in the row, whose
/// cards are mirrored where people read to the left and whose `timeline` is not.
pub(super) fn moving(
    key: gdk::Key,
    state: gdk::ModifierType,
    timeline: &glib::WeakRef<Timeline>,
) -> Option<Input> {
    let is_right = match key {
        gdk::Key::Right | gdk::Key::KP_Right => true,
        gdk::Key::Left | gdk::Key::KP_Left => false,
        _ => return None,
    };
    let is_mirrored = gtk::Widget::default_direction() == gtk::TextDirection::Rtl
        && !timeline.upgrade().is_some_and(|it| it.is_mapped());
    let is_alone = state & gtk::accelerator_get_default_mod_mask() == gdk::ModifierType::ALT_MASK;
    is_alone.then_some(Input::MoveOpen {
        is_after: is_right != is_mirrored,
    })
}

/// What has the focus in the window of `keys`.
fn focus_beside(keys: &gtk::EventControllerKey) -> Option<gtk::Widget> {
    RootExt::focus(&keys.widget()?.root()?)
}

/// Take the focus from the tools at a click on `widget`, or the next Space
/// would press what was last used there instead of playing.
pub(super) fn leave_keys_to_video(widget: &gtk::Widget) {
    let click = gtk::GestureClick::new();
    click.set_propagation_phase(gtk::PropagationPhase::Capture);
    click.connect_pressed(|click, _, _, _| {
        let window = click.widget().and_then(|widget| widget.root());
        if let Some(window) = window {
            window.set_focus(None::<&gtk::Widget>);
        }
    });
    widget.add_controller(click);
}
