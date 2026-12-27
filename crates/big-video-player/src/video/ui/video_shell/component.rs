use super::actions::{
    build_welcome_screen, install_window_actions, keep_above_support, toggle_keep_above,
};
use super::input::SHELL_INPUT;
use super::input_gestures::{
    wire_osd_autohide, wire_osd_focus_out, wire_osd_in_use, wire_video_input,
};
use super::render::{
    FastRenderContextSlot, VideoRealizeOptions, VideoStart, wire_close, wire_realize,
};
use super::*;
use crate::video::ui::appearance::{Appearance, OSD_BUTTON};
use crate::video::ui::video_controls_bar::named_buttons::ButtonFace;
use big_gtk_kit::immersion::BIG_MEDIA_CHROME_IDLE_CSS_CLASS;
use big_gtk_kit::tooltip;
use big_media_components::surface::{
    BigMediaChrome, BigMediaChromePlacement, BigMediaOverlayStack, MediaNotice, create_media_root,
    toggle_surface_fullscreened,
};
#[cfg(test)]
#[cfg(not(miri))]
use big_media_widgets::layout::action_popover::build_flat_menu_model;
use big_media_widgets::layout::action_popover::{
    BigHamburgerMenuSpec, build_flat_action_popover_button,
};
use big_media_widgets::theme::CssSlot;
use big_relm4_components::layout::hamburger_menu::BigMenuActionItem;

impl Component for VideoShell {
    type Init = ();
    type Input = VideoShellInput;
    type Output = ();
    type CommandOutput = ();
    // Root is the mountable CONTENT (notice + split view), not a window: the window
    // chrome + window-scoped setup are supplied / resolved by the mount point
    // (standalone boot, host module, or pane).
    type Root = gtk::Box;
    type Widgets = ();

    fn init_root() -> Self::Root {
        create_media_root()
    }

