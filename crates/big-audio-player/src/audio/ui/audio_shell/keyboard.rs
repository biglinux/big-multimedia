//! Keyboard shortcuts of the audio player.
//!
//! [`crate::audio::keybindings::SHORTCUTS`] is the catalog the shortcuts
//! dialog shows and rebinds; this module makes every entry act. The `win.*`
//! actions live on the content, not the window, out of reach of GTK's
//! application accelerators, so the controllers here dispatch the modified
//! bindings as well as the bare keys.

use std::rc::Rc;

use super::*;

use big_media_app::keybindings::{attach_to_window, build_accel_map, focus_accepts_text};
use big_media_components::seek_bar::{SEEK_LONG_SECS, SEEK_SHORT_SECS};
use big_media_runtime::playback_shortcuts::{MediaKey, ShortcutKeys, media_key};

use crate::audio::keybindings::SHORTCUTS;

/// Install the shortcut controllers.
///
/// Controllers on the content root see a key only when the focus is inside
/// it; with nothing focused the key reaches the window alone, and the
/// window's own bindings eat Space and the arrows. A capture-phase controller
/// on the window handles that case.
pub(super) fn wire_keyboard_shortcuts(
    root: &gtk::Box,
    settings: &Settings,
    sender: &ComponentSender<AudioShell>,
    split_view: &adw::OverlaySplitView,
    pages: &gtk::Stack,
) {
    let shortcuts = Rc::new(Shortcuts {
        keys: ShortcutKeys::new(settings.clone(), |custom| {
            build_accel_map(SHORTCUTS, custom, false)
        }),
        input: sender.input_sender().clone(),
        split_view: split_view.downgrade(),
        pages: pages.downgrade(),
    });

    // Taken on the way down, before the focused widget: a list uses Space
    // to activate its row and the arrows to move. Text, sliders and the
    // library tree keep their arrows; text, menus and a control that Space
    // presses (a button, a check, a switch) keep Space.
    let transport = gtk::EventControllerKey::new();
    transport.set_propagation_phase(gtk::PropagationPhase::Capture);
    transport.connect_key_pressed({
        let shortcuts = shortcuts.clone();
        move |controller, keyval, _, state| {
            let Some(widget) = controller.widget() else {
                return glib::Propagation::Proceed;
            };
            let Some(action) = shortcuts.keys.action_for(keyval, state) else {
                return glib::Propagation::Proceed;
            };
            // Seeking and changing track ride on the arrows (Ctrl+arrow moves
            // the focus in a list).
            let takes_it = if action.starts_with("seek-") || action.ends_with("-track") {
                !focus_keeps_arrows(&widget)
            } else if action == "play-pause" {
                !focus_accepts_text(&widget)
                    && !focus_in_menu(&widget)
                    && !focus_presses_on_space(&widget)
            } else if action.starts_with("move-selected-") {
                // The list would move its cursor, whatever modifier is held.
                focused_list(&widget).is_some_and(|list| list.has_css_class(QUEUE_LIST_CLASS))
            } else {
                false
            };
            if takes_it {
                shortcuts.dispatch(&action)
            } else {
                glib::Propagation::Proceed
            }
        }
    });
    root.add_controller(transport);

    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed({
        let shortcuts = shortcuts.clone();
        move |controller, keyval, _, state| {
            let in_text = controller.widget().is_some_and(|w| focus_accepts_text(&w));
            shortcuts.handle(keyval, state, in_text)
        }
    });
    root.add_controller(keys);

    let window_keys = gtk::EventControllerKey::new();
    window_keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    window_keys.connect_key_pressed(move |controller, keyval, _, state| {
        let Some(window) = controller.widget().and_downcast::<gtk::Window>() else {
            return glib::Propagation::Proceed;
        };
        if gtk::prelude::GtkWindowExt::focus(&window).is_some() {
            return glib::Propagation::Proceed;
        }
        shortcuts.handle(keyval, state, false)
    });
    attach_to_window(root, window_keys);
}

/// What the shortcut keys act on.
struct Shortcuts {
    keys: ShortcutKeys,
    input: relm4::Sender<AudioShellInput>,
    split_view: glib::WeakRef<adw::OverlaySplitView>,
    pages: glib::WeakRef<gtk::Stack>,
}

