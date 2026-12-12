//! Queue-panel chrome: toolbar + empty states.
//!
//! Pure-ish view builders for the `PlaylistPanel`. Each emits an `Output` intent
//! (save-as, clear, open-files). The list's columns live in `track_list`.

use adw::prelude::*;
use big_gtk_kit::file_dialog::{self, FileRequest};
use big_media_widgets::input::button_content::{BigButtonContentSpec, build_button};
use big_media_widgets::layout::{
    name_prompt::{prompt_name, trimmed_name},
    toolbar_pane::{BigToolbarHeader, BigToolbarHeaderSpec},
};
use gtk::gio;
use relm4::ComponentSender;

use crate::i18n::{i18n, ni18n};

use super::playlist_library_dialog::save_queue_prompt_spec;
use super::playlist_panel::{FoundMusic, PlaylistPanel, PlaylistPanelOutput};
use big_player_ui::radio_panel::RADIO_ICON;

fn should_emit_open_audio_paths(file_paths: &[String]) -> bool {
    !file_paths.is_empty()
}

/// Queue toolbar: a left-aligned header label (playlist name when empty,
/// "N tracks · duration" when full) plus save-as / remove-duplicates / clear.
/// Each button emits an intent (save-as opens an entry dialog first). Saved-
/// playlist load, smart playlists, and import/export belong to the library
/// panel, not the queue. Returns the bar, its header label and the queue's
/// actions (the panel refreshes the stats and the actions on every queue
/// change).
pub(super) fn build_toolbar(
    sender: &ComponentSender<PlaylistPanel>,
    split_view: &adw::OverlaySplitView,
) -> (adw::HeaderBar, gtk::Label, gio::SimpleActionGroup) {
    // An AdwHeaderBar so the queue info shares the window's title row with the
    // controls. The sidebar header owns the left window buttons; this one owns
    // the right. Only the hamburger is exposed; every queue/settings action
    // lives in its menu.
    // Centered title widget: the queue name when empty, "N tracks · duration"
    // when full (the panel refreshes it on every queue change).
    let header_label = gtk::Label::builder()
        .label(i18n("Playlist"))
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    header_label.add_css_class("heading");
    let bar = BigToolbarHeader::with_title_widget(
        BigToolbarHeaderSpec::new()
            .show_start_title_buttons(false)
            .css_class("playlist-toolbar"),
        &header_label,
    );

    // A native menu: grouped, with each action's shortcut beside it.
    let menu_button =
        big_gtk_kit::tooltip::icon_menu_button("open-menu-symbolic", &i18n("Main Menu"), &["flat"]);
    menu_button.set_popover(Some(
        &big_relm4_components::layout::hamburger_menu::popover_menu(Some(main_menu().upcast_ref())),
    ));
    menu_button.set_primary(true);
    let queue_actions = install_queue_menu_actions(&menu_button, sender);
    bar.pack_end(&menu_button);

    // While the sidebar is folded, this bar is the window's only title row.
    let sidebar_button = big_gtk_kit::tooltip::icon_toggle_button(
        "sidebar-show-symbolic",
        &i18n("Show Sidebar"),
        false,
        &["flat"],
    );
    split_view
        .bind_property("show-sidebar", &sidebar_button, "active")
        .bidirectional()
        .sync_create()
        .build();
    split_view
        .bind_property("collapsed", &sidebar_button, "visible")
        .sync_create()
        .build();
    split_view
        .bind_property("collapsed", bar.root(), "show-start-title-buttons")
        .sync_create()
        .build();
    bar.pack_start(&sidebar_button);

    (bar.into_root(), header_label, queue_actions)
}

