//! Audio player UI: full music player interface with library, playlist,
//! radio, podcast, lyrics, downloads, and queue views, built on Relm4.

pub mod app;
pub use big_player_ui::browser_node;
pub mod keybindings;
pub mod library_grouping;
/// The songs under a row of the library.
mod library_query;
/// Runs a scan of the music folders and tells its progress. The folders are
/// walked by `big_media_data::library::scanner`.
mod library_scan_engine;
/// Finds the lyrics of a song: in its tags, then on the internet.
mod lyrics_fetch_engine;
/// What the media controls of the desktop show.
mod mpris_state;
/// The Preferences window: Music, Audio and Appearance.
pub mod preferences;
/// Undo and redo of the queue.
mod queue_undo;
/// Reset: forget what the person chose of all the player stored, and reopen.
pub(crate) mod reset;
mod song_mix;

pub mod ui;
