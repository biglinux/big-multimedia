//! The panels both players show, and some only the audio player does.
//!
//! None of them reaches mpv or FFmpeg: this crate depends only on `big-media-data` (data services), the component
//! crates, and `big-os-kit`, never on `big-media-runtime` (mpv/ffmpeg). Each
//! panel shows what the window sends it and sends back what a person asks for;
//! the queue, mpv, the database and the settings are the window's.
//!
//! - [`appearance`]: the color and font pages of the settings.
//! - [`audio_preferences`]: the Audio page of the settings.
//! - `browser_node`: a row of the library tree or of a folder.
//! - `cut_edit_dialog`: the Edit Cut dialog.
//! - [`cut_list`]: the marked segments of a file, and playing only them.
//! - `cut_timeline`: the strip where segments are drawn and dragged.
//! - `download`: downloads a file, telling its progress.
//! - `download_panel`: the panel of the downloads.
//! - [`favicon_cache`]: the small pictures of the lists, kept in memory.
//! - `file_browser`: the folder browser.
//! - `lyrics_panel`: the lyrics.
//! - [`media_list`]: the list of the radio and podcasts tabs.
//! - `playback_bar`: the playback bar.
//! - `podcast_panel`: the podcasts tab.
//! - [`preference_rows`]: rows of the settings window tied to a settings key.
//! - [`preferences_window`]: the settings window.
//! - `radio_panel`: the radio tab.
//! - `search_notice`: what shows when a search finds nothing.
//! - `trim_bar`: the bar that marks segments of a song.

#![forbid(unsafe_code)]
#![deny(missing_docs)]
#![deny(rustdoc::broken_intra_doc_links)]

pub mod appearance;
pub mod audio_preferences;
#[cfg(feature = "audio-panels")]
pub mod browser_node;
#[cfg(feature = "audio-panels")]
pub mod cut_edit_dialog;
pub mod cut_list;
#[cfg(feature = "audio-panels")]
pub mod cut_timeline;
#[cfg(feature = "audio-panels")]
pub mod download;
#[cfg(feature = "audio-panels")]
pub mod download_panel;
pub mod favicon_cache;
#[cfg(feature = "audio-panels")]
pub mod file_browser;
#[cfg(feature = "audio-panels")]
pub mod lyrics_panel;
pub mod media_list;
#[cfg(feature = "audio-panels")]
pub mod playback_bar;
#[cfg(feature = "audio-panels")]
pub mod podcast_panel;
pub mod preference_rows;
pub mod preferences_window;
#[cfg(feature = "audio-panels")]
pub mod radio_panel;
#[cfg(feature = "audio-panels")]
mod search_notice;
#[cfg(feature = "audio-panels")]
pub mod trim_bar;