    fn init(
        (): Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        crate::settings::bind_write_drain(&root);
        let settings = Settings::for_video();

        // App stylesheet, plus a scoped CSS class for black bg + rounded corners.
        let provider = big_gtk_kit::css::provider();
        provider.load_from_resource(&format!(
            "{}/style.css",
            crate::config::video::RESOURCE_PREFIX
        ));
        big_gtk_kit::css::add_provider_for_widget_lifetime(
            &root,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        root.add_css_class("big-video-player");

        // Shared mpv handle: created here so the controls-bar popovers can read
        // it at call time, and so the realize handler can fill it.
        let mpv: Rc<RefCell<Option<Arc<MpvBackend>>>> = Rc::new(RefCell::new(None));
        let video_transform = media_adjust::VideoTransformState::default();

        // Edit mode, built first so its bar can ride in the controls bar.
        let edit_act: Rc<dyn Fn(super::edit::EditAction)> = {
            let input = sender.input_sender().clone();
            Rc::new(move |action| {
                let _ = input.send(VideoShellInput::Edit(action));
            })
        };
        let mut edit = super::edit::EditMode::new(Rc::clone(&edit_act), super::panel::PAGE_WIDTH);

        let cut_act: Rc<dyn Fn(super::cutting::CutAction)> = {
            let input = sender.input_sender().clone();
            Rc::new(move |action| {
                let _ = input.send(VideoShellInput::Cut(action));
            })
        };
        let mut cut = super::cutting::CutMode::new(cut_act);

        // OSD controls bar (app-local).
        // Connected on first use (the TV page), never merely by starting.
        let tv = big_media_runtime::cast::tv::TvLink::new();
        tv.subscribe(|| super::send_to_shell(VideoShellInput::TvChanged));
        let controls = VideoControlsBar::builder()
            .launch(VideoControlsBarInit {
                settings: settings.clone(),
                mpv: mpv.clone(),
                tv: tv.clone(),
                edit_content: edit.bar_widget(),
                cut_content: cut.tray_widget(),
            })
            .forward(sender.input_sender(), VideoShellInput::Controls);

        // Folder-browser playlist sidebar (folder scan = the playlist).
        let playlist = VideoBrowserSidebar::builder()
            .launch(settings.clone())
            .forward(sender.input_sender(), VideoShellInput::Playlist);

        // IPTV browser (video-local). Held detached as a dialog child; play
        // intents route back to the shell → mpv.
        let iptv = VideoIptvBrowser::builder()
            .launch(())
            .forward(sender.input_sender(), VideoShellInput::Iptv);

        // Video surface: a black bg box is the overlay's main child; the GLArea
        // is an overlay child (the offload path hides it and stacks a
        // GraphicsOffload widget). The transport rides as a bottom overlay.
        let video_bg = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .hexpand(true)
            .vexpand(true)
            .build();
        video_bg.add_css_class("background");

        let gl_area = gtk::GLArea::new();

        let media_stack = BigMediaOverlayStack::new(&video_bg);
        let main_overlay = media_stack.overlay().clone();
        media_stack.add_primary_media_surface(&gl_area);

        // Software (no-GL) video surface: hidden until the GL render context
        // fails to come up (headless software compositor, GL-less VM). The SW
        // render path paints mpv frames here as memory textures (cairo path).
        let sw_picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Contain)
            .hexpand(true)
            .vexpand(true)
            .visible(false)
            .build();
        media_stack.add_fallback_media_surface(&sw_picture);

        // Keep-Above toggle. Wayland has no keep-above request, so it goes
        // through the compositor's shortcut or wmctrl, and stays hidden where
        // the session offers neither.
        let keep_above_toggle_button = tooltip::icon_toggle_button(
            "view-pin-symbolic",
            &i18n("Keep Above"),
            false,
            OSD_BUTTON,
        );
        let keep_above = Rc::new(Cell::new(None));
        keep_above_toggle_button.connect_toggled({
            let keep_above = keep_above.clone();
            move |_| {
                if let Some(support) = keep_above.get() {
                    toggle_keep_above(support);
                }
            }
        });

        // Open popover button: a real GtkButton exposes AT-SPI DoAction while
        // the popover rows keep named, activatable file-opening actions.
        let open_label = i18n("Open");
        let open_popover_button = build_flat_action_popover_button(
            &BigHamburgerMenuSpec::new(open_label)
                .icon_name("document-open-symbolic")
                .css_classes(OSD_BUTTON.iter().copied())
                .items(open_menu_items()),
        );
        let open_menu_root = open_popover_button.root().clone();
        let open_menu_popover = open_popover_button.popover().clone();

        // Two separate sidebar entry points: Files (folder browser) and Playlist
        // (the play queue). Each reveals the sidebar in its mode; clicking the
        // active one hides it. Not a radio pair: both off hides the sidebar.
        let files_sidebar_toggle_button =
            tooltip::icon_toggle_button("folder-symbolic", &i18n("Files"), false, OSD_BUTTON);
        let playlist_sidebar_toggle_button =
            tooltip::icon_toggle_button("view-list-symbolic", &i18n("Playlist"), false, OSD_BUTTON);
        let sidebar_switch = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        sidebar_switch.append(&files_sidebar_toggle_button);
        sidebar_switch.append(&playlist_sidebar_toggle_button);

        // Guard so programmatic `set_active` doesn't re-enter the handlers.
        let toggles_updating = Rc::new(Cell::new(false));
        let active_sidebar_mode = Rc::new(Cell::new(SidebarMode::Files));
        // The shell decides what the buttons show: a click only asks.
        for (button, mode) in [
            (&files_sidebar_toggle_button, SidebarMode::Files),
            (&playlist_sidebar_toggle_button, SidebarMode::Playlist),
        ] {
            let sender = sender.clone();
            let updating = toggles_updating.clone();
            button.connect_toggled(move |_| {
                if !updating.get() {
                    let _ = sender.input_sender().send(match mode {
                        SidebarMode::Files => VideoShellInput::ToggleFilesSidebar,
                        SidebarMode::Playlist => VideoShellInput::TogglePlaylistSidebar,
                    });
                }
            });
        }

        // The header's main button opens the settings panel, not a menu.
        let settings_button =
            tooltip::icon_button("open-menu-symbolic", &i18n("Main Menu"), OSD_BUTTON);
        // In the header these show icons only; moved to the bottom bar, they
        // have a name as its own buttons do.
        for (button, icon, name) in [
            (
                keep_above_toggle_button.upcast_ref::<gtk::Button>(),
                "view-pin-symbolic",
                i18n("Keep Above"),
            ),
            (
                files_sidebar_toggle_button.upcast_ref(),
                "folder-symbolic",
                i18n("Files"),
            ),
            (
                playlist_sidebar_toggle_button.upcast_ref(),
                "view-list-symbolic",
                i18n("Playlist"),
            ),
            (&settings_button, "open-menu-symbolic", i18n("Main Menu")),
        ] {
            ButtonFace::put_on(button, icon, &name);
        }
        if let Some(button) = open_menu_root.first_child().and_downcast::<gtk::Button>() {
            ButtonFace::put_on(&button, "document-open-symbolic", &i18n("Open"));
        }
        settings_button.set_action_name(Some("win.settings"));
        settings_button.update_property(&[gtk::accessible::Property::HasPopup(true)]);
        settings_button.update_state(&[gtk::accessible::State::Expanded(Some(false))]);
        let osd_buttons = OsdButtons::new(
            &keep_above_toggle_button,
            &open_menu_root,
            &sidebar_switch,
            &settings_button,
            controls.model().buttons(),
        );
        osd_buttons.apply_settings(&settings);
        glib::spawn_future_local({
            let osd_buttons = osd_buttons.clone();
            let settings = settings.clone();
            let display = root.display();
            async move {
                let support = keep_above_support(&display).await;
                keep_above.set(support);
                osd_buttons.set_pin_available(support.is_some(), &settings);
            }
        });
        // The end zone takes the primary button's place, beside the window
        // controls; the status pills pack on its left.
        let chrome = BigMediaChrome::new(&osd_buttons.header_end, true);
        chrome.add_header_start(&osd_buttons.header_start);
        // The OSD header floats over edge-to-edge video with the compositor's
        // native title buttons disabled, so the standalone window has to draw
        // its own minimize/maximize/close.
        chrome.show_end_window_controls(
            &i18n("Minimize"),
            &i18n("Maximize"),
            &i18n("Restore"),
            &i18n("Close"),
        );

        // Beside the settings button, small pills say what is away from
        // normal and offer HDR for a grey picture, without covering video.
        let adjustments_pill = gtk::Button::builder()
            .action_name("win.settings")
            .css_classes(["header-pill", "flat", "caption-heading"])
            .can_shrink(true)
            .valign(gtk::Align::Center)
            .visible(false)
            .build();
        let hdr_hint = gtk::Button::builder()
            .label(i18n("Use HDR?"))
            .tooltip_text(i18n(
                "Does the picture look grey and washed out? Click to use HDR colors",
            ))
            .css_classes(["header-pill", "flat", "caption-heading", "hdr-hint"])
            .can_shrink(true)
            .valign(gtk::Align::Center)
            .visible(false)
            .build();
        hdr_hint.connect_clicked({
            let sender = sender.clone();
            move |hint| {
                hint.set_visible(false);
                let _ = sender
                    .input_sender()
                    .send(VideoShellInput::RestoreAdjustments(vec![
                        super::adjustments::Adjustment::SourceColors(1),
                    ]));
            }
        });
        let tv_menu = big_media_runtime::cast::tv::TvCard::new(
            "tv-menu",
            false,
            true,
            Some(big_media_runtime::cast::tv::PlaysHere::Video),
            {
                let sender = sender.clone();
                move |action| {
                    let _ = sender.input_sender().send(VideoShellInput::Tv(action));
                }
            },
        );
        let tv_pill = gtk::MenuButton::builder()
            .label(i18n("On the TV"))
            .tooltip_text(i18n("The TV is still playing"))
            .css_classes(["header-pill", "flat", "caption-heading"])
            .can_shrink(true)
            .valign(gtk::Align::Center)
            .popover(&gtk::Popover::builder().child(&tv_menu.root).build())
            .visible(false)
            .build();
        let pills = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        pills.append(&tv_pill);
        pills.append(&hdr_hint);
        pills.append(&adjustments_pill);
        chrome.header().pack_end(&pills);
        chrome.set_bottom_child(controls.widget());
        chrome.bottom_revealer().connect_css_classes_notify({
            let sender = sender.clone();
            move |revealer| {
                if !revealer.has_css_class(BIG_MEDIA_CHROME_IDLE_CSS_CLASS) {
                    let _ = sender
                        .input_sender()
                        .send(VideoShellInput::RefreshAdjustments);
                }
            }
        });
        // Dialogs change these settings; closing one brings the chips up to date.
        // Once per window: a remount realizes the content again, and leaves the
        // window it came from.
        let dialog_window: RefCell<
            Option<(glib::WeakRef<adw::ApplicationWindow>, glib::SignalHandlerId)>,
        > = RefCell::new(None);
        root.connect_realize({
            let sender = sender.clone();
            move |root| {
                let Some(window) = root.root().and_downcast::<adw::ApplicationWindow>() else {
                    return;
                };
                let mut watched = dialog_window.borrow_mut();
                if watched
                    .as_ref()
                    .is_some_and(|(previous, _)| previous.upgrade().as_ref() == Some(&window))
                {
                    return;
                }
                if let Some((previous, handler)) = watched.take()
                    && let Some(previous) = previous.upgrade()
                {
                    previous.disconnect(handler);
                }
                let sender = sender.clone();
                let handler = window.connect_visible_dialog_notify(move |window| {
                    if window.visible_dialog().is_none() {
                        let _ = sender
                            .input_sender()
                            .send(VideoShellInput::RefreshAdjustments);
                    }
                });
                *watched = Some((window.downgrade(), handler));
            }
        });
        media_stack.install_chrome(&chrome, BigMediaChromePlacement::Bottom);

        // Welcome screen: shown until the first file loads (hidden on
        // `FileLoaded`). A launch that opens files starts without it, on the
        // plain video area; it appears only if nothing could be opened.
        let opening_files = super::input::take_opening_files();
        let welcome = build_welcome_screen(&sender);
        welcome.set_visible(!opening_files);
        media_stack.add_welcome_overlay(&welcome);

        let waiting_overlay = gtk::Box::builder()
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .css_classes(["waiting-disc"])
            .visible(false)
            .build();
        let spinner = adw::Spinner::builder()
            .width_request(48)
            .height_request(48)
            .build();
        spinner.update_property(&[gtk::accessible::Property::Label(&i18n("Loading…"))]);
        waiting_overlay.append(&spinner);
        media_stack.add_status_overlay(&waiting_overlay);

        // Drag-and-drop a file onto the window → open it (old `setup_drag_drop`).
        {
            let sender = sender.clone();
            big_media_app::widgets::add_file_drop_target(&main_overlay, move |paths| {
                let _ = sender
                    .input_sender()
                    .send(VideoShellInput::OpenFiles(paths));
                true
            });
        }

        // The playlist / folder browser floats over the video on the left.
        let playlist_panel = super::playlist_panel::PlaylistPanel::new(playlist.widget(), &sender);
        playlist_panel.keep_clear(&main_overlay, &welcome);
        // Videos dropped on the panel join the list; dropped on the video
        // they replace it (the window's own drop target, below).
        {
            let sender = sender.clone();
            big_media_app::widgets::add_file_drop_target(&playlist_panel.revealer, move |paths| {
                let _ = sender
                    .input_sender()
                    .send(VideoShellInput::EnqueueFiles(paths));
                true
            });
        }
        let notice = MediaNotice::new();
        if let Some(problem) = crate::settings::saving::refused_settings_message(&settings) {
            // Shown once the window has placed its focus: the banner's text
            // would take it, and the keys with it.
            let notice = notice.clone();
            glib::idle_add_local_once(move || {
                big_media_runtime::app::show_start_problem(&notice, &problem);
            });
        }

        // Put away by Escape or a click on the video: release both buttons.
        playlist_panel.revealer.connect_reveal_child_notify({
            let files_sidebar_toggle_button = files_sidebar_toggle_button.downgrade();
            let playlist_sidebar_toggle_button = playlist_sidebar_toggle_button.downgrade();
            let updating = toggles_updating.clone();
            move |revealer| {
                if revealer.reveals_child() {
                    return;
                }
                updating.set(true);
                if let Some(button) = files_sidebar_toggle_button.upgrade() {
                    button.set_active(false);
                }
                if let Some(button) = playlist_sidebar_toggle_button.upgrade() {
                    button.set_active(false);
                }
                updating.set(false);
            }
        });

        let win_actions = install_window_actions(&root, &sender);

        // Header is an OSD overlay over edge-to-edge video, not an
        // AdwToolbarView top bar: wrapping the video surface in a
        // ToolbarView breaks GraphicsOffload subsurface presentation (the video
        // rendered but presented at ~1 fps). With the video filling the split's
        // content directly, the offload subsurface presents at full rate.
        //
        // Wrap the headerbar in a box carrying the custom `.osd-header` class
        // (not the libadwaita built-in `.osd` class). `.osd` forces light-on-dark
        // regardless of theme, which in the light theme leaves the header icons
        // (incl. the hamburger menu button) light-on-light and unreadable. The
        // app-owned `apply_appearance` CSS styles `.osd-header headerbar` with
        // theme-aware colors (the `.osd-btn` header buttons get
        // `@player_icon_color`), so both light and dark themes stay readable.
        media_stack.install_chrome(&chrome, BigMediaChromePlacement::Header);

        // OSD auto-hide: reveal on pointer motion over the window, hide after
        // `OSD_HIDE_DELAY_MS` without it, wherever the pointer rests. The welcome
        // screen is up at init, so the OSD never auto-hides until the first file
        // loads.
        let bars_pinned = Rc::<Cell<bool>>::default();
        // The TV menu too: its popover taking the focus is not the window
        // losing it, and the header must not fold away from under it.
        let header_popovers: Vec<gtk::Popover> = vec![open_menu_popover]
            .into_iter()
            .chain(tv_pill.popover())
            .collect();
        let menu_popovers: Vec<gtk::Popover> = header_popovers
            .iter()
            .cloned()
            .chain(controls.model().popovers())
            .collect();
        let osd = OsdState::new(
            &main_overlay,
            chrome.header_revealer(),
            chrome.bottom_revealer(),
            header_popovers,
            controls.model().menu_popovers().into(),
            controls.model().hover_popovers().to_vec(),
            !opening_files,
            bars_pinned.clone(),
        );
        super::menus::wire_menu_dismissal(&root, &menu_popovers);
        // The volume and voice set there are left out of a saved video, which
        // the editor's header says.
        for popover in controls.model().hover_popovers() {
            let input = sender.input_sender().clone();
            popover.connect_closed(move |_| {
                let _ = input.send(VideoShellInput::RefreshAdjustments);
            });
        }
        let osd_areas: [gtk::Widget; 2] = [
            chrome.header_revealer().clone().upcast(),
            controls.widget().clone().upcast(),
        ];
        for area in &osd_areas {
            super::menus::keep_focus_off_clicks(area);
        }
        wire_osd_autohide(&main_overlay, &osd);
        wire_osd_in_use(&main_overlay, &osd_areas, &osd);
        let subtitle_lift = SubtitleLift::wire(
            &main_overlay,
            chrome.header_revealer(),
            chrome.bottom_revealer(),
            &mpv,
            &settings,
            &bars_pinned,
        );
        // The settings panel sits over the video, clear of header and controls,
        // which stay shown while it is open.
        // Attached, the TV already plays what the player holds: no swap.
        let tv_card = big_media_runtime::cast::tv::TvCard::new(
            "settings-panel",
            false,
            false,
            Some(big_media_runtime::cast::tv::PlaysHere::Video),
            {
                let sender = sender.clone();
                move |action| {
                    let _ = sender.input_sender().send(VideoShellInput::Tv(action));
                }
            },
        );
        main_overlay.add_overlay(&tv_card.root);
        let panel = super::panel::SettingsPanel::new(&sender);
        main_overlay.add_overlay(&panel.revealer);
        main_overlay.add_overlay(&playlist_panel.revealer);
        super::panel::keep_between_bars(
            &main_overlay,
            &[&panel.revealer, &playlist_panel.revealer],
            &osd,
            &settings,
        );
        let player_header: Vec<gtk::Widget> = vec![
            osd_buttons.header_start.clone().upcast(),
            osd_buttons.header_end.clone().upcast(),
            pills.upcast(),
        ];
        cut.install(&main_overlay, chrome.header(), player_header.clone());
        edit.install(&main_overlay, chrome.header(), player_header, &edit_act);
        for revealer in [&panel.revealer, &playlist_panel.revealer] {
            // The fade starts from a panel's closing, as from a menu's.
            revealer.connect_reveal_child_notify({
                let osd = Rc::downgrade(&osd);
                move |revealer| {
                    if !revealer.reveals_child()
                        && let Some(osd) = osd.upgrade()
                    {
                        osd.show_and_schedule_hide();
                    }
                }
            });
            let revealer = revealer.downgrade();
            osd.keep_shown_while(move || revealer.upgrade().is_some_and(|r| r.reveals_child()));
        }
        // Collapse the OSD when the window loses focus (alt-tab to another
        // app), like other video players, as well as on the idle timer.
        wire_osd_focus_out(&main_overlay, &osd);
        // Pointer gestures over the video:
        // double-click → fullscreen, right-click → context menu, drag → move
        // the window (when not fullscreen).
        wire_video_input(&root, &main_overlay, &osd_areas, &sender);
        // Window-level keyboard shortcuts (space/seek/volume/fullscreen/…).
        // The keys of edit mode and of the cutting screen act only there,
        // so they never shadow the normal bindings outside it.
        super::keyboard::wire_keyboard_shortcuts(
            &root,
            &mpv,
            &tv,
            &settings,
            &sender,
            super::keyboard::MarkingModes {
                editing: edit.active.clone(),
                cutting: cut.active.clone(),
            },
            &menu_popovers,
            &osd_areas,
        );

        // Static idle background behind the welcome screen (video surfaces hidden
        // so it shows through). Shown below once the display is known; restored on
        // the first `FileLoaded`. The blurred desktop wallpaper is fetched off
        // the main loop (idle_wallpaper::spawn_apply) and swapped in when ready.
        let video_backend: Rc<RefCell<Option<VideoBackend>>> = Rc::new(RefCell::new(None));
        let idle_bg = Rc::new(IdleBackground {
            video_bg: video_bg.clone(),
            gl_area: gl_area.clone(),
            sw_picture: sw_picture.clone(),
            video_backend: video_backend.clone(),
            background: CssSlot::new(&video_bg, gtk::STYLE_PROVIDER_PRIORITY_USER + 2),
            blurred_path: RefCell::new(None),
            is_shown: Cell::new(false),
            tv_source: RefCell::new(None),
            tv_picture: RefCell::new(None),
        });

        // Messages take a row above the content instead of covering the video.
        root.append(notice.widget());
        root.append(&main_overlay);

        // Show the idle background now (welcome is up). Hidden on first
        // `FileLoaded` so the video surface becomes visible again. Kick off the
        // wallpaper detection + blur so the static gradient is replaced by the
        // blurred desktop wallpaper once it is cached.
        if !opening_files {
            idle_bg.show();
        }
        super::idle_wallpaper::spawn_apply(idle_bg.clone());

        // mpv option strings, read once.
        let mut custom_mpv_options = settings.get_string(keys::CUSTOM_MPV_OPTIONS);
        if settings.get_bool(keys::GPU_DUMB_MODE) {
            if !custom_mpv_options.is_empty() {
                custom_mpv_options.push(',');
            }
            custom_mpv_options.push_str("gpu-dumb-mode=yes");
        }
        let audio_output = settings.get_string(keys::AUDIO_OUTPUT);
        let initial_volume = settings.video_volume_percent();

        let fast_render_context_slot: FastRenderContextSlot = Rc::new(RefCell::new(None));
        let video_start = VideoStart::default();

        // mpv/GL comes up when the CONTENT realizes (it needs only the display +
        // overlay/gl_area, not a window), so it works in any mount point.
        wire_realize(
            &root,
            &main_overlay,
            &gl_area,
            &sw_picture,
            &mpv,
            &fast_render_context_slot,
            &video_backend,
            &video_start,
            &sender,
            VideoRealizeOptions {
                custom_mpv_options,
                audio_output,
                initial_volume,
                volume_max: i64::from(settings.volume_max_percent()),
                render_mode: settings.get_string(keys::RENDER_MODE),
                settings: settings.clone(),
                notice: notice.clone(),
            },
        );

        // Files opened from the desktop, the command line or a host reach this
        // shell while its content is realized.
        let shell_input = big_media_runtime::app::ShellInputSlot::bind(
            &SHELL_INPUT,
            &root,
            sender.input_sender().clone(),
        );

        // The OSD palette + layout CSS has display-wide rules (`popover > contents`,
        // `windowcontrols button`), so in a host it must leave with this player.
        let appearance = Appearance::new(&root, chrome.header(), controls.widget());
        appearance.apply(&settings);

        // Window aspect-ratio snap: resize the window to the video's aspect on
        // load and on manual resize (debounced), so no letterbox bars remain.
        // Resolves the window lazily from the content.
        let aspect_snap = Rc::new(AspectSnap {
            content: root.downgrade(),
            settings: settings.clone(),
            mpv: mpv.clone(),
            gl_area,
            playlist_panel: playlist_panel.revealer.downgrade(),
            chosen: Cell::new((0, 0)),
            fitted: Cell::new((0, 0)),
            aspect: Cell::new(0.0),
            resizing: Cell::new(false),
            resize_gen: Cell::new(0),
        });

        // Window-needing wiring (close → mpv teardown, the default-size notify
        // that drives the aspect snap) is deferred to first realize, when the
        // content is actually in a window (it has none at init; the mount point
        // supplies it). Runs once.
        {
            let mpv = mpv.clone();
            let settings = settings.clone();
            let snap = aspect_snap.clone();
            big_media_runtime::app::on_first_window(&root, move |window| {
                wire_close(window, &mpv, &settings);
                {
                    let snap = snap.clone();
                    window.connect_default_width_notify(move |_| snap.schedule());
                }
                window.connect_default_height_notify(move |_| snap.schedule());
            });
        }

        let mpris_state = Arc::new(std::sync::Mutex::new(
            big_media_app::mpris::PlayerState::default(),
        ));
        let mpris_tv = Arc::default();
        let mpris = super::mpris::build_mpris_service(&sender, &mpris_state, &mpris_tv, &settings);

        ComponentParts {
            model: Self {
                controls,
                playlist,
                playlist_panel,
                sidebar_mode: active_sidebar_mode,
                files_sidebar_button: files_sidebar_toggle_button,
                playlist_sidebar_button: playlist_sidebar_toggle_button,
                sidebar_toggle_updating: toggles_updating,
                osd_buttons,
                iptv,
                main_overlay,
                welcome_overlay: welcome,
                playlist_paths: Vec::new(),
                stored_urls: super::stored_urls::StoredUrls::default(),
                shuffle_on_load: None,
                open_generation: 0,
                channel_generation: 0,
                adjustments: Vec::new(),
                adjustments_pill,
                hdr_hint,
                last_reset: None,
                panel,
                tv_session: big_media_runtime::cast::tv::TvSession::new(
                    tv.clone(),
                    settings.clone(),
                    false,
                ),
                tv,
                tv_card,
                tv_pill,
                tv_menu,
                playlist_second: -1,
                mpv,
                engine_failure: None,
                video_start,
                duration_secs: 0.0,
                settings,
                volume_save: big_gtk_kit::timer::OnceTimer::new(),
                appearance,
                video_transform,
                osd,
                idle_bg,
                waiting_overlay,
                opening: false,
                buffering: false,
                reopened_at: None,
                notice,
                screenshot_owner: Arc::new(std::sync::atomic::AtomicBool::new(true)),
                win_actions,
                sleep_timer: big_media_runtime::sleep_timer::SleepTimer::default(),
                aspect_snap,
                subtitle_lift,
                speech_steps: crate::video::ui::track_options::SpeechSteps::default(),
                _shell_input: shell_input,
                edit,
                cut,
                bars_pinned,
                mpris,
                mpris_state,
                mpris_tv,
                mpris_track_seq: 0,
                playing: false,
                ended: false,
                screen_inhibit: None,
            },
            widgets: (),
        }
    }

