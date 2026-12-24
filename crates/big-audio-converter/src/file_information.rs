//! All there is to know about a file of the queue.

use std::rc::Rc;
use std::sync::atomic::AtomicBool;

use adw::prelude::*;
use big_media_app::desktop::reveal_in_file_manager;
use big_media_components::media::file_metadata_dialog::{
    BigMediaFileMetadataDialogLabels, BigMediaFileMetadataDialogSpec, BigMediaFileReport,
    show_media_file_metadata_dialog,
};
use big_media_components::player_chrome::spawn_blocking_result;
use big_media_data::i18n::i18n;
use big_media_data::media_probe::probe_json;
use big_media_engines::url::path_text;

use crate::queue::QueueEntry;

/// Show the file of `entry` over `parent`.
pub fn show(parent: &impl IsA<gtk::Window>, entry: &QueueEntry) {
    let labels = BigMediaFileMetadataDialogLabels::translated(i18n);
    let state = entry.state();
    let path = state.path.clone();
    let mut spec = BigMediaFileMetadataDialogSpec::new(path.clone(), labels);
    spec = spec.duration_secs(state.seconds);
    spec.open_folder = Some(Rc::new(|path| reveal_in_file_manager(&path)));
    let dialog = show_media_file_metadata_dialog(parent, spec);
    spawn_blocking_result(
        move || match std::fs::metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                BigMediaFileReport::Missing
            }
            Err(_) => BigMediaFileReport::Unreadable { size: None },
            Ok(file) => match probe_json(&path_text(&path), &AtomicBool::new(false)) {
                Ok(media_metadata) => BigMediaFileReport::Read {
                    size: file.len(),
                    media_metadata,
                },
                Err(_) => BigMediaFileReport::Unreadable {
                    size: Some(file.len()),
                },
            },
        },
        move |report| dialog.show_report(&report),
    );
}
