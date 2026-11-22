//! Video-player keybinding table. Core helpers live in `big-app-kit`.

pub use big_app_kit::keybindings::{
    ShortcutDef, build_accel_map, display_accel, key_to_accel_string, resolve_accels,
};

use big_media_runtime::i18n::gettext_noop;

/// `single_key: true` everywhere: dispatch via `EventControllerKey` in `window_input.rs`,
/// not GTK's `set_accels_for_action`. Same-accel duplicates collapse in `build_accel_map`.
pub const SHORTCUTS: &[ShortcutDef] = &[
    // Playback
    ShortcutDef {
        action: "play-pause",
        display_name: gettext_noop("Play / Pause"),
        category: gettext_noop("Playback"),
        default_accel: "space",
        single_key: true,
    },
    ShortcutDef {
        action: "seek-forward",
        display_name: gettext_noop("Seek Forward 5 s"),
        category: gettext_noop("Playback"),
        default_accel: "Right",
        single_key: true,
    },
    ShortcutDef {
        action: "seek-backward",
        display_name: gettext_noop("Seek Backward 5 s"),
        category: gettext_noop("Playback"),
        default_accel: "Left",
        single_key: true,
    },
    ShortcutDef {
        action: "seek-forward-long",
        display_name: gettext_noop("Seek Forward 30 s"),
        category: gettext_noop("Playback"),
        default_accel: "<Shift>Right",
        single_key: true,
    },
    ShortcutDef {
        action: "seek-backward-long",
        display_name: gettext_noop("Seek Backward 30 s"),
        category: gettext_noop("Playback"),
        default_accel: "<Shift>Left",
        single_key: true,
    },
    ShortcutDef {
        action: "speed-up",
        display_name: gettext_noop("Increase Speed"),
        category: gettext_noop("Playback"),
        default_accel: "bracketright",
        single_key: true,
    },
    ShortcutDef {
        action: "speed-down",
        display_name: gettext_noop("Decrease Speed"),
        category: gettext_noop("Playback"),
        default_accel: "bracketleft",
        single_key: true,
    },
    ShortcutDef {
        action: "speed-reset",
        display_name: gettext_noop("Reset Speed to 1×"),
        category: gettext_noop("Playback"),
        default_accel: "BackSpace",
        single_key: true,
    },
    ShortcutDef {
        action: "chapter-next",
        display_name: gettext_noop("Next Chapter"),
        category: gettext_noop("Playback"),
        default_accel: "Page_Up",
        single_key: true,
    },
    ShortcutDef {
        action: "chapter-prev",
        display_name: gettext_noop("Previous Chapter"),
        category: gettext_noop("Playback"),
        default_accel: "Page_Down",
        single_key: true,
    },
    ShortcutDef {
        action: "playlist-next",
        display_name: gettext_noop("Next in Playlist"),
        category: gettext_noop("Playback"),
        default_accel: "greater",
        single_key: true,
    },
    ShortcutDef {
        action: "playlist-prev",
        display_name: gettext_noop("Previous in Playlist"),
        category: gettext_noop("Playback"),
        default_accel: "less",
        single_key: true,
    },
    ShortcutDef {
        action: "frame-step",
        display_name: gettext_noop("Next Frame"),
        category: gettext_noop("Playback"),
        default_accel: "period",
        single_key: true,
    },
    ShortcutDef {
        action: "frame-back-step",
        display_name: gettext_noop("Previous Frame"),
        category: gettext_noop("Playback"),
        default_accel: "comma",
        single_key: true,
    },
    ShortcutDef {
        action: "revert-seek",
        display_name: gettext_noop("Undo Last Seek"),
        category: gettext_noop("Playback"),
        default_accel: "<Shift>BackSpace",
        single_key: true,
    },
    // Video
    ShortcutDef {
        action: "fullscreen",
        display_name: gettext_noop("Toggle Fullscreen"),
        category: gettext_noop("Video"),
        default_accel: "f",
        single_key: true,
    },
    ShortcutDef {
        action: "fullscreen-f11",
        display_name: gettext_noop("Toggle Fullscreen (F11)"),
        category: gettext_noop("Video"),
        default_accel: "F11",
        single_key: true,
    },
    ShortcutDef {
        action: "exit-fullscreen",
        display_name: gettext_noop("Exit Fullscreen"),
        category: gettext_noop("Video"),
        default_accel: "Escape",
        single_key: true,
    },
    ShortcutDef {
        action: "deinterlace",
        display_name: gettext_noop("Toggle Deinterlace"),
        category: gettext_noop("Video"),
        default_accel: "d",
        single_key: true,
    },
    ShortcutDef {
        action: "hwdec",
        display_name: gettext_noop("Toggle Hardware Decoding"),
        category: gettext_noop("Video"),
        default_accel: "<Ctrl>h",
        single_key: true,
    },
    ShortcutDef {
        action: "panscan-up",
        display_name: gettext_noop("Increase Panscan"),
        category: gettext_noop("Video"),
        default_accel: "e",
        single_key: true,
    },
    ShortcutDef {
        action: "panscan-down",
        display_name: gettext_noop("Decrease Panscan"),
        category: gettext_noop("Video"),
        default_accel: "w",
        single_key: true,
    },
    ShortcutDef {
        action: "crop",
        display_name: gettext_noop("Crop Video"),
        category: gettext_noop("Video"),
        default_accel: "<Ctrl>c",
        single_key: true,
    },
    // Audio
    ShortcutDef {
        action: "volume-up",
        display_name: gettext_noop("Volume Up"),
        category: gettext_noop("Audio"),
        default_accel: "Up",
        single_key: true,
    },
    ShortcutDef {
        action: "volume-down",
        display_name: gettext_noop("Volume Down"),
        category: gettext_noop("Audio"),
        default_accel: "Down",
        single_key: true,
    },
    ShortcutDef {
        action: "mute",
        display_name: gettext_noop("Toggle Mute"),
        category: gettext_noop("Audio"),
        default_accel: "m",
        single_key: true,
    },
    ShortcutDef {
        action: "audio-passthrough",
        display_name: gettext_noop("Toggle Audio Passthrough"),
        category: gettext_noop("Audio"),
        default_accel: "<Ctrl>p",
        single_key: true,
    },
    // Subtitles
    ShortcutDef {
        action: "secondary-sub",
        display_name: gettext_noop("Toggle Secondary Subtitles"),
        category: gettext_noop("Subtitles"),
        default_accel: "v",
        single_key: true,
    },
    ShortcutDef {
        action: "sub-seek-forward",
        display_name: gettext_noop("Next Subtitle"),
        category: gettext_noop("Subtitles"),
        default_accel: "<Ctrl>Right",
        single_key: true,
    },
    ShortcutDef {
        action: "sub-seek-backward",
        display_name: gettext_noop("Previous Subtitle"),
        category: gettext_noop("Subtitles"),
        default_accel: "<Ctrl>Left",
        single_key: true,
    },
    ShortcutDef {
        action: "cycle-cc",
        display_name: gettext_noop("Cycle Closed Captions"),
        category: gettext_noop("Subtitles"),
        default_accel: "c",
        single_key: true,
    },
    // Screenshots
    ShortcutDef {
        action: "screenshot",
        display_name: gettext_noop("Screenshot"),
        category: gettext_noop("Screenshots"),
        default_accel: "s",
        single_key: true,
    },
    // Music
    ShortcutDef {
        action: "music-shuffle",
        display_name: gettext_noop("Toggle Shuffle"),
        category: gettext_noop("Music"),
        default_accel: "z",
        single_key: true,
    },
    ShortcutDef {
        action: "music-repeat",
        display_name: gettext_noop("Cycle Repeat Mode"),
        category: gettext_noop("Music"),
        default_accel: "r",
        single_key: true,
    },
    // Navigation. Ids of their own: a custom key for one row would otherwise
    // move the other row's key too.
    ShortcutDef {
        action: "chapter-next-alt",
        display_name: gettext_noop("Next Chapter"),
        category: gettext_noop("Navigation"),
        default_accel: "exclam",
        single_key: true,
    },
    ShortcutDef {
        action: "chapter-prev-alt",
        display_name: gettext_noop("Previous Chapter"),
        category: gettext_noop("Navigation"),
        default_accel: "at",
        single_key: true,
    },
    // Other
    ShortcutDef {
        action: "open-file",
        display_name: gettext_noop("Open File"),
        category: gettext_noop("Other"),
        default_accel: "<Ctrl>o",
        single_key: true,
    },
    ShortcutDef {
        action: "open-url",
        display_name: gettext_noop("Open URL"),
        category: gettext_noop("Other"),
        default_accel: "<Ctrl>u",
        single_key: true,
    },
    ShortcutDef {
        action: "paste-play",
        display_name: gettext_noop("Paste and Play"),
        category: gettext_noop("Other"),
        default_accel: "<Ctrl>v",
        single_key: true,
    },
    ShortcutDef {
        action: "goto-time",
        display_name: gettext_noop("Go to Time"),
        category: gettext_noop("Other"),
        default_accel: "<Ctrl>t",
        single_key: true,
    },
    ShortcutDef {
        action: "cycle-edition",
        display_name: gettext_noop("Cycle Edition"),
        category: gettext_noop("Other"),
        // Was `e` → clashed with panscan-up. mpv default is Shift+E.
        default_accel: "<Shift>e",
        single_key: true,
    },
    ShortcutDef {
        action: "toggle-files-sidebar",
        display_name: gettext_noop("Toggle Files Sidebar"),
        category: gettext_noop("Other"),
        default_accel: "F9",
        single_key: true,
    },
    ShortcutDef {
        action: "toggle-playlist-sidebar",
        display_name: gettext_noop("Toggle Playlist Sidebar"),
        category: gettext_noop("Other"),
        default_accel: "<Shift>F9",
        single_key: true,
    },
    ShortcutDef {
        action: "media-info",
        display_name: gettext_noop("Media Information"),
        category: gettext_noop("Other"),
        default_accel: "<Ctrl>i",
        single_key: true,
    },
];

