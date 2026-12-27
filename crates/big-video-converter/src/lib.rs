//! The BigLinux video converter: a window over `big-media-convert`, opened by
//! the program it shares with the video player.

mod app;
mod choices;
mod controls;
mod conversion_details;
mod done;
mod edits;
mod estimates;
mod exchange;
mod joined;
mod layout;
mod names;
mod one_video;
mod originals;
mod own_choices;
mod pages;
mod pictures;
mod plan;
mod presets;
mod queue;
mod queue_view;
mod shut_down;
mod sidebar;
mod unfinished;
mod welcome;
mod window;

pub use app::{edit, is_named, is_open, open, open_edited};
pub use edits::{EditRequest, Edited, Editor, Edits, title};
pub use joined::{Joined, JoinedClip, Shape};
pub use one_video::still;
pub use pictures::{still_of, thumbnail};