impl Shortcuts {
    // kept: the video player's handler differs: there a text field keeps every
    // key, Escape closes the bar's menus first, and Ctrl+Y means nothing.
    fn handle(
        &self,
        keyval: gdk::Key,
        state: gdk::ModifierType,
        in_text: bool,
    ) -> glib::Propagation {
        // Hardware media keys act regardless of focus.
        if let Some(action) = media_key_action(keyval) {
            return self.dispatch(action);
        }
        let ctrl_y =
            keyval.to_lower() == gdk::Key::y && state.contains(gdk::ModifierType::CONTROL_MASK);
        match self.keys.action_for(keyval, state) {
            // A text field keeps the keys it edits with: typing, Ctrl+Z,
            // Ctrl+A, Ctrl+arrows. Ctrl+F, Ctrl+E and the like mean nothing
            // there and still act.
            Some(action) if in_text && !acts_from_text(&action) => glib::Propagation::Proceed,
            None if in_text => glib::Propagation::Proceed,
            Some(action) => self.dispatch(&action),
            // Ctrl+Y redoes too, as in most editors.
            None if ctrl_y => self.dispatch("redo"),
            None => glib::Propagation::Proceed,
        }
    }

    /// Act on `action`; keys with no target here keep propagating, so
    /// `app.quit` still reaches its application accelerator.
    fn dispatch(&self, action: &str) -> glib::Propagation {
        if action == "search" {
            return self.focus_search();
        }
        let Some(message) = shortcut_message(action) else {
            return glib::Propagation::Proceed;
        };
        let _ = self.input.send(message);
        glib::Propagation::Stop
    }

    /// Ctrl+F: put the cursor in the search field of the sidebar's page,
    /// opening the sidebar first.
    fn focus_search(&self) -> glib::Propagation {
        let page = self.pages.upgrade().and_then(|pages| pages.visible_child());
        let search = page.and_then(|page| {
            // A drop-down keeps a search entry of its own in its popover.
            big_gtk_kit::widget_tree::subtree(&page)
                .find(|widget| widget.is::<gtk::SearchEntry>() && widget.native() == page.native())
        });
        match (self.split_view.upgrade(), search) {
            (Some(split_view), Some(search)) => {
                split_view.set_show_sidebar(true);
                search.grab_focus();
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        }
    }
}

/// The shell message a shortcut action sends; `None` for actions handled
/// elsewhere (`search` focuses a widget, `app.quit` is the application's).
pub(crate) fn shortcut_message(action: &str) -> Option<AudioShellInput> {
    Some(match action {
        "play-pause" => AudioShellInput::Playback(AudioPlaybackBarOutput::TogglePlay),
        "seek-forward" => AudioShellInput::SeekBy(SEEK_SHORT_SECS),
        "seek-backward" => AudioShellInput::SeekBy(-SEEK_SHORT_SECS),
        "seek-forward-long" => AudioShellInput::SeekBy(SEEK_LONG_SECS),
        "seek-backward-long" => AudioShellInput::SeekBy(-SEEK_LONG_SECS),
        // The single-key rows have ids of their own, so each row keeps its own key.
        "next-track" | "next-track-key" => AudioShellInput::Playback(AudioPlaybackBarOutput::Next),
        "prev-track" | "prev-track-key" => {
            AudioShellInput::Playback(AudioPlaybackBarOutput::Previous)
        }
        "toggle-repeat" => AudioShellInput::CycleRepeatShortcut,
        "toggle-shuffle" => AudioShellInput::ToggleShuffleShortcut,
        "undo" => AudioShellInput::Undo,
        "redo" => AudioShellInput::Redo,
        "scroll-to-playing" => AudioShellInput::ScrollToPlaying,
        "select-all" => AudioShellInput::SelectAllInQueue,
        "move-selected-up" => AudioShellInput::MoveSelectedInQueue { down: false },
        "move-selected-down" => AudioShellInput::MoveSelectedInQueue { down: true },
        "add-folder" => AudioShellInput::ShowManageFolders,
        "show-equalizer" => AudioShellInput::ShowEqualizer,
        _ => return None,
    })
}

/// Actions whose keys a text field has no use for, so they act from one.
fn acts_from_text(action: &str) -> bool {
    matches!(
        action,
        "search"
            | "scroll-to-playing"
            | "add-folder"
            | "show-equalizer"
            | "toggle-shuffle"
            | "toggle-repeat"
    )
}

/// The focused widget of the window `widget` is in.
fn focused(widget: &gtk::Widget) -> Option<gtk::Widget> {
    let window = widget.root().and_downcast::<gtk::Window>()?;
    gtk::prelude::GtkWindowExt::focus(&window)
}

/// Whether the focus is inside a menu (a popover), whose rows Space activates.
fn focus_in_menu(widget: &gtk::Widget) -> bool {
    focused(widget).is_some_and(|focus| focus.ancestor(gtk::Popover::static_type()).is_some())
}

/// The focused control is one Space presses, so a keyboard user's Space
/// acts on it instead of pausing the music.
fn focus_presses_on_space(widget: &gtk::Widget) -> bool {
    focused(widget).is_some_and(|focus| {
        focus.is::<gtk::Button>() || focus.is::<gtk::CheckButton>() || focus.is::<gtk::Switch>()
    })
}

/// The drawn list that has the focus.
fn focused_list(widget: &gtk::Widget) -> Option<big_item_view::ItemView> {
    focused(widget).and_downcast()
}

fn media_key_action(keyval: gdk::Key) -> Option<&'static str> {
    Some(match media_key(keyval)? {
        MediaKey::PlayPause => "play-pause",
        MediaKey::Next => "next-track",
        MediaKey::Previous => "prev-track",
    })
}

