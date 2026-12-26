use super::engine::build_mpv_backend;
use super::input::SHELL_INPUT;
use super::mpris::build_mpris_service;
use super::playback::transport_labels;
use super::*;
use big_media_components::surface::{MediaNotice, create_media_root, plain_banner};
use big_media_widgets::input::button_content::{BigButtonContentSpec, build_button_content};
use big_media_widgets::layout::toolbar_pane::{
    BigToolbarHeader, BigToolbarHeaderSpec, BigToolbarPane, BigToolbarPaneSpec,
};
use big_media_widgets::theme::CssSlot;

const PLAYBACK_SHORTCUT_ACTIONS: &[&str] = &[
    "play-pause",
    "seek-forward",
    "seek-backward",
    "seek-forward-long",
    "seek-backward-long",
    "next-track",
    "prev-track",
    "toggle-repeat",
    "toggle-shuffle",
    "undo",
    "redo",
];

impl Component for AudioShell {
    type Init = ();
    type Input = AudioShellInput;
    type Output = ();
    type CommandOutput = ();
    // Root is the mountable content (a `gtk::Box`). The window chrome
    // (size/title/present) comes from the mount point: the standalone boot, a
    // `big-host` module, or a `PaneContent` mount.
    type Root = gtk::Box;
    type Widgets = ();

    fn init_root() -> Self::Root {
        create_media_root()
    }

