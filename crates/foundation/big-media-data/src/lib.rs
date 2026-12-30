//! What the players and converters read, save and fetch, without GTK, mpv or
//! FFmpeg's libraries.
//!
//! - [`background`]: the workers that run saves in the background.
//! - [`config`]: the program's version and the names of its folders.
//! - `db`: the music library's SQLite database.
//! - [`deferred`]: small files saved in the background, such as the favorites.
//! - [`disk_cache`]: files kept on disk to be fetched only once.
//! - [`error`]: the errors of this crate.
//! - [`i18n`]: translated texts.
//! - `library`: tags, MusicBrainz, lyrics, covers and podcasts.
//! - [`media_probe`]: runs ffprobe and reads its answer.
//! - `radio`: the Radio Browser directory of stations.
//! - [`settings`]: the settings and their keys.
//! - [`staging`]: files written beside the person's own, replacing none.
//!
//! `db`, `library` and `radio` are Cargo features. HTTP is
//! `big_os_kit::http_client`, and `big_media_engines::url` says which addresses
//! may be opened.

#![forbid(unsafe_code)]

pub mod background;
pub mod config;
#[cfg(feature = "db")]
pub mod db;
pub mod deferred;
pub mod disk_cache;
pub mod error;
pub mod i18n;
#[cfg(feature = "library")]
pub mod library;
pub mod media_probe;
#[cfg(feature = "radio")]
pub mod radio;
pub mod settings;
pub mod staging;

// Root re-export, as in `big-media-runtime`; the `db` queries use
// `crate::Result`.
pub use error::{Error, Result};