/// Display order. Categories absent from this list silently drop their shortcuts from the dialog.
/// The Keyboard Shortcuts dialog over `parent`.
pub fn present_shortcuts(
    parent: &impl gtk::prelude::IsA<gtk::Window>,
    settings: &crate::settings::Settings,
) {
    big_media_runtime::shortcut_capture::present_shortcuts_dialog(
        parent,
        settings,
        SHORTCUTS,
        CATEGORIES,
        category_description,
    );
}

/// The line under a category of the Keyboard Shortcuts dialog.
fn category_description(category: &str) -> String {
    match category {
        "Playback" => crate::i18n::i18n("Play, pause, seek and navigate"),
        "Navigation" => crate::i18n::i18n("Chapter, edition and recent files"),
        "Video" => crate::i18n::i18n("Fullscreen, crop, aspect ratio"),
        "Audio" => crate::i18n::i18n("Volume and audio track switching"),
        "Subtitles" => crate::i18n::i18n("Subtitle track selection and timing"),
        "Screenshots" => crate::i18n::i18n("Capture still frames"),
        "Music" => crate::i18n::i18n("Music-mode specific controls"),
        _ => crate::i18n::i18n("Miscellaneous shortcuts"),
    }
}

pub const CATEGORIES: &[&str] = &[
    "Playback",
    "Video",
    "Audio",
    "Subtitles",
    "Screenshots",
    "Music",
    "Navigation",
    "Other",
];

/// Accel→action map for the bare single-key bindings only. Modified bindings are
/// GTK accelerators; bare keys are dispatched by the window key controller and
/// must be filtered so text entries keep normal typing.
#[must_use]
pub fn build_single_key_map(custom: &str) -> std::collections::HashMap<String, String> {
    build_accel_map(SHORTCUTS, custom, true)
}