    fn init(
        _init: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        // Window-scoped actions go in a "win" group inserted on the Root, so they
        // travel with the content into whatever window hosts it (instead of being
        // bound to a specific `ApplicationWindow`).
        let win_actions = gio::SimpleActionGroup::new();

        let settings = Settings::for_audio();
        // Restore the saved library grouping (default: Songs = presets[0], the
        // flat track list) so the tree matches the dropdown at boot.
        let initial_grouping = {
            let saved = settings.get_string(keys::LIBRARY_GROUPING);
            if saved.is_empty() {
                LibraryGrouping::songs()
            } else {
                LibraryGrouping::deserialize(&saved)
            }
        };
        let initial_noise = settings.noise_strength();
        let voice_active = std::rc::Rc::new(big_media_runtime::audio_effects::VoiceStrength::new(
            initial_noise > 0.0,
        ));
        let initial_volume = settings.audio_volume_percent();

        // Child Controllers: each panel's Output → an AudioShellInput variant.
        let library = LibraryPanel::builder()
            .launch(())
            .forward(sender.input_sender(), AudioShellInput::Library);
        let playlist_library_dialog = PlaylistLibraryDialog::builder().launch(()).forward(
            sender.input_sender(),
            AudioShellInput::PlaylistLibraryDialog,
        );
        // The sidebar sits beside the queue, or folds over it when both do not fit.
        let split_view = adw::OverlaySplitView::builder()
            .min_sidebar_width(360.0)
            .max_sidebar_width(400.0)
            .sidebar_width_fraction(0.33)
            .build();
        // Lyrics (start, hidden until toggled) over the queue's list (end),
        // both under the queue panel's title row.
        let lyrics_paned = gtk::Paned::builder()
            .orientation(gtk::Orientation::Vertical)
            .vexpand(true)
            .shrink_start_child(true)
            .shrink_end_child(false)
            .resize_start_child(true)
            .resize_end_child(true)
            .build();
        let playlist = PlaylistPanel::builder()
            .launch(PlaylistPanelInit {
                split_view: split_view.clone(),
                lyrics_paned: lyrics_paned.clone(),
            })
            .forward(sender.input_sender(), AudioShellInput::Playlist);
        let trim = TrimBar::builder()
            .launch(TrimBarInit {
                // The audio player has no Mark key.
                labels: big_player_ui::trim_bar::TrimBarLabels::new(
                    i18n("Mark cut point"),
                    i18n("Press Mark at the start and end of each cut"),
                ),
                css_class: "audio-trim-bar",
            })
            .forward(sender.input_sender(), AudioShellInput::Trim);
        let playback_bar = AudioPlaybackBar::builder()
            .launch(AudioPlaybackBarInit {
                spec: BigAudioTransportSpec::new(transport_labels()),
                max_volume: f64::from(settings.volume_max_percent()),
                initial_volume,
                initial_voice_pct: (initial_noise * 100.0).clamp(0.0, 100.0),
                trim_content: Some(trim.widget().clone().upcast()),
                voice_settings: big_media_runtime::audio_effects::nr_settings_panel(
                    &settings,
                    &voice_active,
                    {
                        let input = sender.input_sender().clone();
                        move || input.emit(AudioShellInput::NoiseSettingsChanged)
                    },
                )
                .upcast(),
            })
            .forward(sender.input_sender(), AudioShellInput::Playback);
        playback_bar.emit(AudioPlaybackBarInput::SetPaused(true));
        let files = FileBrowser::builder()
            .launch(FileBrowserConfig {
                is_media_file: big_media_components::media::files::is_audio_file,
                settings: crate::settings::Settings::for_audio(),
                // With no home folder at all the browser starts at the root.
                fallback_dir: super::sources::music_dir().unwrap_or_else(|| PathBuf::from("/")),
                add_current_label: i18n("Add Current Folder to Music Library"),
                add_selected_label: i18n("Add This Folder to Music Library"),
                filter_placeholder: i18n("Filter files…"),
            })
            .forward(sender.input_sender(), AudioShellInput::Files);
        let radio = RadioPanel::builder()
            .launch(())
            .forward(sender.input_sender(), AudioShellInput::Radio);
        let lyrics = LyricsPanel::builder()
            .launch(())
            .forward(sender.input_sender(), AudioShellInput::Lyrics);
        // Self-contained: no Output, fed only an Enqueue by the shell.
        let downloads = DownloadQueuePanel::builder().launch(()).detach();
        let podcast = PodcastPanel::builder()
            .launch(())
            .forward(sender.input_sender(), AudioShellInput::Podcast);

        lyrics_paned.set_start_child(Some(lyrics.widget()));
        lyrics.widget().set_visible(false);

        // LEFT sidebar pane (distinct `.sidebar-pane` color): Music | Files |
        // Radio | Podcasts in a view stack switched from its own header.
        let view_stack = gtk::Stack::new();
        view_stack
            .add_titled(library.widget(), Some("music"), &i18n("Music"))
            .set_icon_name("folder-music-symbolic");
        view_stack
            .add_titled(files.widget(), Some("files"), &i18n("Files"))
            .set_icon_name("folder-symbolic");
        view_stack
            .add_titled(radio.widget(), Some("radio"), &i18n("Radio"))
            .set_icon_name(big_player_ui::radio_panel::RADIO_ICON);
        view_stack
            .add_titled(podcast.widget(), Some("podcast"), &i18n("Podcasts"))
            .set_icon_name("microphone-sensitivity-high-symbolic");

        // Tab switches drive the podcast-mode stash/restore.
        let tab_sender = sender.input_sender().clone();
        view_stack.connect_visible_child_name_notify(move |stack| {
            if let Some(name) = stack.visible_child_name() {
                let _ = tab_sender.send(AudioShellInput::ViewTabChanged(name.to_string()));
            }
        });

        // Custom tab bar (4 toggle buttons, icon + full label). An `adw::ViewSwitcher` ellipsizes the labels
        // ("Músi…", "Arqui…") at the sidebar's width; the toggle row never does.
        let tab_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .homogeneous(true)
            .hexpand(true)
            .css_classes(["tab-bar"])
            .build();
        let tabs: [(&str, String, &str); 4] = [
            ("emblem-music-symbolic", i18n("Music"), "music"),
            ("folder-symbolic", i18n("Files"), "files"),
            (
                big_player_ui::radio_panel::RADIO_ICON,
                i18n("Radio"),
                "radio",
            ),
            (
                "microphone-sensitivity-high-symbolic",
                i18n("Podcasts"),
                "podcast",
            ),
        ];
        let mut tab_group: Option<gtk::ToggleButton> = None;
        for (icon, label, name) in tabs {
            let content = build_button_content(&BigButtonContentSpec::new(icon, &label));
            let tab_button = gtk::ToggleButton::builder()
                .child(&content)
                .css_classes(["tab-btn", "flat"])
                .build();
            tab_button.update_property(&[gtk::accessible::Property::Label(&label)]);
            if let Some(ref g) = tab_group {
                tab_button.set_group(Some(g));
            } else {
                tab_button.set_active(true);
                tab_group = Some(tab_button.clone());
            }
            // Weak: the tab button lives in the same pane as the stack; a
            // strong capture pinned the whole sidebar stack after close.
            let stack = view_stack.downgrade();
            let target = name.to_string();
            tab_button.connect_toggled(move |button| {
                if !button.is_active() {
                    return;
                }
                if let Some(stack) = stack.upgrade() {
                    stack.set_visible_child_name(&target);
                }
            });
            // A page shown from elsewhere (the welcome's Radio button) lights
            // its tab, so the tabs never name another page than the one shown.
            let button = tab_button.downgrade();
            view_stack.connect_visible_child_name_notify(move |stack| {
                if let Some(button) = button.upgrade()
                    && stack.visible_child_name().as_deref() == Some(name)
                {
                    button.set_active(true);
                }
            });
            tab_bar.append(&tab_button);
        }
        let sidebar_header = BigToolbarHeader::with_title_widget(
            BigToolbarHeaderSpec::new().show_end_title_buttons(false),
            &tab_bar,
        );
        let sidebar_pane = BigToolbarPane::new(BigToolbarPaneSpec::new().css_class("sidebar-pane"));
        sidebar_pane.add_top_bar(sidebar_header.root());
        sidebar_pane.set_content(&view_stack);

        // Now-playing card at the sidebar bottom (art + title/artist/album),
        // hidden until something plays.
        let np_art = gtk::Image::builder()
            .icon_name("audio-x-generic-symbolic")
            .pixel_size(48)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .css_classes(["playback-bar-art"])
            .build();
        np_art.update_property(&[gtk::accessible::Property::Label(&i18n("Album art"))]);
        let np_title = gtk::Label::builder()
            .label(i18n("Big Audio Player"))
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(30)
            .css_classes(["playback-title"])
            .build();
        let np_artist = gtk::Label::builder()
            .label(i18n("Select a song to start"))
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(30)
            .css_classes(["playback-artist"])
            .build();
        let np_album = gtk::Label::builder()
            .label("")
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(30)
            .visible(false)
            .css_classes(["playback-album"])
            .build();
        let np_text = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .spacing(1)
            .build();
        np_text.append(&np_title);
        np_text.append(&np_artist);
        np_text.append(&np_album);
        let np_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .margin_start(8)
            .margin_end(8)
            .margin_top(4)
            .margin_bottom(4)
            .visible(false)
            .build();
        np_box.append(&np_art);
        np_box.append(&np_text);
        sidebar_pane.add_bottom_bar(&np_box);

        // RIGHT content pane: the queue (always visible) with the lyrics split,
        // and the transport bar pinned at the bottom. No header here: the queue
        // panel's own AdwHeaderBar toolbar carries the title/actions + the right
        // window controls in one row, avoiding an empty bar.
        // The download revealer lives inside the content (just below the lyrics/
        // queue split, above the transport) rather than as a second bottom bar:
        // a collapsed `Revealer` bottom-bar still reserves ~3px, which left an
        // uncovered strip under the playback bar's album-art background. Inside
        // the content box it contributes 0 px when collapsed, so the transport
        // (the sole bottom bar) sits flush to the window edge.
        let content_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content_box.append(playlist.widget());
        content_box.append(downloads.widget());
        let queue_save_banner = plain_banner();
        content_box.append(&queue_save_banner);
        // Messages take a row above the transport instead of covering it.
        let notice = MediaNotice::new();
        content_box.append(notice.widget());
        let retry_input = sender.input_sender().clone();
        queue_save_banner.connect_button_clicked(move |_| {
            let _ = retry_input.send(AudioShellInput::RetryQueueSave);
        });
        let content_pane = BigToolbarPane::new(BigToolbarPaneSpec::new());
        content_pane.set_content(&content_box);
        // Connected on first use (the TV dialog), never merely by starting.
        let tv = big_media_runtime::cast::tv::TvLink::new();
        tv.subscribe({
            let input = sender.input_sender().clone();
            move || {
                let _ = input.send(AudioShellInput::TvChanged);
            }
        });
        let tv_card = big_media_runtime::cast::tv::TvCard::new(
            "tv-strip",
            true,
            true,
            Some(big_media_runtime::cast::tv::PlaysHere::Track),
            {
                let input = sender.input_sender().clone();
                move |action| {
                    let _ = input.send(AudioShellInput::Tv(action));
                }
            },
        );
        content_pane.add_bottom_bar(&tv_card.root);
        content_pane.add_bottom_bar(playback_bar.widget());

        split_view.set_sidebar(Some(sidebar_pane.root()));
        split_view.set_content(Some(content_pane.root()));
        // 640 px fits the queue and the transport bar with the sidebar folded;
        // 900 sp leaves both panes their minimum side by side.
        let responsive = adw::BreakpointBin::builder()
            .width_request(640)
            .height_request(400)
            .hexpand(true)
            .vexpand(true)
            .child(&split_view)
            .build();
        let fold_sidebar = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            900.0,
            adw::LengthUnit::Sp,
        ));
        fold_sidebar.add_setter(&split_view, "collapsed", Some(&true.to_value()));
        big_gtk_kit::breakpoint::add(&responsive, fold_sidebar);
        root.append(&responsive);

        root.connect_realize(|root| {
            if let Some(window) = root.root().and_downcast::<gtk::Window>() {
                window.add_css_class(crate::audio::ui::theming::PLAYER_WINDOW_CLASS);
            }
        });
        // App stylesheet (lyrics/radio/queue CSS classes).
        let provider = big_gtk_kit::css::provider();
        provider.load_from_resource(&format!(
            "{}/style.css",
            crate::config::audio::RESOURCE_PREFIX
        ));
        big_gtk_kit::css::add_provider_for_widget_lifetime(
            &root,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        // Icons the resources ship (the radio's); once per display.
        let icons = gtk::IconTheme::for_display(&root.display());
        let icon_path = format!("{}/icons", crate::config::audio::RESOURCE_PREFIX);
        if !icons.resource_path().iter().any(|path| *path == icon_path) {
            icons.add_resource_path(&icon_path);
        }

        for action in PLAYBACK_SHORTCUT_ACTIONS {
            let input = sender.input_sender().clone();
            big_media_app::desktop::install_action(&win_actions, action, move || {
                if let Some(message) = super::keyboard::shortcut_message(action) {
                    let _ = input.send(message);
                }
            });
        }

        // Every shortcut of the catalog, bare or modified (see keyboard.rs).
        super::keyboard::wire_keyboard_shortcuts(
            &root,
            &settings,
            &sender,
            &split_view,
            &view_stack,
        );

        // Appearance: apply the saved palette + high-contrast now; Preferences
        // re-applies them live through the same two slots, which leave the
        // display with this content.
        let theme_slot = CssSlot::new(&root, gtk::STYLE_PROVIDER_PRIORITY_USER + 1);
        let high_contrast_slot = CssSlot::new(&root, gtk::STYLE_PROVIDER_PRIORITY_USER + 1);
        crate::audio::ui::theming::apply_appearance(&settings, &theme_slot, &high_contrast_slot);

        {
            let root_weak = root.downgrade();
            let s = settings.clone();
            big_media_app::desktop::install_action(&win_actions, "show-shortcuts", move || {
                let Some(win) = root_weak
                    .upgrade()
                    .and_then(|content| content.root())
                    .and_downcast::<gtk::Window>()
                else {
                    return;
                };
                big_media_runtime::shortcut_capture::present_shortcuts_dialog(
                    &win,
                    &s,
                    crate::audio::keybindings::SHORTCUTS,
                    crate::audio::keybindings::CATEGORIES,
                    crate::audio::keybindings::category_description,
                    {
                        let window = win.downgrade();
                        move || {
                            if let Some(app) =
                                window.upgrade().and_then(|window| window.application())
                            {
                                crate::audio::app::install_audio_accels(&app);
                            }
                        }
                    },
                );
            });
        }

        // Main-menu window actions that only ask the shell (the hamburger menu's
        // GMenu references these). Cutting and converting happen in the audio
        // converter GUI: both are greyed out when it is not installed.
        let converter = converter_handoff::is_installed(converter_handoff::AUDIO_CONVERTER);
        let shell_actions: [(&str, fn() -> AudioShellInput, bool); 8] = [
            ("add-folder", || AudioShellInput::ShowManageFolders, true),
            ("show-equalizer", || AudioShellInput::ShowEqualizer, true),
            (
                "show-preferences",
                || AudioShellInput::ShowPreferences,
                true,
            ),
            ("show-cast", || AudioShellInput::ShowCast, true),
            ("sleep-timer", || AudioShellInput::ShowSleepTimer, true),
            (
                "show-manage-playlists",
                || AudioShellInput::ShowManagePlaylists,
                true,
            ),
            ("trim-export", || AudioShellInput::ShowTrimExport, converter),
            ("convert", || AudioShellInput::ConvertTrack, converter),
        ];
        for (name, message, enabled) in shell_actions {
            let input = sender.input_sender().clone();
            big_media_app::desktop::install_action(&win_actions, name, move || {
                let _ = input.send(message());
            })
            .set_enabled(enabled);
        }

        // The database opens off the GTK thread with the queue restore; mpv is
        // built once here and its event loop forwards PlayerEvents.
        let (queue_persistence, queue_updates) = queue_persistence::QueuePersistence::new();
        let close_store = queue_persistence.clone();
        crate::settings::saving::bind_write_drain_with_unsaved(&root, move || {
            close_store.unsaved()
        });
        queue_persistence.bind_failure_banner(&queue_save_banner, queue_updates);
        queue_persistence.load(&sender);
        let (mpv, engine_failure) = match build_mpv_backend(&sender, &settings) {
            Ok(mpv) => (Some(mpv), None),
            Err(message) => {
                big_media_runtime::app::show_start_problem(&notice, &message);
                (None, Some(message))
            }
        };
        if let Some(problem) = crate::settings::saving::refused_settings_message(&settings) {
            big_media_runtime::app::show_start_problem(&notice, &problem);
        }
        if crate::audio::reset::incomplete() {
            big_media_runtime::app::show_start_problem(
                &notice,
                &i18n(
                    "Some of what you chose to reset could not be deleted. The player's log names each item that stayed.",
                ),
            );
        }
        // Standalone shutdown can precede model destruction; save while mpv is alive.
        let shutdown_handler = gio::Application::default().and_then(|app| {
            let weak = Arc::downgrade(mpv.as_ref()?);
            let handler = app.connect_shutdown(move |_| {
                if let Some(mpv) = weak.upgrade() {
                    mpv.save_resume_position();
                }
            });
            Some((app.downgrade(), handler))
        });
        save_volume_on_close(&root, mpv.as_ref(), &settings);
        let recording_path = Rc::default();
        super::sources::finish_recording_on_close(&root, mpv.as_ref(), &recording_path);
        let mpris_state = Arc::new(SharedMprisState::default());
        let mpris = build_mpris_service(&sender, &mpris_state, &settings);
        let tray = super::tray::build_tray(&sender, settings.get_bool(keys::TRAY_ICON), false);

        // Files opened from the desktop, the command line or a host reach this
        // shell while its content is realized.
        let shell_input = big_media_runtime::app::ShellInputSlot::bind(
            &SHELL_INPUT,
            &root,
            sender.input_sender().clone(),
        );

        // Sync the grouping dropdown to the restored preset (no re-emit); the
        // tree is built once the database opens.
        library.emit(LibraryPanelInput::SetGrouping(initial_grouping.clone()));
        playlist.emit(PlaylistPanelInput::ApplyColumnLayout(
            settings.get_string(keys::PLAYLIST_COLUMN_WIDTHS),
        ));

        // Publish the "win" action group on the content Root so `win.*` actions
        // (the hamburger menu + accels) resolve through the widget hierarchy in
        // whatever window mounts this content.
        root.insert_action_group("win", Some(&win_actions));

        let mut queue = PlayQueue::new();
        queue.set_repeat(match settings.get_string(keys::LOOP_MODE).as_str() {
            "file" => RepeatMode::One,
            "playlist" => RepeatMode::All,
            _ => RepeatMode::None,
        });
        queue.set_shuffle(settings.get_bool(keys::PLAYLIST_SHUFFLE));
        playback_bar.emit(AudioPlaybackBarInput::SetRepeat(queue.repeat()));
        playback_bar.emit(AudioPlaybackBarInput::SetShuffleActive(queue.shuffle()));

        ComponentParts {
            model: Self {
                library,
                playlist_library_dialog,
                playlist,
                playback_bar,
                tv_session: big_media_runtime::cast::tv::TvSession::new(
                    tv.clone(),
                    settings.clone(),
                    true,
                ),
                tv,
                tv_card,
                trim,
                _files: files,
                radio,
                lyrics,
                lyrics_paned,
                lyrics_visible: false,
                downloads,
                podcast,
                notice,
                podcast_mode: false,
                podcast_feed_request: 0,
                saved_music_queue: None,
                saved_podcast_queue: None,
                beside_queue: None,
                queue,
                queue_persistence,
                queue_moves: 0,
                queue_ready: false,
                pending_opens: std::collections::VecDeque::new(),
                open_generation: 0,
                music_history: QueueHistory::default(),
                podcast_history: QueueHistory::default(),
                now_playing_gen: 0,
                voice_active,
                np_box,
                np_art,
                np_title,
                np_artist,
                np_album,
                radio_station_name: String::new(),
                radio_song: String::new(),
                radio_station_icon: None,
                chosen_speed: 1.0,
                bar_status: std::cell::RefCell::default(),
                recording_path,
                recording_generation: 0,
                radio_retry: super::sources::RadioRetry::default(),
                mpris,
                mpris_state,
                tray,
                duration_secs: 0.0,
                play_count: engine::PlayCount::default(),
                trim_active: false,
                trim_ranges: Vec::new(),
                trim_play_selection: false,
                mpv,
                engine_failure,
                shutdown_handler,
                _shell_input: shell_input,
                db: None,
                db_read: None,
                settings,
                volume_save: big_gtk_kit::timer::OnceTimer::new(),
                sleep_timer: big_media_runtime::sleep_timer::SleepTimer::default(),
                library_grouping: initial_grouping,
                library_filter: String::new(),
                library_age: 0,
                library_generation: LibraryGeneration::default(),
                view_stack,
                music_folder_read: false,
                scan_slot: library_scan_engine::ScanSlot::default(),
                folders_waiting: Vec::new(),
                library_queries: library_generation::LatestMailbox::default(),
                current_file: String::new(),
                last_blur_art: None,
                theme_slot,
                high_contrast_slot,
                is_playing: false,
                transport_paused: std::cell::Cell::new(true),
                is_stream: false,
                skip_mixes: false,
                failed_loads: 0,
                current_playlist_name: String::new(),
            },
            widgets: (),
        }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        let position_moved = matches!(
            message,
            AudioShellInput::Player(PlayerEvent::PositionChanged(_))
        );
        self.handle_shell_input(message, sender);
        if position_moved {
            // The desktop shows the TV's while it has the transport.
            if self.tv.attached().is_none() {
                self.mpris_state.move_snapshot();
            }
            return;
        }
        self.publish_mpris_snapshot();
        // Nothing to play or pause: the bar would offer controls that do
        // nothing, unless it drives a TV or carries a status line.
        self.playback_bar.widget().set_visible(
            !self.queue.is_empty()
                || !self.current_file.is_empty()
                || self.tv.attached().is_some()
                || !self.bar_status.borrow().is_empty(),
        );
    }
}

