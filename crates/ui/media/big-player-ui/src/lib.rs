//! Reusable Relm4 player-UI panels for BigLinux media players.
//!
//! Engine-free: depends only on `big-media-data` (data services), the component
//! crates, and `big-os-kit`, never on `big-media-runtime` (mpv/ffmpeg). Each
//! panel is a push-model `Component` (owns its widgets + emits typed intents;
//! the host shell owns the queue/mpv/db/settings and pushes display state back).
//!
//! - [`appearance`]: appearance/color preference pages shared by the audio and video
//!   players.
//! - [`audio_preferences`]: shared audio preferences page plus live-player callback
//!   types.
//! - `browser_node`: `BrowserNode` GObject node type for the file/library browser tree.
//! - `cut_edit_dialog`: the Edit Cut dialog the trim mode opens from a cut chip.
//! - [`cut_list`]: the cuts both players mark, and "Play only marked cuts" stepping.
//! - `cut_timeline`: cut timeline drawing and pointer interaction.
//! - `download`: generic HTTP download-manager backend (worker + per-task
//!   state/widgets).
//! - `download_panel`: slide-up download-manager panel.
//! - [`favicon_cache`]: bounded favicon-texture LRU cache (`gdk::Texture`) for the
//!   radio panel.
//! - `file_browser`: flat directory file browser.
//! - `lyrics_panel`: lyrics panel (lyrics / loading / empty stack).
//! - [`media_list`]: virtualized media list (recycling `ListView`) shared by radio +
//!   podcast.
//! - `playback_bar`: audio playback bar (transport + volume/speed/voice popovers).
//! - `podcast_panel`: podcast subscriptions + RSS search panel.
//! - [`preference_rows`]: preference rows bound to a typed settings key, shared by both
//!   players.
//! - [`preferences_window`]: the Preferences window, a sidebar of each player's
//!   categories.
//! - `radio_panel`: radio tab: saved stations + Radio-Browser search/explore.
//! - `search_notice`: what the radio and podcast panels show when a search lists nothing.
//! - `trim_bar`: the trim controls of the audio player's trim mode.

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
