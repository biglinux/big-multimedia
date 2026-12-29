//! The windows and panels of the audio player. `audio_shell` is the window and
//! everything else is shown in it.
//!
//! The playback bar, lyrics, radio, podcasts, downloads and the file browser
//! are in the `big-player-ui` crate.

/// The window of the player.
pub mod audio_shell;
/// The "Add to Playlist" menu.
mod library_dialogs;
/// The bar over the library: grouping, age and search.
mod library_grouping_ui;
/// The music folders dialog.
mod library_io;
/// The library at the left of the window.
pub mod library_panel;
/// The dialog that edits the tags of a song.
mod library_tag_editor;
/// The tree of artists, albums and songs. `library_query` fills it.
pub(crate) mod library_tree;
/// The Playlists dialog.
pub mod playlist_library_dialog;
/// The toolbar of the queue, its main menu, and what shows when it is empty.
mod queue_chrome;
/// The keys and the context menu of the queue.
mod queue_interactions;
/// The queue on screen.
pub mod queue_panel;
/// The progress of a scan of the music folders.
mod scan_progress;
/// The colors of the player.
pub(crate) mod theming;
/// The drawn track lists of the queue and the library: columns, sorting, stars.
mod track_list;
/// The Review Unavailable Files dialog.
mod unavailable_dialog;

use std::path::PathBuf;

use big_gtk_kit::file_dialog::{self, FileRequest};
use big_media_components::time::duration_hm;
use big_media_data::i18n::ni18n;

/// Ask for a folder and hand its path on; a canceled dialog does nothing.
fn pick_music_folder(
    parent: Option<&gtk::Window>,
    title: String,
    on_path: impl FnOnce(PathBuf) + 'static,
) {
    let request = FileRequest::select_folder().titled(title);
    file_dialog::present(parent, request, |answer| {
        if let Some(path) = file_dialog::local_path(answer) {
            on_path(path);
        }
    });
}

/// "3 tracks" in the locale's plural form for `count`.
fn track_count_text(count: u64) -> String {
    ni18n("{count} track", "{count} tracks", count).replace("{count}", &count.to_string())
}

/// "3 tracks · 12 min" in the locale's plural form for `count`.
fn track_count_duration_text(count: u64, total_secs: f64) -> String {
    ni18n(
        "{count} track · {duration}",
        "{count} tracks · {duration}",
        count,
    )
    .replace("{count}", &count.to_string())
    .replace("{duration}", &duration_hm(total_secs))
}