/// Save the volume when the window closes, before the close checks for unsaved
/// settings, so a change still inside
/// [`big_media_runtime::settings::VOLUME_SAVE_DELAY`] is kept. Connected
/// on the content's first realize, which precedes the map that binds that check.
fn save_volume_on_close(root: &gtk::Box, mpv: Option<&Arc<MpvBackend>>, settings: &Settings) {
    let Some(mpv) = mpv.map(Arc::downgrade) else {
        return;
    };
    let settings = settings.clone();
    big_media_runtime::app::on_first_window(root, move |window| {
        window.connect_close_request(move |_| {
            if let Some(mpv) = mpv.upgrade() {
                settings.put_audio_volume_percent(mpv.get_volume());
            }
            glib::Propagation::Proceed
        });
    });
}

#[cfg(test)]
mod lifetime_tests {
    use super::*;

    #[test]
    #[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
    fn closing_audio_releases_the_sleep_timer() {
        assert_isolated_home();
        // A host keeps numbers in C for libmpv; the session's LC_NUMERIC may not be.
        gtk::disable_setlocale();
        gtk::init().unwrap();
        adw::init().unwrap();
        let app = adw::Application::builder()
            .application_id("br.com.biglinux.AudioLifetimeTest")
            .build();
        app.register(gio::Cancellable::NONE).unwrap();
        let _relm = relm4::RelmApp::<()>::from_app(app);
        let player = crate::open_in_application();
        player.controller.emit(AudioShellInput::SleepTimerStart {
            minutes: 60,
            action: "pause".into(),
        });
        let context = glib::MainContext::default();
        while context.pending() {
            context.iteration(false);
        }
        {
            let mut state = player.controller.state().get_mut();
            state.model.is_stream = true;
            state.model.current_file = "https://example.invalid/radio".into();
        }
        let generation = player.controller.model().recording_generation;
        player
            .controller
            .emit(AudioShellInput::Radio(RadioPanelOutput::StopRecording));
        player
            .controller
            .emit(AudioShellInput::RadioRecordingPrepared {
                generation,
                source: "https://example.invalid/radio".into(),
                path: PathBuf::from("cancelled-recording.mp3"),
                result: Ok(()),
            });
        while context.pending() {
            context.iteration(false);
        }
        assert!(
            player.controller.model().recording_path.borrow().is_none(),
            "directory preparation restarted a cancelled recording"
        );
        let source = context
            .find_source_by_id(
                player
                    .controller
                    .model()
                    .sleep_timer
                    .source()
                    .expect("timer armed"),
            )
            .unwrap();
        let backend = player
            .controller
            .model()
            .mpv
            .clone()
            .expect("audio backend");
        player.window.destroy();
        drop(player);
        for _ in 0..100 {
            while context.pending() {
                context.iteration(false);
            }
            if source.is_destroyed() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(
            source.is_destroyed(),
            "closed audio component kept its countdown source"
        );
        assert!(
            SHELL_INPUT.with(|slot| slot.sender().is_none()),
            "closed audio component still receives opened files"
        );
        assert_eq!(
            Arc::weak_count(&backend),
            0,
            "application retained backend shutdown handler"
        );
    }
}
