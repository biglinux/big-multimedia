//! What the windows of the audio and video converters share: their files, how
//! a conversion goes, and what there is to tell of each file.

#![warn(missing_docs)]

mod band;
mod batch;
mod details;
mod drops;
mod inspection;
mod log;
mod only_window;
mod options;
mod order;
mod refusals;
pub mod settings_file;

pub use band::{Work, WorkBand};
pub use batch::Batch;
pub use details::{Details, Told};
pub use drops::take_drops;
pub use inspection::Inspection;
pub use log::Log;
pub use only_window::OnlyWindow;
pub use options::{Choice, OptionCards, OptionRow, option_list};
pub use order::{Ordering, order_by_dragging, order_with_keys};
pub use refusals::{Refusals, tell};
pub use settings_file::SettingsFile;
