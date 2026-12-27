//! App-local Relm4 glue for the video player.
//!
//! Reusable media widgets live in `big-media-components` / `big-relm4-components`
//! and engine-free player panels in `big-player-ui`; only video-specific wiring
//! (the `VideoShell` root, IPTV browser, cast overlays, the GL video surface,
//! filter/shader dialogs) lives here.

/// `glGetIntegerv` access for the GLArea fallback render path.
pub mod gl_framebuffer;

/// Relm4 root component for the video player.
pub mod video_shell;

pub mod editor;

/// OSD controls bar (Relm4, app-local).
pub mod video_controls_bar;

/// Folder-browser playlist sidebar (Relm4, folder-scan-backed).
pub mod video_browser_sidebar;

/// IPTV browser (Relm4, video-local): providers, channels, logos, favorites.
pub mod iptv;

/// Video filters/shaders dialog (Relm4, mutates the live mpv filter chain).
pub mod filters;

/// Live media-information dialog (mpv-driven copyable rows).
pub mod media_details_dialog;

/// Small hamburger-menu dialogs/actions: go-to-time, screenshot, chapters,
/// sleep timer.
pub mod menu_dialogs;

/// The settings panel's picture sections: color, zoom and position.
pub mod media_adjust;

/// Subtitle and audio options dialogs: subtitle style, equalizer, sync.
pub mod track_options;

/// Categorized preferences window (Video / Audio / Subtitles / General):
/// switch/spin/dropdown rows bound to settings keys with live mpv application.
pub mod preferences;

/// Appearance dialog: OSD palette + layout pages, button-layout editor with a
/// live miniature preview, and the app-owned OSD-theme CSS application.
pub mod appearance;
