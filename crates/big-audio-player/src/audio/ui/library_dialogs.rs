//! Shared "Add to Playlist" picker for the library panel (push-model).
//!
//! The library tree and the queue open it from their context menus. The shell
//! resolves the existing playlists and pushes them in as
//! `playlists: &[(id, name)]`; the panel never queries the DB. Picking a row
//! emits `AddTracksToPlaylist`; the "New Playlist" entry emits
//! `CreatePlaylistWithTracks`.

use adw::prelude::*;
use big_media_widgets::layout::{
    dialog_footer::{BigDialogFooter, BigDialogFooterSpec},
    name_prompt::BigNamePromptSpec,
};
use big_media_widgets::list::navigation_row::{BigNavigationRow, BigNavigationRowSpec};
use big_relm4_components::layout::dialog_page::BigDialogPage;
use relm4::ComponentSender;

use big_media_data::i18n::i18n;

use super::library_panel::{LibraryPanel, LibraryPanelOutput};
use super::playlist_library_dialog::prompt_playlist_name;

/// Present the add-to-playlist picker for the tracks of `track_ids`: a row for
/// each `(id, name)` in `playlists`, and a "New Playlist" button that asks a
/// name. `parent` is the toplevel window.
pub(super) fn show_add_to_playlist(
    parent: &gtk::Window,
    track_ids: &[i64],
    playlists: &[(i64, String)],
    sender: &ComponentSender<LibraryPanel>,
) {
    let dialog = big_gtk_kit::dialog::Dialog::builder(Some(parent))
        .title(i18n("Add to Playlist"))
        .content_width(420)
        .content_height(360)
        .build();
    let page = BigDialogPage::scrolled_clamped(420, 320);
    page.content().set_spacing(12);
    page.content()
        .append(&playlist_list(&dialog, track_ids, playlists, sender));

    let footer = BigDialogFooter::new(&BigDialogFooterSpec::new(
        i18n("Close"),
        i18n("New Playlist"),
    ));
    page.root().add_bottom_bar(footer.root());
    dialog.set_child(Some(page.root()));

    footer.close_on_cancel(&dialog);

    let out = sender.clone();
    let track_ids = track_ids.to_vec();
    let taken: Vec<String> = playlists.iter().map(|(_, name)| name.clone()).collect();
    let parent_weak = parent.downgrade();
    let dialog_weak = dialog.downgrade();
    footer.accept_button().connect_clicked(move |_| {
        if let Some(dialog) = dialog_weak.upgrade() {
            dialog.close();
        }
        if let Some(parent) = parent_weak.upgrade() {
            present_new_playlist_dialog(
                parent.upcast_ref(),
                track_ids.clone(),
                taken.clone(),
                &out,
            );
        }
    });

    dialog.present();
}

/// The playlists to choose from, or a line that says there are none.
fn playlist_list(
    dialog: &big_gtk_kit::dialog::Dialog,
    track_ids: &[i64],
    playlists: &[(i64, String)],
    sender: &ComponentSender<LibraryPanel>,
) -> gtk::ListBox {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list".to_string()])
        .build();
    list.update_property(&[gtk::accessible::Property::Label(&i18n("Playlists"))]);

    for (playlist_id, name) in playlists {
        list.append(&playlist_row(dialog, *playlist_id, name, track_ids, sender));
    }

    if playlists.is_empty() {
        let empty_label = gtk::Label::builder()
            .label(i18n("No playlists yet"))
            .halign(gtk::Align::Center)
            .margin_top(18)
            .margin_bottom(18)
            .build();
        empty_label.add_css_class("dimmed");
        list.append(&empty_label);
    }
    list
}

/// A row that adds the tracks to the playlist and closes the picker.
fn playlist_row(
    dialog: &big_gtk_kit::dialog::Dialog,
    playlist_id: i64,
    name: &str,
    track_ids: &[i64],
    sender: &ComponentSender<LibraryPanel>,
) -> adw::ActionRow {
    let row = BigNavigationRow::new(
        BigNavigationRowSpec::new(name)
            .prefix_icon_name("playlist-symbolic")
            .action_label(i18n("Add to Playlist")),
    )
    .into_root();
    let (track_ids, name) = (track_ids.to_vec(), name.to_owned());
    let out = sender.clone();
    let dialog_weak = dialog.downgrade();
    row.connect_activated(move |_| {
        let _ = out.output(LibraryPanelOutput::AddTracksToPlaylist {
            track_ids: track_ids.clone(),
            playlist_id,
            name: name.clone(),
        });
        if let Some(dialog) = dialog_weak.upgrade() {
            dialog.close();
        }
    });
    row
}

/// Name-entry dialog for "New Playlist" → `CreatePlaylistWithTracks`.
fn present_new_playlist_dialog(
    parent: &gtk::Widget,
    track_ids: Vec<i64>,
    taken: Vec<String>,
    sender: &ComponentSender<LibraryPanel>,
) {
    let spec = BigNamePromptSpec {
        title: i18n("New Playlist"),
        description: None,
        entry_title: i18n("Playlist name"),
        prefill: String::new(),
        accept_label: i18n("Create"),
        content_width: 420,
        content_height: 220,
    };
    let out = sender.clone();
    prompt_playlist_name(Some(parent), &spec, taken, move |name| {
        let track_ids = track_ids.clone();
        let _ = out.output(LibraryPanelOutput::CreatePlaylistWithTracks { name, track_ids });
    });
}
