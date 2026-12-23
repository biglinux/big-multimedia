//! Queue interactions for the `PlaylistPanel`: Delete/Backspace removal and the
//! right-click track context menu. Each emits an `Output` intent; the shell
//! owns the queue mutation + undo.

use adw::prelude::*;
use gtk::{gdk, glib};
use relm4::ComponentSender;

use big_media_widgets::feedback::context_popover::BigContextPopover;
use big_media_widgets::layout::dialog_footer::{BigDialogFooter, BigDialogFooterSpec};
use big_relm4_components::layout::{
    dialog_page::BigDialogPage, preferences::BigPreferencesGroupSpec,
};

use crate::db::models::Track;
use crate::i18n::i18n;
use big_media_runtime::converter_handoff;

use super::playlist_panel::{PlaylistPanel, PlaylistPanelOutput};
use super::track_count_text;
use super::track_list::press_star;

fn is_queue_delete_key(keyval: gdk::Key) -> bool {
    keyval == gdk::Key::Delete || keyval == gdk::Key::BackSpace
}

pub(super) fn valid_reorder_source_index(raw_index: i64) -> Option<usize> {
    if raw_index < 0 {
        None
    } else {
        Some(raw_index as usize)
    }
}

fn remove_from_queue_label(count: usize) -> String {
    if count > 1 {
        format!("{} ({count})", i18n("Remove from Queue"))
    } else {
        i18n("Remove from Queue")
    }
}

fn should_show_single_track_actions(count: usize) -> bool {
    count == 1
}

fn downloadable_episode_items(selected: &[(usize, Track)]) -> Vec<(String, String)> {
    selected
        .iter()
        .filter(|(_, track)| big_media_engines::url::is_http_url(&track.file_path))
        .map(|(_, track)| (track.file_path.clone(), track.display_title().to_string()))
        .collect()
}

fn download_episode_label(episode_count: usize) -> Option<String> {
    match episode_count {
        0 => None,
        1 => Some(i18n("Download Episode…")),
        count => Some(format!("{} ({count})", i18n("Download Episodes…"))),
    }
}

/// Delete/Backspace on the selection → `RemoveTracks` (queue indices).
pub(super) fn wire_delete_key(
    view: &big_item_view::ItemView,
    selection: &gtk::MultiSelection,
    sender: &ComponentSender<PlaylistPanel>,
) {
    let key = gtk::EventControllerKey::new();
    let (sel, out) = (selection.downgrade(), sender.clone());
    key.connect_key_pressed(move |_, keyval, _, _| {
        if !is_queue_delete_key(keyval) {
            return glib::Propagation::Proceed;
        }
        let Some(sel) = sel.upgrade() else {
            return glib::Propagation::Proceed;
        };
        let bitset = sel.selection();
        let indices: Vec<usize> = (0..bitset.size())
            .map(|nth| bitset.nth(nth as u32) as usize)
            .collect();
        if indices.is_empty() {
            return glib::Propagation::Proceed;
        }
        let _ = out.output(PlaylistPanelOutput::RemoveTracks { indices });
        glib::Propagation::Stop
    });
    view.add_controller(key);
}

/// Build + pop the per-track context menu; every item emits an `Output` intent.
pub(super) fn show_track_context_menu(
    widget: &big_item_view::ItemView,
    x: f64,
    y: f64,
    selected: Vec<(usize, Track)>,
    sender: &ComponentSender<PlaylistPanel>,
) {
    let count = selected.len();
    let first_idx = selected[0].0;
    let first_track = selected[0].1.clone();
    // Streams are no files to show, delete or convert.
    let local = selected
        .iter()
        .all(|(_, track)| !big_media_engines::url::is_stream_uri(&track.file_path));

    let menu = BigContextPopover::new(false);

    {
        let out = sender.clone();
        menu.append_button(i18n("Play"), &[], move || {
            let _ = out.output(PlaylistPanelOutput::JumpTo { index: first_idx });
        });
    }
    {
        let label = remove_from_queue_label(count);
        let indices: Vec<usize> = selected.iter().map(|(i, _)| *i).collect();
        let out = sender.clone();
        menu.append_button(label, &[], move || {
            let _ = out.output(PlaylistPanelOutput::RemoveTracks {
                indices: indices.clone(),
            });
        });
    }

    if should_show_single_track_actions(count) && first_track.in_library() {
        let view = widget.downgrade();
        let out = sender.clone();
        let stars = rating_stars(first_track.rating);
        menu.append_icon_choices(&i18n("Rating"), &stars, move |chosen| {
            let star = i32::try_from(chosen + 1).unwrap_or(5);
            if let Some(view) = view.upgrade()
                && let Some(store) = view
                    .model()
                    .and_downcast::<gtk::MultiSelection>()
                    .and_then(|selection| selection.model())
                    .and_downcast::<gtk::gio::ListStore>()
            {
                let position = first_idx as u32;
                if let Some((id, rating)) = press_star(&store, position, star) {
                    view.refresh(position..position + 1);
                    let _ = out.output(PlaylistPanelOutput::RateTrack { id, rating });
                }
            }
        });
    }

    if should_show_single_track_actions(count) {
        menu.append_separator();
        {
            let out = sender.clone();
            let t = Box::new(first_track.clone());
            menu.append_button(i18n("Track Info"), &[], move || {
                let _ = out.output(PlaylistPanelOutput::ShowTrackInfo(t.clone()));
            });
        }
        if first_track.in_library() {
            let out = sender.clone();
            let path = first_track.file_path.clone();
            menu.append_button(i18n("Add to Playlist…"), &[], move || {
                let _ = out.output(PlaylistPanelOutput::ShowAddToPlaylistDialog(path.clone()));
            });
        }
        if local {
            let out = sender.clone();
            let fp = first_track.file_path;
            menu.append_button(i18n("Show in File Manager"), &[], move || {
                let _ = out.output(PlaylistPanelOutput::RevealInFileManager(fp.clone()));
            });
        }
    }

    // Podcast episodes only (HTTP URLs).
    let http_episodes = downloadable_episode_items(&selected);
    if let Some(label) = download_episode_label(http_episodes.len()) {
        let out = sender.clone();
        menu.append_button(label, &[], move || {
            let _ = out.output(PlaylistPanelOutput::DownloadEpisodes(http_episodes.clone()));
        });
    }

    let convertible = local && converter_handoff::is_installed(converter_handoff::AUDIO_CONVERTER);
    if local {
        menu.append_separator();
        let label = delete_storage_heading(count);
        let out = sender.clone();
        let items = selected.clone();
        let parent = widget.root().and_downcast::<gtk::Window>();
        menu.append_button(label, &["error"], move || {
            show_delete_confirm(parent.as_ref(), items.clone(), &out);
        });
    }
    if convertible {
        let out = sender.clone();
        let paths: Vec<String> = selected.iter().map(|(_, t)| t.file_path.clone()).collect();
        menu.append_button(i18n("Edit / Convert…"), &[], move || {
            let _ = out.output(PlaylistPanelOutput::ConvertTracks(paths.clone()));
        });
    }

    // The view scrolls itself: its own coordinates are what is on screen.
    menu.popup_at(widget, x, y);
}

