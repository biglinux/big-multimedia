//! The BigLinux audio converter: its window over `big-media-convert`.

// Linked for the C allocation functions it defines; nothing calls it by name.
use big_media_allocator as _;

mod app;
mod batch;
mod choices;
mod file_information;
mod inspection;
mod layout;
mod queue;
mod queue_view;
mod sidebar;
mod window;

pub use app::run;
