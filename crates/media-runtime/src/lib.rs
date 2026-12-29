//! Shared runtime for BigLinux multimedia applications.
//!
//! - `app`: process boot (env, gettext, locale, resources), the About dialog
//!   and the slot that delivers opened files to the open shell.
//! - `audio_effects`: equalizer, noise reduction and the voice strength slider
//!   bound to mpv and settings.
//! - `cast`: client of the BigNetScreen Chromecast/DLNA daemon and the "Play on
//!   a TV" page and card.
//! - `converter_handoff`: hands files (and marked cuts) to the audio converter.
//! - `db_query`: off-thread library database queries.
//! - `graphics_card`: whether a card draws, or the processor has to.
//! - `media`: playlists, metadata probing, IPTV lists and thumbnails.
//! - `playback_shortcuts`: play/pause and seek shortcuts both players share.
//! - `player`: mpv backend, playback queue and seek-bar preview frames.
//! - `power`: suspending and shutting down after a countdown.
//! - `recent`: recently played files.
//! - `resources`: compiled GTK resources and the illustrations built from them.
//! - `saving`: the failed-save banner, and closing a window with changes unsaved.
//! - `shortcut_capture`: shortcut capture dialog.
//! - `sleep_timer`: sleep timer labels, actions, persistence and countdown.
//! - `theming`: color parsing and Adwaita CSS overrides for custom themes.

pub mod app;
pub mod audio_effects;
pub mod cast;
pub mod converter_handoff;
#[cfg(feature = "audio")]
pub mod db_query;
pub mod graphics_card;
pub mod media;
pub mod playback_shortcuts;
pub mod player;
pub mod power;
pub mod recent;
pub mod resources;
pub mod saving;
pub mod shortcut_capture;
pub mod sleep_timer;
pub mod theming;
