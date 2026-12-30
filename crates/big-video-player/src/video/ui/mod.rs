//! The windows and panels of the video player. `video_shell` is the window and
//! everything else is shown in it, but for `editor`, a window of its own.
//!
//! Panels the audio player shows too are in the `big-player-ui` crate.

/// `glGetIntegerv` access for the GLArea fallback render path.
pub mod gl_framebuffer;

/// The window of the player.
pub mod video_shell;

/// The video editor.
pub mod editor;

/// Marking the segments to cut, with undo.
mod marking;

/// The bar under the video.
pub mod video_controls_bar;

/// The panel at the left: files and playlist.
pub mod video_browser_sidebar;

/// The TV channels.
pub mod iptv;

/// The settings panel's Effects page, which changes the running mpv's filters.
pub mod filters;

/// The dialog with what mpv says of the file and of the playback.
pub mod media_details_dialog;

/// Small actions of the main menu: go to a time, screenshot, chapters.
pub mod menu_dialogs;

/// The settings panel's picture sections: color, zoom and position.
pub mod media_adjust;

/// Subtitle and audio options dialogs: subtitle style, equalizer, sync.
pub mod track_options;

/// The preferences window: rows that save a setting and apply it to the running
/// mpv.
pub mod preferences;

/// The look of the bars: its rows and bar button editor in the preferences, and
/// the CSS made from them.
pub mod appearance;
