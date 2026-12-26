//! The BigLinux audio converter: its window over `big-media-convert`.

// Linked for the C allocation functions it defines; nothing calls it by name.
use big_media_allocator as _;

mod app;
mod batch;
mod choices;
mod conversion_details;
mod file_information;
mod inspection;
mod kept;
mod layout;
mod levels;
mod pause_card;
mod pauses;
mod player_bar;
mod preview;
mod queue;
mod queue_view;
mod segment_editor;
mod sidebar;
mod view;
mod waveform;
mod window;

pub use app::run;
