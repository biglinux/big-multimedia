//! The BigLinux video converter: a window over `big-media-convert`, opened by
//! the program it shares with the video player.

mod app;
mod choices;
mod controls;
mod conversion_details;
mod done;
mod drawing;
mod edits;
mod estimates;
mod exchange;
mod joined;
mod kept;
mod layout;
mod names;
mod on_top;
mod one_video;
mod originals;
mod own_choices;
mod pages;
mod pictures;
mod plan;
mod presets;
mod queue;
mod queue_view;
mod save_dialog;
mod shut_down;
mod sidebar;
mod title;
mod to_drive;
mod unfinished;
mod welcome;
mod window;

pub use app::{edit, is_named, is_open, open, open_edited, start};
pub use edits::{
    Begun, EditRequest, Edited, Editor, Edits, News, Saving, StartRequest, changed_size, title,
};
pub use joined::{Joined, JoinedClip, Shape};
pub use kept::{KeptEdit, making_way};
pub use names::{sound_names, turned_text};
pub use on_top::{Mark, MarkShape, OnTop, OnTopKind};
pub use one_video::still;
pub use pictures::{still_of, thumbnail};
pub use title::{DrawnTitle, Title, TitleSize};