    fn update(
        &mut self,
        shell_input: Self::Input,
        sender: ComponentSender<Self>,
        root: &Self::Root,
    ) {
        let adw_window = root.root().and_downcast::<adw::ApplicationWindow>();
        let window_ref = adw_window.as_ref();
        let gtk_window = root.root().and_downcast::<gtk::Window>();
        let gtk_window_ref = gtk_window.as_ref();
        match shell_input {
            VideoShellInput::Player(event) => {
                // After the shell reacts (a load-time shuffle reorders the
                // playlist), so MPRIS sees the final position.
                self.on_player_event(event.clone(), window_ref);
                if !self.mirror_mpris(&event) {
                    return;
                }
            }
            VideoShellInput::EngineFailed(message) => {
                big_media_runtime::app::show_start_problem(&self.notice, &message);
                self.engine_failure = Some(message);
            }
            VideoShellInput::Mpris(command) => {
                self.on_media_control(command, &sender, gtk_window_ref);
            }
            VideoShellInput::Controls(out) => self.on_controls(out, window_ref),
            VideoShellInput::Playlist(out) => self.on_playlist(out, &sender),
            VideoShellInput::Edit(action) => self.on_edit(action, window_ref, &sender),
            VideoShellInput::Cut(action) => self.on_cut(action, window_ref, &sender),
            VideoShellInput::Iptv(out) => self.on_iptv(out),
            VideoShellInput::ShowIptvBrowser => {
                if let Some(root) = window_ref {
                    self.show_iptv_browser(root);
                }
            }
            VideoShellInput::TogglePanel => self.toggle_panel(&sender),
            VideoShellInput::ShowPanel(page) => self.show_panel(page, true, &sender),
            VideoShellInput::PanelNavigate(page) => self.show_panel(page, false, &sender),
            VideoShellInput::PanelBack => self.panel_back(false, &sender),
            VideoShellInput::PanelEscape => self.panel_back(true, &sender),
            VideoShellInput::ClosePanel => self.close_panel(&sender),
            VideoShellInput::HidePlaylistPanel => self.playlist_panel.hide(),
            VideoShellInput::EnqueueFiles(paths) => self.enqueue_files(&paths),
            VideoShellInput::ShowSubtitleOptions(page) => {
                self.show_subtitle_options(page, false, &sender);
            }
            VideoShellInput::ShowSubtitleStyleFromPreferences => {
                self.show_subtitle_options(
                    crate::video::ui::track_options::SubtitlePage::Style,
                    true,
                    &sender,
                );
            }
            VideoShellInput::ShowAudioOptions(page) => self.show_audio_options(page, &sender),
            VideoShellInput::ShowYtdlQuality => {
                if let Some(root) = window_ref {
                    self.show_ytdl_quality_dialog(root);
                }
            }
            VideoShellInput::ReopenWebPage => self.reopen_web_page(),
            VideoShellInput::ConvertPlaying => self.convert_playing(),
            VideoShellInput::ShowMediaInfo => {
                if let Some(root) = window_ref {
                    self.show_media_details(root);
                }
            }
            VideoShellInput::ShowKeyboardShortcuts => {
                if let Some(root) = window_ref {
                    crate::video::keybindings::present_shortcuts(root, &self.settings);
                }
            }
            VideoShellInput::ShowOpenFile => {
                if let Some(root) = gtk_window_ref {
                    Self::show_open_file_dialog(root);
                }
            }
            VideoShellInput::ShowOpenUrl => {
                if let Some(root) = window_ref {
                    Self::show_open_url_dialog(root);
                }
            }
            VideoShellInput::ShowRecent => {
                self.show_panel(super::panel::PanelPage::Recent, true, &sender);
            }
            VideoShellInput::ShowOpenDisc => {
                if let Some(root) = window_ref {
                    Self::show_open_disc_dialog(root);
                }
            }
            VideoShellInput::ToggleFilesSidebar => {
                self.toggle_sidebar_mode(SidebarMode::Files);
            }
            VideoShellInput::TogglePlaylistSidebar => {
                self.toggle_sidebar_mode(SidebarMode::Playlist);
            }
            VideoShellInput::ShowPreferences => {
                if let Some(root) = window_ref {
                    self.show_preferences(root);
                }
            }
            VideoShellInput::ShowSubtitlePreferences => {
                if let Some(root) = window_ref {
                    self.show_subtitle_preferences(root);
                }
            }
            VideoShellInput::PreferencesClosed => self.sync_screen_inhibit(window_ref),
            VideoShellInput::VolumeMaxChanged => {
                let maximum = f64::from(self.settings.volume_max_percent());
                self.controls
                    .emit(VideoControlsBarInput::SetMaxVolume(maximum));
            }
            VideoShellInput::ShowRestoreDefaults => {
                if let Some(root) = window_ref {
                    Self::show_restore_defaults_dialog(root, || {});
                }
            }
            VideoShellInput::RestoreDefaultsConfirmed => self.restore_defaults(window_ref),
            VideoShellInput::OpenFiles(paths) => self.open_files(&paths, &sender),
            VideoShellInput::PlaylistResolved { list, generation } => {
                if generation == self.open_generation {
                    self.apply_open(list);
                }
            }
            VideoShellInput::ShowGotoTime => {
                if let Some(root) = window_ref {
                    self.show_goto_time_dialog(root);
                }
            }
            VideoShellInput::Screenshot => self.take_screenshot(&sender),
            VideoShellInput::Notify(message) => self.notify(&message),
            VideoShellInput::SetChapter(idx) => self.set_chapter(idx),
            VideoShellInput::SleepTimerStart { minutes, action } => {
                let input = sender.input_sender().clone();
                let mpv = self.mpv.borrow().clone();
                self.sleep_timer
                    .start(minutes, action, mpv.as_deref(), move || {
                        let _ = input.send(VideoShellInput::SleepTick);
                    });
                self.refresh_adjustments(&sender);
            }
            VideoShellInput::SleepTimerCancel => {
                let mpv = self.mpv.borrow().clone();
                self.sleep_timer.cancel(mpv.as_deref());
                self.refresh_adjustments(&sender);
                self.refresh_panel_home(&sender);
            }
            VideoShellInput::RefreshAdjustments => self.refresh_adjustments(&sender),
            VideoShellInput::SpeedChanged => {
                // Keys, MPRIS and the adjustments set mpv's speed directly.
                if let Some(mpv) = self.mpv.borrow().as_ref() {
                    self.controls
                        .emit(VideoControlsBarInput::SetSpeed(mpv.get_speed()));
                }
                self.refresh_adjustments(&sender);
                self.refresh_panel_home(&sender);
            }
            VideoShellInput::SeekTo(secs) => self.seek_to(secs),
            VideoShellInput::ResetAdjustments(adjustments) => {
                self.reset_adjustments(adjustments, &sender);
            }
            VideoShellInput::ResetAllAdjustments => {
                let all = self
                    .adjustments
                    .iter()
                    .filter(|a| !matches!(a, adjustments::Adjustment::SleepTimer(_)))
                    .cloned()
                    .collect();
                self.reset_adjustments(all, &sender);
            }
            VideoShellInput::SuggestHdr(path) => self.suggest_hdr(&path),
            VideoShellInput::RestoreAdjustments(adjustments) => {
                self.restore_adjustments(&adjustments, &sender);
            }
            VideoShellInput::SleepTick => {
                let mpv = self.mpv.borrow().clone();
                let input = sender.input_sender().clone();
                let cancel = move || {
                    let _ = input.send(VideoShellInput::SleepTimerCancel);
                };
                if self.sleep_timer.tick(mpv.as_deref(), &self.notice, cancel) {
                    self.tv.pause();
                    self.refresh_adjustments(&sender);
                    self.refresh_panel_home(&sender);
                }
            }
            VideoShellInput::TogglePlayback => {
                if self.tv.attached().is_some() || self.tv.switching() {
                    self.tv.toggle_pause();
                } else if let Some(mpv) = self.mpv.borrow().as_ref() {
                    super::playback::toggle_play(mpv);
                }
            }
            VideoShellInput::TvChanged => self.on_tv_changed(),
            VideoShellInput::Tv(action) => self.on_tv_card(action),
            VideoShellInput::ToggleFullscreen => {
                if let Some(root) = window_ref {
                    let _ = toggle_surface_fullscreened(root);
                }
            }
            VideoShellInput::Escape => {
                if self.playlist_panel.shows() {
                    self.playlist_panel.hide();
                } else if self.panel.is_open() {
                    self.panel_back(true, &sender);
                } else if let Some(root) = window_ref
                    && root.is_fullscreen()
                {
                    root.unfullscreen();
                }
            }
            VideoShellInput::ToggleShuffle => {
                self.set_shuffle(!self.settings.get_bool(keys::PLAYLIST_SHUFFLE));
            }
            VideoShellInput::CycleRepeat => {
                let mode = match self.settings.get_string(keys::LOOP_MODE).as_str() {
                    "no" | "" => "playlist",
                    "playlist" => "file",
                    _ => "no",
                };
                self.set_loop_mode(mode);
            }
            VideoShellInput::OpenDisc { bluray, device } => {
                if let Some(mpv) = self.mpv.borrow().as_ref() {
                    mpv.set_disc_device(bluray, &device);
                }
                let uri = if bluray { "bd://" } else { "dvd://" };
                self.open_files(&[uri.to_string()], &sender);
            }
            VideoShellInput::Trashed(paths) => self.remove_trashed(&paths),
            VideoShellInput::PastePlay => super::keyboard::paste_and_play(root, &sender),
        }
        self.mpris.sync();
    }
}

