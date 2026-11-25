//! Playback shortcuts both players offer with the same keys, so a person who
//! learns them in one player finds them in the other.

use big_media_app::keybindings::ShortcutDef;

use crate::i18n::gettext_noop;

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
