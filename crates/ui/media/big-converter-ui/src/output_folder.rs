//! The choice of the folder for the new files.

use std::path::{Path, PathBuf};

use adw::prelude::*;
use big_gtk_kit::file_dialog::{FileRequest, local_path, present};
use big_media_data::i18n::i18n;

/// Ask over `parent` for the folder to save in, starting at `current`. `chosen`
/// gets nothing where the person gave no answer.
pub fn choose_output_folder(
    parent: &impl IsA<gtk::Window>,
    current: Option<&Path>,
    chosen: impl FnOnce(Option<PathBuf>) + 'static,
) {
    let mut request = FileRequest::select_folder().titled(i18n("Choose Output Folder"));
    if let Some(folder) = current {
        request = request.starting_in(folder);
    }
    present(Some(parent.upcast_ref()), request, |answer| {
        chosen(local_path(answer));
    });
}