impl Drop for VideoShell {
    /// Do not force-drop the live mpv backend here: GTK widgets still own
    /// render-context callbacks during unrealize/finalize, and those callbacks
    /// must release their mpv render context before the shared mpv handle is
    /// destroyed.
    fn drop(&mut self) {
        self.screenshot_owner
            .store(false, std::sync::atomic::Ordering::Release);
        if let Some(cookie) = self.screen_inhibit.take()
            && let Some(app) = gtk::gio::Application::default().and_downcast::<gtk::Application>()
        {
            app.uninhibit(cookie);
        }
    }
}

#[cfg(test)]
#[cfg(not(miri))]
fn build_open_menu_model() -> gio::Menu {
    build_flat_menu_model(&open_menu_items())
}

fn open_menu_items() -> Vec<BigMenuActionItem> {
    vec![
        BigMenuActionItem::new(i18n("Open File…"), "win.open-file"),
        BigMenuActionItem::new(i18n("Open Recent"), "win.open-recent"),
        BigMenuActionItem::new(i18n("Open URL…"), "win.open-url"),
        BigMenuActionItem::new(i18n("Open Disc…"), "win.open-disc"),
        BigMenuActionItem::new(i18n("TV Channels (IPTV)…"), "win.iptv"),
    ]
}

#[cfg(test)]
fn open_menu_action_names() -> Vec<String> {
    open_menu_items()
        .into_iter()
        .map(|menu_item| menu_item.action)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_menu_uses_flat_action_items() {
        assert_menu_actions_include(
            &open_menu_action_names(),
            &[
                "win.open-file",
                "win.open-recent",
                "win.open-url",
                "win.open-disc",
                "win.iptv",
            ],
        );
    }

    #[cfg(not(miri))]
    #[test]
    fn open_menu_is_flat() {
        let menu = build_open_menu_model();
        for index in 0..menu.n_items() {
            assert!(menu.item_link(index, "section").is_none());
            assert!(menu.item_link(index, "submenu").is_none());
        }
    }

    fn assert_menu_actions_include(actions: &[String], expected: &[&str]) {
        for action in expected {
            assert!(
                actions.iter().any(|actual| actual == action),
                "missing menu action {action}; actions={actions:?}"
            );
        }
    }
}
