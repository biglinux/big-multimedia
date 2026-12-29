// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

#![deny(missing_docs)]

//! Widgets, dialogs and text for sound and video, which the players and the
//! converters share. Nothing here reaches mpv.
//!
//! - Text: [`time`], [`track_labels`], [`playlist_order`], [`mpv_color`].
//! - Files and their tags: [`media`], [`ffmpeg`].
//! - Widgets and dialogs: [`audio`], [`playback`], [`surface`],
//!   [`preference_rows`], [`initials_avatar`], [`key_answer`], and the volume,
//!   speed and voice cards in [`player_chrome`].
//! - Translation: [`text`] and [`install_media_components_translator`].
//!
//! # Translation
//!
//! Per-app translations are installed once at startup via
//! [`install_media_components_translator`]; widgets and dialogs use the
//! installed hook through [`text::text`].
//!
//! # Examples
//!
//! Format a duration for a queue row:
//!
//! ```
//! use big_media_components::time::duration_hms;
//!
//! assert_eq!(duration_hms(3661.0), "1:01:01");
//! ```

/// Audio labels and equalizer settings parsing.
pub mod audio;
/// Human-readable byte-size formatting.
/// FFmpeg codec label helpers.
pub mod ffmpeg;
/// Initials-based avatar widgets and color helpers.
pub mod initials_avatar;
/// What a screen reader is told of a key that changes what plays.
pub mod key_answer;
/// Generic media browsing helpers: thumbnails and file information.
pub mod media;
/// mpv's `#AARRGGBB` color text to and from `gdk::RGBA`.
pub mod mpv_color;
/// Playback controls: the audio transport and the cut timeline.
pub mod playback;
/// The volume, speed and voice cards.
pub mod player_chrome;
/// The order of files by name, with 2 before 10.
pub mod playlist_order;
/// Rows for settings windows.
pub mod preference_rows;
pub mod seek_bar;
/// The bars over a video, and when they hide.
pub mod surface;
/// Texts of this crate, in the program's language.
pub mod text;
/// Times and lengths as text.
pub mod time;
/// Track label formatting for mpv and ffprobe stream lists.
pub mod track_labels;

pub use text::install_media_components_translator;
