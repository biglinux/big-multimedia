//! The BigLinux audio converter: a window over `big-media-convert`, opened by
//! the program it shares with the audio player.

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
