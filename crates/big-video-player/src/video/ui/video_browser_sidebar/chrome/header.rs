use std::rc::Rc;

use adw::prelude::*;
use big_gtk_kit::file_dialog::{self, FileRequest};
use big_gtk_kit::tooltip;
use big_relm4_components::layout::{hamburger_menu::popover_menu, window_handle};
use gtk::{gio, glib};

use super::super::{BrowserState, SidebarMode, VideoBrowserSidebarOutput};
use super::menu_actions::install_menu_actions;
use crate::i18n::i18n;
use crate::media::playlist;
use crate::settings::keys;
use crate::video::ui::preferences::general::{LOOP_MODE_VALUES, loop_mode_labels};

/// Mode-specific header: in Files, a "load folder" button + a files options menu
/// (subfolders / sort); in Playlist, an "add files" button + a playlist options
/// menu (shuffle / repeat / save / load / clear). Both keep the list/grid
/// toggle. The Files ⇄ Playlist switch itself lives in the main window header.
pub(crate) fn build_header(state: &Rc<BrowserState>) {
    let mode = state.mode.get();
    let title = if mode == SidebarMode::Files {
        i18n("Files")
    } else {
        i18n("Playlist")
    };
    let title = gtk::Label::builder()
        .label(title)
        .css_classes(["heading"])
        .build();
    // A card floating over the video: the window's own buttons are not
    // this header's to show (its close would quit the player).
    let sidebar_header = window_handle::header_bar(
        adw::HeaderBar::builder()
            .title_widget(&title)
            .show_start_title_buttons(false)
            .show_end_title_buttons(false),
    );
    sidebar_header.add_css_class("flat");

    // Selecting, the view and the sort act on an open folder; the places
    // page has none.
    let browsing = mode == SidebarMode::Playlist || state.folder.borrow().is_some();
    if mode == SidebarMode::Files {
        let folder_button =
            tooltip::icon_button("folder-open-symbolic", &i18n("Load folder…"), &[]);
        folder_button.connect_clicked({
            let state = state.clone();
            move |_| pick_folder(&state)
        });
        sidebar_header.pack_start(&folder_button);
    }
    if mode == SidebarMode::Files && browsing {
        // Triage multi-select toggle (creator workflow).
        let select_mode_button = tooltip::icon_toggle_button(
            "selection-mode-symbolic",
            &i18n("Select"),
            state.select_mode.get(),
            &["flat"],
        );
        select_mode_button.connect_toggled({
            let state = state.clone();
            move |button| state.set_select_mode(button.is_active())
        });
        sidebar_header.pack_start(&select_mode_button);
    } else if mode == SidebarMode::Playlist {
        let add_files_button = tooltip::icon_button("list-add-symbolic", &i18n("Add files…"), &[]);
        add_files_button.connect_clicked({
            let state = state.clone();
            move |_| add_files(&state)
        });
        sidebar_header.pack_start(&add_files_button);
    }

    // pack_end is right-to-left → menu rightmost, view toggle to its left.
    if browsing {
        sidebar_header.pack_end(&build_options_menu(state, mode));
    }
    // The list/grid toggle only makes sense for the Files browser; the Playlist
    // is always a compact ordered queue.
    if mode == SidebarMode::Files && browsing {
        sidebar_header.pack_end(&build_view_toggle(state));
    }

    if let Some(panel) = state.container() {
        panel.append(&sidebar_header);
    }
}

/// List ⇄ grid view toggle (the one frequently-used, self-evident control kept
/// out of the overflow menu).
fn build_view_toggle(state: &Rc<BrowserState>) -> gtk::Button {
    let is_grid = state.is_grid_view();
    let (icon, label) = if is_grid {
        ("view-list-symbolic", i18n("Show as list"))
    } else {
        ("view-grid-symbolic", i18n("Show as grid"))
    };
    let view_toggle_button = tooltip::icon_button(icon, &label, &["flat"]);
    view_toggle_button.connect_clicked({
        let state = state.clone();
        move |_| {
            let next = if state.is_grid_view() { "list" } else { "grid" };
            state.settings.put_string(keys::PLAYLIST_VIEW, next);
            state.rebuild();
        }
    });
    view_toggle_button
}

/// Open the folder picker, switch to Files mode, and navigate into the chosen
/// directory.
pub(crate) fn pick_folder(state: &Rc<BrowserState>) {
    let Some(window) = state.window() else {
        return;
    };
    let state = state.clone();
    file_dialog::present(
        Some(window.upcast_ref::<gtk::Window>()),
        FileRequest::select_folder().titled(i18n("Choose Video Folder")),
        move |answer| {
            let Some(folder) = file_dialog::local_path(answer) else {
                return;
            };
            state.turn_to(SidebarMode::Files);
            state.navigate_to_folder(&big_media_engines::url::path_text(&folder));
        },
    );
}

