//! App-local Relm4 glue for the audio player.
//!
//! Reusable player panels live in the `big-player-ui` crate (lyrics, playback
//! bar, podcast, downloads, file browser, radio). They are engine-free, so other media
//! apps can reuse them. Only app-specific wiring stays here: the `AudioShell`
//! root and the library/playlist composition.

/// Relm4 root component (audio window + child panels + engine state).
pub mod audio_shell;
/// Shared app-local library dialogs (add-to-playlist picker).
mod library_dialogs;
/// Grouping / age / search controls bar.
mod library_grouping_ui;
/// Playlist import/export, save-as, folder-manage dialogs.
mod library_io;
/// App-local library panel (push-model; tree | detail; DB is shell-owned).
pub mod library_panel;
/// Tag editor dialog.
mod library_tag_editor;
/// Left-pane library tree (TreeListModel of BrowserNode; atomic preload).
/// `pub(crate)` so `library_query` can build the `LibraryTreeSnapshot` payload.
pub(crate) mod library_tree;
/// Queue-panel chrome: toolbar, empty states, column-config dialog.
mod playlist_chrome;
/// Queue interactions: Delete removal and the track context menu.
mod playlist_interactions;
/// Playlist library dialog (save / load / rename / export / import / delete).
pub mod playlist_library_dialog;
/// App-local playlist/queue panel (push-model; queue is shell-owned).
pub mod playlist_panel;
/// Audio appearance application (palette + high-contrast CSS providers).
pub(crate) mod theming;
/// The drawn track lists of the queue and the library: columns, sorting, stars.
mod track_list;

/// Paged review and confirmed removal of unavailable library records.
mod unavailable_dialog;

/// Import progress and cooperative cancellation without blocking GTK.
mod scan_progress;

use std::path::PathBuf;

use crate::i18n::ni18n;
use big_gtk_kit::file_dialog::{self, FileRequest};
use big_media_components::time::duration_hm;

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
