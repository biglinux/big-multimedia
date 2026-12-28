//! Audio player UI: full music player interface with library, playlist,
//! radio, podcast, lyrics, downloads, and queue views, built on Relm4.

pub mod app;
pub use big_player_ui::browser_node;
pub mod keybindings;
pub mod library_grouping;
/// Pure library node → track resolution.
mod library_query;
/// Pure (GTK-free) library folder scanner.
mod library_scan_engine;
/// Pure (GTK-free) lyrics fetch (embedded tags + LRCLIB).
mod lyrics_fetch_engine;
/// Shared MPRIS playback-state snapshot.
mod mpris_state;
/// The Preferences window: Music, Audio and Appearance.
pub mod preferences;
/// Pure (GTK-free) snapshot-based queue undo/redo.
mod queue_undo;
/// Reset: forget what the person chose of all the player stored, and reopen.
pub(crate) mod reset;
mod song_mix;

pub mod ui;