/// Add picked files to the play queue (the shell appends them to mpv and pushes
/// the updated queue back, which reveals Playlist mode).
pub(crate) fn add_files(state: &Rc<BrowserState>) {
    let Some(window) = state.window() else {
        return;
    };
    let state = state.clone();
    file_dialog::present_multiple(
        Some(window.upcast_ref::<gtk::Window>()),
        FileRequest::open_files()
            .titled(i18n("Add Video Files"))
            .offering_suffixes(i18n("Video files"), playlist::VIDEO_EXTENSIONS),
        move |answer| {
            let paths = file_dialog::local_paths(answer);
            if paths.is_empty() {
                return;
            }
            let added: Vec<String> = paths
                .into_iter()
                .map(|p| big_media_engines::url::path_text(&p).into_owned())
                .collect();
            if added.is_empty() {
                return;
            }
            let _ = state
                .sender
                .output(VideoBrowserSidebarOutput::Enqueue(added));
        },
    );
}

/// Single overflow menu (hamburger) consolidating every secondary option, each
/// a *labeled* item with a checkbox/radio that reflects its persisted state.
/// Mode-specific: Files shows folder options (subfolders, sort); Playlist shows
/// playback (shuffle, repeat) + the m3u file actions: each mode shows only what
/// belongs to it.
fn build_options_menu(state: &Rc<BrowserState>, mode: SidebarMode) -> gtk::MenuButton {
    let group = gio::SimpleActionGroup::new();
    install_menu_actions(state, &group);
    if let Some(panel) = state.container() {
        panel.insert_action_group("pl", Some(&group));
    }

    let menu = gio::Menu::new();
    match mode {
        SidebarMode::Files => {
            big_gtk_kit::menu::append_shared_section(&menu, None, "video-sidebar-folder", || {
                let sort = gio::Menu::new();
                big_gtk_kit::menu::append_shared_section(
                    &sort,
                    None,
                    "video-sidebar-sort-keys",
                    || {
                        let keys = gio::Menu::new();
                        keys.append(Some(&i18n("Name")), Some("pl.sort::name"));
                        keys.append(Some(&i18n("Date")), Some("pl.sort::date"));
                        keys.append(Some(&i18n("Size")), Some("pl.sort::size"));
                        keys
                    },
                );
                big_gtk_kit::menu::append_shared_section(
                    &sort,
                    None,
                    "video-sidebar-sort-dir",
                    || {
                        let direction = gio::Menu::new();
                        direction.append(Some(&i18n("Reverse Order")), Some("pl.reverse"));
                        direction
                    },
                );
                let folder = gio::Menu::new();
                folder.append(Some(&i18n("Include Subfolders")), Some("pl.recursive"));
                folder.append_submenu(Some(&i18n("Sort by")), &sort);
                folder
            });
        }
        SidebarMode::Playlist => {
            big_gtk_kit::menu::append_shared_section(
                &menu,
                None,
                "video-playlist-playback",
                || {
                    let repeat = gio::Menu::new();
                    for (value, label) in LOOP_MODE_VALUES.iter().zip(loop_mode_labels()) {
                        let item = gio::MenuItem::new(Some(&label), None);
                        item.set_action_and_target_value(
                            Some("pl.loop"),
                            Some(&value.to_variant()),
                        );
                        repeat.append_item(&item);
                    }
                    let playback = gio::Menu::new();
                    playback.append(Some(&i18n("Shuffle")), Some("pl.shuffle"));
                    playback.append_submenu(Some(&i18n("Repeat")), &repeat);
                    playback
                },
            );
            big_gtk_kit::menu::append_shared_section(&menu, None, "video-playlist-file", || {
                let file = gio::Menu::new();
                file.append(Some(&i18n("Save Playlist…")), Some("pl.save"));
                file.append(Some(&i18n("Load Playlist…")), Some("pl.load"));
                file.append(Some(&i18n("Clear Playlist")), Some("pl.clear"));
                file
            });
        }
    }

    let options_menu_button =
        tooltip::icon_menu_button("view-more-symbolic", &i18n("Options"), &["flat"]);
    options_menu_button.set_popover(Some(&popover_menu(Some(menu.upcast_ref()))));
    // Repeat and shuffle can also change from Preferences or MPRIS; show the
    // stored state each time the menu opens instead of the one at build time.
    let settings = state.settings.clone();
    options_menu_button.connect_active_notify(move |button| {
        if !button.is_active() {
            return;
        }
        let set = |name: &str, value: glib::Variant| {
            if let Some(action) = group
                .lookup_action(name)
                .and_downcast::<gio::SimpleAction>()
            {
                action.set_state(&value);
            }
        };
        set("loop", settings.get_string(keys::LOOP_MODE).to_variant());
        set(
            "shuffle",
            settings.get_bool(keys::PLAYLIST_SHUFFLE).to_variant(),
        );
    });
    options_menu_button
}
