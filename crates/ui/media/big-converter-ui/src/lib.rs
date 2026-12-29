//! What the windows of the audio and video converters share: their files, their
//! actions, how a conversion goes, and what there is to tell of each file.

#![warn(missing_docs)]

mod actions;
mod add_button;
mod away;
mod band;
mod batch;
mod deleting;
mod details;
mod drops;
mod file_information;
mod inspection;
mod kept;
mod levels;
mod log;
mod only_window;
mod options;
mod order;
mod originals;
mod output_folder;
mod parts_marking;
mod pause_card;
mod pauses;
mod queue;
mod queue_list;
mod refusals;
pub mod segment_editor;
pub mod settings_file;
mod shortcuts;
mod shot;
pub mod waveform;

pub use actions::{action, action_on_id, switch_action};
pub use add_button::add_button;
pub use away::{KeepAwake, notify, notify_when_away};
pub use band::{Work, WorkBand, time_to_end};
pub use batch::Batch;
pub use deleting::{ask_to_delete, not_deleted};
pub use details::{Details, Told, end_of};
pub use drops::take_drops;
pub use file_information::show_file_information;
pub use inspection::Inspection;
pub use kept::{Kept, Sound};
pub use levels::LevelReader;
pub use log::Log;
pub use only_window::{OnlyWindow, enable_action, least_window};
pub use options::{Choice, OptionCards, OptionRow, current_choice, option_list};
pub use order::{Ordering, order_by_dragging};
pub use originals::originals_told;
pub use output_folder::choose_output_folder;
pub use pause_card::{PauseAct, PauseCard};
pub use pauses::{PAUSE_LENGTHS, PauseSearch, PauseStage, Pauses, Search, SearchNews};
pub use queue::{Entries, MOST_FILES, QueueEntry, QueueItem};
pub use queue_list::{QueueRow, RowContent, queue_list};
pub use refusals::{Refusals, not_added, tell};
pub use settings_file::SettingsFile;
pub use shortcuts::{Key, Named, show_keys, show_shortcuts};
pub use shot::{Shot, blurred, contained};