/// Whether the focused widget uses Left/Right itself: text, a slider (the seek
/// bar and volume move with the arrows) or a library tree row.
fn focus_keeps_arrows(widget: &gtk::Widget) -> bool {
    if focus_accepts_text(widget) {
        return true;
    }
    focused(widget).is_some_and(|focus| {
        focus.is::<gtk::Range>()
            || focus.ancestor(gtk::Range::static_type()).is_some()
            // The library tree opens and closes rows with them.
            || focus
                .downcast_ref::<big_item_view::ItemView>()
                .and_then(big_item_view::ItemView::model)
                .and_then(|model| model.item(0))
                .is_some_and(|item| item.is::<gtk::TreeListRow>())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use big_media_app::keybindings::lookup_shortcut;

    #[test]
    fn seek_shortcuts_tell_their_seconds() {
        for (action, seconds) in [
            ("seek-forward", SEEK_SHORT_SECS),
            ("seek-backward", SEEK_SHORT_SECS),
            ("seek-forward-long", SEEK_LONG_SECS),
            ("seek-backward-long", SEEK_LONG_SECS),
        ] {
            let shortcut = SHORTCUTS.iter().find(|shortcut| shortcut.action == action);
            let name = shortcut.expect(action).display_name;
            assert!(name.ends_with(&format!(" {seconds} s")), "{name}");
        }
    }

    #[test]
    fn every_listed_shortcut_has_a_target() {
        for shortcut in SHORTCUTS {
            // Search focuses a field; quit is the application's.
            if matches!(shortcut.action, "search" | "app.quit") {
                continue;
            }
            assert!(
                shortcut_message(shortcut.action).is_some(),
                "{} does nothing",
                shortcut.action
            );
        }
    }

    #[test]
    fn track_rows_keep_separate_keys() {
        let map = big_media_app::keybindings::build_accel_map(
            SHORTCUTS,
            "next-track=<Ctrl><Alt>n",
            false,
        );
        let lookup = |key, state| lookup_shortcut(&map, key, state);
        assert_eq!(
            lookup(
                gdk::Key::n,
                gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK
            ),
            Some("next-track")
        );
        assert_eq!(
            lookup(gdk::Key::n, gdk::ModifierType::empty()),
            Some("next-track-key")
        );
        assert_eq!(
            lookup(gdk::Key::Right, gdk::ModifierType::CONTROL_MASK),
            None
        );
        let map = big_media_app::keybindings::build_accel_map(SHORTCUTS, "prev-track-key=b", false);
        let lookup = |key, state| lookup_shortcut(&map, key, state);
        assert_eq!(
            lookup(gdk::Key::Left, gdk::ModifierType::CONTROL_MASK),
            Some("prev-track")
        );
        assert_eq!(lookup(gdk::Key::p, gdk::ModifierType::empty()), None);
        for action in ["next-track-key", "prev-track-key"] {
            assert!(shortcut_message(action).is_some(), "{action}");
        }
    }

    #[test]
    fn bare_keys_ignore_caps_lock_shift() {
        let map = big_media_app::keybindings::build_accel_map(SHORTCUTS, "", false);
        let lookup = |key, state| lookup_shortcut(&map, key, state);
        assert_eq!(
            lookup(gdk::Key::space, gdk::ModifierType::empty()),
            Some("play-pause")
        );
        assert_eq!(
            lookup(gdk::Key::N, gdk::ModifierType::LOCK_MASK),
            Some("next-track-key")
        );
        assert_eq!(
            lookup(gdk::Key::Right, gdk::ModifierType::CONTROL_MASK),
            Some("next-track")
        );
        assert_eq!(
            lookup(gdk::Key::f, gdk::ModifierType::CONTROL_MASK),
            Some("search")
        );
        assert_eq!(
            lookup(
                gdk::Key::Z,
                gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK
            ),
            Some("redo")
        );
    }
}
