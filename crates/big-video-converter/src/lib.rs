//! The BigLinux video converter: a window over `big-media-convert`, opened by
//! the program it shares with the video player.
//!
//! - `app`: the command line, and the one window of the converter.
//! - `choices`: what a person chose for all the videos, as it is saved.
//! - `controls`: switches, lists and sliders that show one choice and change it.
//! - `conversion_details`: the dialog with the log and the result of one video.
//! - `done`: the sentence that tells how a conversion ended.
//! - `drawing`: pictures drawn for titles and marks, kept on disk while in use.
//! - `edits`: what the player and the editor hand over: the changes to a video.
//! - `estimates`: the size the new videos will have, worked out while a person chooses.
//! - `exchange`: saves the choices to a file and reads them on another computer.
//! - `joined`: one new video made of several videos and photos.
//! - `kept`: edits saved to go on with another day.
//! - `layout`: the widgets of the window.
//! - `names`: the names of formats, codecs and sizes on screen.
//! - `on_top`: photos, videos and marks that cover the picture for a time.
//! - `one_video`, `own_choices`: the options of one video that differ from the others.
//! - `originals`: the dialog that removes the originals after a conversion.
//! - `pages`: the dialogs the options open.
//! - `pictures`: thumbnails of videos and photos.
//! - `plan`: the sentence that tells what will be done to a video.
//! - `presets`: the profiles, bundled and the person's own.
//! - `queue`, `queue_view`: the videos to convert, and the list that shows them.
//! - `save_dialog`: saving the video of the editor.
//! - `shut_down`: the countdown before the computer shuts down.
//! - `sidebar`: the options beside the list.
//! - `title`: text drawn over the picture.
//! - `to_drive`: copies the new video to a pen drive.
//! - `unfinished`: the videos still waiting when the program ended.
//! - `welcome`: the introduction shown once.
//! - `window`: joins the parts: a message for each thing a person does.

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
