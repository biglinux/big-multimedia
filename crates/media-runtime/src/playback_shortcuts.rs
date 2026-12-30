//! Playback shortcuts both players offer with the same keys, so a person who
//! learns them in one player finds them in the other, and the lookup of a
//! pressed key under the bindings a person saved.

use std::cell::RefCell;
use std::collections::HashMap;

use big_media_app::keybindings::{ShortcutDef, lookup_shortcut};
use gtk::gdk;

use big_media_data::i18n::gettext_noop;
use big_media_data::settings::{Settings, keys};

pub const PLAY_PAUSE: ShortcutDef = ShortcutDef {
    action: "play-pause",
    display_name: gettext_noop("Play / Pause"),
    category: gettext_noop("Playback"),
    default_accel: "space",
    single_key: true,
};

pub const SEEK_FORWARD: ShortcutDef = ShortcutDef {
    action: "seek-forward",
    display_name: gettext_noop("Seek Forward 5 s"),
    category: gettext_noop("Playback"),
    default_accel: "Right",
    single_key: true,
};

pub const SEEK_BACKWARD: ShortcutDef = ShortcutDef {
    action: "seek-backward",
    display_name: gettext_noop("Seek Backward 5 s"),
    category: gettext_noop("Playback"),
    default_accel: "Left",
    single_key: true,
};

pub const SEEK_FORWARD_LONG: ShortcutDef = ShortcutDef {
    action: "seek-forward-long",
    display_name: gettext_noop("Seek Forward 30 s"),
    category: gettext_noop("Playback"),
    default_accel: "<Shift>Right",
    single_key: true,
};

pub const SEEK_BACKWARD_LONG: ShortcutDef = ShortcutDef {
    action: "seek-backward-long",
    display_name: gettext_noop("Seek Backward 30 s"),
    category: gettext_noop("Playback"),
    default_accel: "<Shift>Left",
    single_key: true,
};

/// The action a key press asks for under the saved custom bindings. The key
/// map is built again only when the shortcuts dialog saved a change.
pub struct ShortcutKeys {
    settings: Settings,
    build: fn(&str) -> HashMap<String, String>,
    built: RefCell<(Option<String>, HashMap<String, String>)>,
}

impl ShortcutKeys {
    /// `build` makes the accelerator to action map from the custom bindings text.
    #[must_use]
    pub fn new(settings: Settings, build: fn(&str) -> HashMap<String, String>) -> Self {
        Self {
            settings,
            build,
            built: RefCell::default(),
        }
    }

    pub fn action_for(&self, keyval: gdk::Key, state: gdk::ModifierType) -> Option<String> {
        let custom = self.settings.get_string(keys::CUSTOM_KEYBINDINGS);
        let mut built = self.built.borrow_mut();
        if built.0.as_deref() != Some(custom.as_str()) {
            *built = (Some(custom.clone()), (self.build)(&custom));
        }
        lookup_shortcut(&built.1, keyval, state).map(str::to_string)
    }
}

/// What a hardware media key asks for, whatever has the focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKey {
    PlayPause,
    Next,
    Previous,
}

#[must_use]
pub fn media_key(keyval: gdk::Key) -> Option<MediaKey> {
    match keyval {
        gdk::Key::AudioPlay | gdk::Key::AudioPause | gdk::Key::AudioMedia => {
            Some(MediaKey::PlayPause)
        }
        gdk::Key::AudioNext => Some(MediaKey::Next),
        gdk::Key::AudioPrev => Some(MediaKey::Previous),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use big_media_app::keybindings::build_accel_map;

    #[test]
    fn saved_binding_applies_at_next_press() {
        let settings = Settings::memory_only();
        let shortcut_keys = ShortcutKeys::new(settings.clone(), |custom| {
            build_accel_map(&[PLAY_PAUSE], custom, true)
        });
        let bare = gdk::ModifierType::empty();
        assert_eq!(
            shortcut_keys.action_for(gdk::Key::space, bare).as_deref(),
            Some("play-pause")
        );
        assert!(settings.put_string(keys::CUSTOM_KEYBINDINGS, "play-pause=k"));
        assert_eq!(shortcut_keys.action_for(gdk::Key::space, bare), None);
        assert_eq!(
            shortcut_keys.action_for(gdk::Key::k, bare).as_deref(),
            Some("play-pause")
        );
    }
}