/// The queue first, then the library, sound and tools, other screens and
/// the application. Each group is a shared section: GTK keeps every section
/// a menu shows.
fn main_menu() -> gio::Menu {
    let menu = gio::Menu::new();
    let groups: [(&'static str, Vec<(String, &str)>); 5] = [
        (
            "audio-menu-queue",
            vec![
                (i18n("Save Queue as Playlist"), "queue.save-as-playlist"),
                (i18n("Remove Duplicates"), "queue.remove-duplicates"),
                (i18n("Clear Queue"), "queue.clear"),
            ],
        ),
        (
            "audio-menu-library",
            vec![
                (i18n("Manage Playlists"), "win.show-manage-playlists"),
                (i18n("Music Folders"), "win.add-folder"),
            ],
        ),
        (
            "audio-menu-tools",
            vec![
                (i18n("Equalizer"), "win.show-equalizer"),
                (i18n("Sleep Timer"), "win.sleep-timer"),
                (i18n("Trim & Export"), "win.trim-export"),
                (i18n("Convert…"), "win.convert"),
            ],
        ),
        (
            "audio-menu-devices",
            vec![(i18n("Listen on a TV"), "win.show-cast")],
        ),
        (
            "audio-menu-app",
            vec![
                (i18n("Preferences"), "win.show-preferences"),
                (i18n("Keyboard Shortcuts"), "win.show-shortcuts"),
                (i18n("About"), "app.about"),
            ],
        ),
    ];
    for (key, items) in groups {
        big_gtk_kit::menu::append_shared_section(&menu, None, key, || {
            let section = gio::Menu::new();
            for (label, action) in items {
                section.append(Some(&label), Some(action));
            }
            section
        });
    }
    menu
}

fn install_queue_menu_actions(
    menu_button: &gtk::MenuButton,
    sender: &ComponentSender<PlaylistPanel>,
) -> gio::SimpleActionGroup {
    let actions = gio::SimpleActionGroup::new();

    {
        let out = sender.clone();
        let menu_button = menu_button.downgrade();
        big_media_app::desktop::install_action(&actions, "save-as-playlist", move || {
            let parent = menu_button
                .upgrade()
                .and_then(|button| button.root())
                .and_downcast::<gtk::Window>();
            prompt_queue_playlist_name(parent.as_ref(), &out);
        });
    }
    {
        let out = sender.clone();
        big_media_app::desktop::install_action(&actions, "remove-duplicates", move || {
            let _ = out.output(PlaylistPanelOutput::RemoveDuplicates);
        });
    }
    {
        let out = sender.clone();
        big_media_app::desktop::install_action(&actions, "clear", move || {
            let _ = out.output(PlaylistPanelOutput::ClearQueue {
                confirmed: true,
                with_undo: true,
            });
        });
    }

    menu_button.insert_action_group("queue", Some(&actions));
    actions
}

fn prompt_queue_playlist_name(
    parent: Option<&gtk::Window>,
    sender: &ComponentSender<PlaylistPanel>,
) {
    let spec = save_queue_prompt_spec();
    let out = sender.clone();
    prompt_name(
        parent.map(AsRef::as_ref),
        &spec,
        trimmed_name,
        move |name| {
            let _ = out.output(PlaylistPanelOutput::SaveQueueAsPlaylist { name });
            true
        },
    );
}

/// Empty-queue placeholder: where podcast episodes come from, a drop hint when
/// the library already has tracks, otherwise the first-run welcome page.
pub(super) fn build_empty_state(
    podcasts: bool,
    library_has_items: bool,
    found_music: Option<&FoundMusic>,
    split_view: Option<&adw::OverlaySplitView>,
    sender: &ComponentSender<PlaylistPanel>,
) -> gtk::Widget {
    if podcasts {
        build_podcast_hint().upcast()
    } else if library_has_items {
        build_choose_song(sender).upcast()
    } else {
        build_welcome(found_music, split_view, sender).upcast()
    }
}

/// Podcast queue empty: episodes come from choosing a podcast.
fn build_podcast_hint() -> adw::StatusPage {
    adw::StatusPage::builder()
        .icon_name("microphone-sensitivity-high-symbolic")
        .title(i18n("No Episodes Queued"))
        .description(i18n("Choose a podcast on the left to queue its episodes."))
        .vexpand(true)
        .build()
}

/// Library filled but queue empty: pick one song beside, or play them all.
fn build_choose_song(sender: &ComponentSender<PlaylistPanel>) -> adw::StatusPage {
    let play_all = gtk::Button::builder()
        .label(i18n("Play All"))
        .halign(gtk::Align::Center)
        .css_classes(["pill", "suggested-action"])
        .build();
    let out = sender.clone();
    play_all.connect_clicked(move |_| {
        let _ = out.output(PlaylistPanelOutput::PlayAll);
    });
    let drag_hint = gtk::Label::builder()
        .label(i18n("Or drag music into this window."))
        .css_classes(["caption", "dimmed"])
        .build();
    let child = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .build();
    child.append(&play_all);
    child.append(&drag_hint);
    adw::StatusPage::builder()
        .icon_name("folder-music-symbolic")
        .title(i18n("Choose a Song from the Library"))
        .child(&child)
        .vexpand(true)
        .build()
}

/// The card over the list while a radio station holds the player.
pub(super) struct RadioCard {
    pub(super) root: gtk::Box,
    pub(super) station: gtk::Label,
    /// Hidden while the list is empty: there is nothing to play.
    pub(super) play_list: gtk::Button,
}

/// Says the radio, not the list, is playing, and offers to play the list.
pub(super) fn build_radio_card(sender: &ComponentSender<PlaylistPanel>) -> RadioCard {
    let root = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Start)
        .spacing(6)
        .margin_top(48)
        .margin_start(24)
        .margin_end(24)
        .visible(false)
        .accessible_role(gtk::AccessibleRole::Group)
        .css_classes(["card", "radio-now-playing"])
        .build();
    let icon = gtk::Image::builder()
        .icon_name(RADIO_ICON)
        .pixel_size(48)
        .margin_bottom(6)
        .build();
    root.append(&icon);
    let listening = gtk::Label::new(Some(&i18n("Listening to the radio")));
    listening.add_css_class("caption-heading");
    listening.add_css_class("dim-label");
    root.append(&listening);
    let station = gtk::Label::builder()
        .wrap(true)
        .justify(gtk::Justification::Center)
        .max_width_chars(32)
        .build();
    station.add_css_class("title-2");
    root.append(&station);
    let note = gtk::Label::new(Some(&i18n("The list is not playing.")));
    note.add_css_class("dim-label");
    root.append(&note);
    let play_list = build_button(
        &BigButtonContentSpec::new("media-playback-start-symbolic", i18n("Play the List"))
            .css_classes(["suggested-action", "pill"]),
    );
    play_list.set_halign(gtk::Align::Center);
    play_list.set_margin_top(12);
    {
        let out = sender.clone();
        play_list.connect_clicked(move |_| {
            let _ = out.output(PlaylistPanelOutput::PlayQueue);
        });
    }
    root.append(&play_list);
    big_gtk_kit::accessible::relate(
        &root,
        gtk::AccessibleRelation::LabelledBy,
        &[listening.upcast_ref(), station.upcast_ref()],
    );
    RadioCard {
        root,
        station,
        play_list,
    }
}

