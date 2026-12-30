//! The BigLinux audio converter: a window over `big-media-convert`, opened by
//! the program it shares with the audio player.
//!
//! - `app`: the command line, and the one window of the converter.
//! - `choices`: what a person chose, as it is saved; `FORMATS` lists the formats.
//! - `conversion_details`: the dialog with the log and the result of one file.
//! - `layout`: the widgets of the window.
//! - `pauses`: "Remove pauses", and undoing it.
//! - `player_bar`: the waveform and the playback controls under the list.
//! - `preview`: plays a file with its effects, before it is converted.
//! - `queue`, `queue_view`: the files to convert, and the list that shows them.
//! - `sidebar`: the options beside the list.
//! - `window`: joins the parts: a message for each thing a person does.

mod app;
mod choices;
mod conversion_details;
mod layout;
mod pauses;
mod player_bar;
mod preview;
mod queue;
mod queue_view;
mod sidebar;
mod window;

pub use app::{add_options, answer, is_named, is_open, open};
