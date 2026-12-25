use std::rc::Rc;

use adw::prelude::*;
use big_gtk_kit::file_dialog::{self, FileRequest};
use big_media_app::desktop::install_action;
use big_media_components::media::files::PLAYLIST_EXTENSIONS;
use gtk::{gio, glib};

use super::super::{BrowserState, VideoBrowserSidebarOutput};
use crate::i18n::i18n;
use crate::media::playlist;
use crate::settings::keys;
use big_media_runtime::media::playlist_export::{
    playlist_export_message, playlist_save_request, show_playlist_export_result,
};

/// Register the stateful + plain actions backing the overflow menu.
pub(crate) fn install_menu_actions(state: &Rc<BrowserState>, group: &gio::SimpleActionGroup) {
    use glib::prelude::ToVariant;

    // Shuffle: boolean toggle. mpv plays in random order; the listing keeps
    // its folder order.
    install_toggle(
        group,
        "shuffle",
        state.settings.get_bool(keys::PLAYLIST_SHUFFLE),
        {
            let state = state.clone();
            move |on| {
                let _ = state
                    .sender
                    .output(VideoBrowserSidebarOutput::SetShuffle(on));
            }
        },
    );

    // Repeat: radio (no / file / playlist).
    let repeat = gio::SimpleAction::new_stateful(
        "loop",
        Some(glib::VariantTy::STRING),
        &state.settings.get_string(keys::LOOP_MODE).to_variant(),
    );
    repeat.connect_activate({
        let state = state.clone();
        move |action, target| {
            if let Some(mode) = target.and_then(glib::Variant::get::<String>) {
                action.set_state(&mode.to_variant());
                let _ = state
                    .sender
                    .output(VideoBrowserSidebarOutput::SetLoopMode(mode));
            }
        }
    });
    group.add_action(&repeat);

    // Include subfolders: boolean toggle; re-scans the current folder.
    install_toggle(
        group,
        "recursive",
        state.settings.get_bool(keys::PLAYLIST_FOLDER_RECURSIVE),
        {
            let state = state.clone();
            move |on| {
                state.settings.put_bool(keys::PLAYLIST_FOLDER_RECURSIVE, on);
                let folder = state.folder.borrow().clone();
                if let Some(folder) = folder {
                    state.navigate_to_folder(&folder);
                } else {
                    state.rebuild();
                }
            }
        },
    );

    // Sort key: radio (name / date / size).
    let sort = gio::SimpleAction::new_stateful(
        "sort",
        Some(glib::VariantTy::STRING),
        &state.settings.get_string(keys::PLAYLIST_SORT).to_variant(),
    );
    sort.connect_activate({
        let state = state.clone();
        move |action, target| {
            if let Some(key) = target.and_then(glib::Variant::get::<String>) {
                action.set_state(&key.to_variant());
                state.settings.put_string(keys::PLAYLIST_SORT, &key);
                apply_sort(&state);
            }
        }
    });
    group.add_action(&sort);

    // Reverse order: boolean toggle; re-applies the sort descending.
    install_toggle(
        group,
        "reverse",
        state.settings.get_bool(keys::PLAYLIST_SORT_DESC),
        {
            let state = state.clone();
            move |on| {
                state.settings.put_bool(keys::PLAYLIST_SORT_DESC, on);
                apply_sort(&state);
            }
        },
    );

    install_action(group, "save", {
        let state = state.clone();
        move || save_playlist(&state)
    });
    install_action(group, "load", {
        let state = state.clone();
        move || load_playlist_file(&state)
    });
    install_action(group, "clear", {
        let state = state.clone();
        move || clear_playlist(&state)
    });
}