/// The Rating line's five stars, `rating` of them filled. The last filled one
/// says that pressing it takes the rating back.
fn rating_stars(rating: i32) -> Vec<(&'static str, String)> {
    (1..=5)
        .map(|star| {
            let icon = if star <= rating {
                "starred-symbolic"
            } else {
                "non-starred-symbolic"
            };
            let name = if star == rating {
                i18n("Remove Rating")
            } else {
                i18n("{} of 5 stars").replace("{}", &star.to_string())
            };
            (icon, name)
        })
        .collect()
}

/// Trash-vs-permanent confirm; on confirm emits `DeleteTracksFromStorage`.
fn show_delete_confirm(
    parent: Option<&gtk::Window>,
    items: Vec<(usize, Track)>,
    sender: &ComponentSender<PlaylistPanel>,
) {
    let heading = delete_storage_heading(items.len());
    let count = items.len();
    let title = items
        .first()
        .map(|(_, track)| track.display_title().into_owned());

    let dialog = big_gtk_kit::dialog::Dialog::builder(parent)
        .title(&heading)
        .content_width(440)
        .content_height(280)
        .build();
    let page = BigDialogPage::plain();
    page.content().set_spacing(12);
    let question = page.append_description("");

    let group = BigPreferencesGroupSpec::untitled().build();
    let perm_row = adw::SwitchRow::builder()
        .title(i18n("Delete Permanently"))
        .subtitle(i18n("Skip trash: cannot be undone"))
        .active(false)
        .build();
    group.add(&perm_row);
    page.content().append(&group);

    let footer = BigDialogFooter::new(
        &BigDialogFooterSpec::new(i18n("Cancel"), "").with_accept_css_classes(&[]),
    );
    let accept = footer.accept_button().downgrade();
    let ask = move |permanent: bool| {
        question.set_label(&delete_storage_body(count, title.as_deref(), permanent));
        let Some(accept) = accept.upgrade() else {
            return;
        };
        if permanent {
            accept.set_label(&i18n("Delete Permanently"));
            accept.add_css_class("destructive-action");
        } else {
            accept.set_label(&i18n("Move to Trash"));
            accept.remove_css_class("destructive-action");
        }
    };
    ask(perm_row.is_active());
    perm_row.connect_active_notify(move |row| ask(row.is_active()));
    page.root().add_bottom_bar(footer.root());
    dialog.set_child(Some(page.root()));

    let out = sender.clone();
    let dialog_weak = dialog.downgrade();
    footer.accept_button().connect_clicked(move |_| {
        let _ = out.output(PlaylistPanelOutput::DeleteTracksFromStorage {
            items: items.clone(),
            permanent: perm_row.is_active(),
        });
        if let Some(dialog) = dialog_weak.upgrade() {
            dialog.close();
        }
    });

    footer.close_on_cancel(&dialog);
    dialog.set_focus(Some(footer.cancel_button()));
    dialog.present();
}

fn delete_storage_heading(count: usize) -> String {
    if count == 1 {
        i18n("Delete from Storage")
    } else {
        format!("{} ({count})", i18n("Delete from Storage"))
    }
}

fn delete_storage_body(count: usize, single_title: Option<&str>, permanent: bool) -> String {
    let question = match (count == 1, permanent) {
        (true, false) => i18n("Move this file to the trash?"),
        (true, true) => i18n("Delete this file permanently?"),
        (false, false) => i18n("Move these files to the trash?"),
        (false, true) => i18n("Delete these files permanently?"),
    };
    let what = if count == 1 {
        single_title.unwrap_or_default().to_owned()
    } else {
        track_count_text(count as u64)
    };
    format!("{question}\n\n{what}")
}

#[cfg(test)]
mod tests;