/// First run (empty library and empty queue): the music folder found on this
/// computer, or a question for it, and the other ways to start listening.
fn build_welcome(
    found: Option<&FoundMusic>,
    split_view: Option<&adw::OverlaySplitView>,
    sender: &ComponentSender<PlaylistPanel>,
) -> adw::StatusPage {
    let (title, description, choose_label) = match found {
        Some(found) => {
            let folder = found.folder.file_name().map_or_else(
                || found.folder.to_string_lossy().into_owned(),
                |name| name.to_string_lossy().into_owned(),
            );
            (
                ni18n(
                    "We Found {count} Song",
                    "We Found {count} Songs",
                    found.songs,
                )
                .replace("{count}", &found.songs.to_string()),
                i18n(
                    "In your {folder} folder. Use it so your music always shows up here, \
                     or open a few files to listen now.",
                )
                .replace("{folder}", &folder),
                i18n("Use the {folder} Folder").replace("{folder}", &folder),
            )
        }
        None => (
            i18n("Where Is Your Music?"),
            i18n(
                "Choose the folder where you keep your music so it always shows up here, \
                 or open a few files to listen now.",
            ),
            i18n("Choose Folder…"),
        ),
    };

    let choose = gtk::Button::builder()
        .label(&choose_label)
        .css_classes(["pill", "suggested-action"])
        .build();
    {
        let out = sender.clone();
        let folder = found.map(|found| found.folder.clone());
        choose.connect_clicked(move |button| {
            if let Some(folder) = &folder {
                let _ = out.output(PlaylistPanelOutput::AddMusicFolder(folder.clone()));
                return;
            }
            let parent = button.root().and_downcast::<gtk::Window>();
            let out = out.clone();
            file_dialog::present(
                parent.as_ref(),
                FileRequest::select_folder().titled(i18n("Select Music Folder")),
                move |answer| {
                    if let Some(path) = file_dialog::local_path(answer) {
                        let _ = out.output(PlaylistPanelOutput::AddMusicFolder(path));
                    }
                },
            );
        });
    }

    let open_files = gtk::Button::builder()
        .label(i18n("Open Files…"))
        .css_classes(["pill"])
        .build();
    {
        let out = sender.clone();
        open_files.connect_clicked(move |button| {
            let parent = button.root().and_downcast::<gtk::Window>();
            let out = out.clone();
            file_dialog::present_multiple(
                parent.as_ref(),
                FileRequest::open_files()
                    .titled(i18n("Open Audio Files"))
                    .offering_suffixes(
                        i18n("Audio Files"),
                        big_media_components::media::files::AUDIO_EXTENSIONS,
                    ),
                move |answer| {
                    let paths: Vec<String> = file_dialog::local_paths(answer)
                        .into_iter()
                        .map(|path| big_media_engines::url::path_text(&path).into_owned())
                        .collect();
                    if should_emit_open_audio_paths(&paths) {
                        let _ = out.output(PlaylistPanelOutput::OpenFiles(paths));
                    }
                },
            );
        });
    }

    let actions = gtk::Box::builder()
        .spacing(12)
        .halign(gtk::Align::Center)
        .build();
    actions.append(&choose);
    actions.append(&open_files);

    let drag_hint = gtk::Label::builder()
        .label(i18n("Or drag music into this window."))
        .css_classes(["caption", "dimmed"])
        .build();

    let listen_now = gtk::Box::builder()
        .spacing(8)
        .homogeneous(true)
        .halign(gtk::Align::Center)
        .margin_top(12)
        .build();
    for (icon, label, tab) in [
        (RADIO_ICON, i18n("Listen to Radio"), "radio"),
        (
            "microphone-sensitivity-high-symbolic",
            i18n("Podcasts"),
            "podcast",
        ),
    ] {
        let button = build_button(&BigButtonContentSpec::new(icon, &label));
        let out = sender.clone();
        let split_view = split_view.map(glib::prelude::ObjectExt::downgrade);
        button.connect_clicked(move |_| {
            // Shown only while the sidebar is hidden: the page opens in it.
            if let Some(split_view) = split_view.as_ref().and_then(glib::WeakRef::upgrade) {
                split_view.set_show_sidebar(true);
            }
            let _ = out.output(PlaylistPanelOutput::ShowTab(tab));
        });
        listen_now.append(&button);
    }
    // The sidebar's own tabs offer them while it shows.
    if let Some(split_view) = split_view {
        split_view
            .bind_property("show-sidebar", &listen_now, "visible")
            .invert_boolean()
            .sync_create()
            .build();
    }

    let child = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .build();
    child.append(&actions);
    child.append(&drag_hint);
    child.append(&listen_now);

    adw::StatusPage::builder()
        .icon_name(crate::config::audio::ICON_NAME)
        .title(title)
        .description(description)
        .child(&child)
        .vexpand(true)
        .build()
}

#[cfg(test)]
#[cfg(not(miri))]
mod tests {
    use super::*;

    #[test]
    fn main_menu_entries_use_actions() {
        let actions = big_relm4_components::layout::hamburger_menu::menu_action_names(&main_menu());

        for action in [
            "win.show-manage-playlists",
            "queue.save-as-playlist",
            "win.add-folder",
            "queue.remove-duplicates",
            "queue.clear",
            "win.show-equalizer",
            "win.show-preferences",
            "win.trim-export",
            "win.convert",
            "win.sleep-timer",
            "win.show-shortcuts",
            "app.about",
        ] {
            assert!(
                actions.iter().any(|actual| actual == action),
                "missing menu action {action}; actions={actions:?}"
            );
        }

        assert!(
            actions.iter().any(|actual| actual == "win.show-cast"),
            "missing TV menu action; actions={actions:?}"
        );
    }

    #[test]
    fn empty_picker_emits_nothing() {
        assert!(!should_emit_open_audio_paths(&[]));
        assert!(should_emit_open_audio_paths(&[
            "/music/song.flac".to_string()
        ]));
    }
}