/// A check item of the menu. Without an `activate` handler GIO flips a boolean
/// action through `change-state`, which stores the new value here.
fn install_toggle(
    group: &gio::SimpleActionGroup,
    name: &str,
    initial: bool,
    on_change: impl Fn(bool) + 'static,
) {
    let action = gio::SimpleAction::new_stateful(name, None, &initial.to_variant());
    action.connect_change_state(move |action, value| {
        if let Some(on) = value.and_then(glib::Variant::get::<bool>) {
            action.set_state(&on.to_variant());
            on_change(on);
        }
    });
    group.add_action(&action);
}

/// Re-sort the listing per the persisted key + direction, keeping the current
/// item lit.
fn apply_sort(state: &Rc<BrowserState>) {
    let key = state.settings.get_string(keys::PLAYLIST_SORT);
    let desc = state.settings.get_bool(keys::PLAYLIST_SORT_DESC);
    // Date and size sorts stat every file: run them off the GTK thread (a big
    // folder on a network mount would freeze the window).
    let before = state.entries.borrow().clone();
    let state = state.clone();
    big_media_components::player_chrome::spawn_blocking_result(
        {
            let mut list = before.clone();
            move || {
                playlist::sort_paths(&mut list, &key, desc);
                list
            }
        },
        move |sorted| {
            // The listing may have changed while sorting; don't clobber it.
            if *state.entries.borrow() == before {
                state.entries.replace(sorted);
                // Keep the current item lit at its new position.
                state.recompute_pos();
                state.rebuild();
            }
        },
    );
}

/// Clear the play queue + the shell's mpv playlist (overflow menu action).
fn clear_playlist(state: &Rc<BrowserState>) {
    state.queue.replace(Vec::new());
    state.recompute_pos();
    state.rebuild();
    let _ = state.sender.output(VideoBrowserSidebarOutput::Clear);
}

/// Save the current play queue to an `.m3u8` (overflow menu action).
fn save_playlist(state: &Rc<BrowserState>) {
    let Some(window) = state.window() else {
        return;
    };
    let state = state.clone();
    let request = playlist_save_request(i18n("Save Playlist"));
    file_dialog::present(Some(window.upcast_ref()), request, move |answer| {
        let Some(path) = file_dialog::local_path(answer) else {
            return;
        };
        let items: Vec<_> = state
            .queue
            .borrow()
            .iter()
            .cloned()
            .map(playlist::PlaylistItem::new)
            .collect();
        let parent = state.window().map(|w| w.downgrade());
        crate::settings::saving::acknowledged_task(
            false,
            move || playlist::write_m3u(&path, &items).map_err(std::io::Error::other),
            move |result| {
                let message = playlist_export_message(result.is_ok());
                show_playlist_export_result(parent.as_ref(), &message);
            },
        );
    });
}

/// Load a playlist file as the play queue and start it (overflow menu
/// action). The shell reads it off the main loop and pushes the queue back.
fn load_playlist_file(state: &Rc<BrowserState>) {
    let Some(window) = state.window() else {
        return;
    };
    let sender = state.sender.clone();
    file_dialog::present(
        Some(window.upcast_ref::<gtk::Window>()),
        FileRequest::open_file()
            .titled(i18n("Load Playlist"))
            .offering_suffixes(i18n("Playlists"), PLAYLIST_EXTENSIONS),
        move |answer| {
            let Some(path) = file_dialog::local_path(answer) else {
                return;
            };
            let _ = sender.output(VideoBrowserSidebarOutput::OpenPlaylist(
                big_media_engines::url::path_text(&path).into_owned(),
            ));
        },
    );
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    #[test]
    fn toggle_flips_on_activate() {
        let group = gio::SimpleActionGroup::new();
        let seen = Rc::new(RefCell::new(Vec::new()));
        install_toggle(&group, "shuffle", false, {
            let seen = seen.clone();
            move |on| seen.borrow_mut().push(on)
        });
        group.activate_action("shuffle", None);
        group.activate_action("shuffle", None);
        assert_eq!(*seen.borrow(), [true, false]);
        assert_eq!(
            group.action_state("shuffle").and_then(|s| s.get::<bool>()),
            Some(false)
        );
    }
}
