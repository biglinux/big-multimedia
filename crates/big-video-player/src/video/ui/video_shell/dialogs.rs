use super::input::shell_input_sender;
use super::playback::is_remote_uri;
use super::*;
use crate::video::ui::preferences::OpenAt;
use big_media_widgets::input::dropdown_row::{BigDropdownRow, BigDropdownRowSpec};
use big_media_widgets::layout::{
    dialog_footer::{BigDialogFooter, BigDialogFooterSpec},
    name_prompt::{BigNamePromptSpec, prompt_name},
};
use big_relm4_components::layout::{
    dialog_page::{BigDialogPage, focus_when_shown},
    preferences::BigPreferencesGroupSpec,
};

/// yt-dlp's `ytdl-format` for the best picture and sound a page has.
const BEST_QUALITY: &str = "bestvideo*+bestaudio/best";

/// The width of a still for the tiles of styles and looks on a scale-2 screen.
pub(in crate::video::ui) const TILE_STILL: f64 = 480.0;

/// The playing video as a paintable that follows each frame.
fn video_paintable(overlay: &gtk::Overlay) -> Option<gtk::gdk::Paintable> {
    video_surface(overlay).map(|surface| gtk::WidgetPaintable::new(Some(&surface)).upcast())
}

/// What draws the video: the first video layer shown over the overlay's
/// background, or the picture inside the offload backend's `GraphicsOffload`,
/// without its subsurface.
fn video_surface(overlay: &gtk::Overlay) -> Option<gtk::Widget> {
    big_gtk_kit::widget_tree::children(overlay)
        .filter(gtk::prelude::WidgetExt::is_visible)
        .find_map(|layer| {
            if layer.is::<gtk::GLArea>() || layer.is::<gtk::Picture>() {
                return Some(layer);
            }
            big_gtk_kit::widget_tree::descendants(&layer)
                .find_map(|widget| widget.downcast::<gtk::GraphicsOffload>().ok())
                .and_then(|offload| offload.child())
        })
}

/// What the video shows now. Drawn for this: what the surface drew last is gone
/// as soon as a new picture waits to be drawn.
pub(in crate::video::ui) fn video_frame(overlay: &gtk::Overlay) -> Option<gtk::gdk::Paintable> {
    let surface = video_surface(overlay)?;
    let parent = surface.parent()?;
    let bounds = surface.compute_bounds(&parent)?;
    let snapshot = gtk::Snapshot::new();
    snapshot.translate(&gtk::graphene::Point::new(-bounds.x(), -bounds.y()));
    parent.snapshot_child(&surface, &snapshot);
    let size = gtk::graphene::Size::new(bounds.width(), bounds.height());
    snapshot.to_paintable(Some(&size))
}

/// A still of the playing video, rendered now into a texture of its own:
/// a snapshot that only refers to the offload backend's frame drew black
/// when taken while the video played. No wider than `most` pixels.
pub(in crate::video::ui) fn video_still(
    overlay: &gtk::Overlay,
    most: f64,
) -> Option<gtk::gdk::Paintable> {
    let video = video_frame(overlay)?;
    let (width, height) = (
        f64::from(video.intrinsic_width()),
        f64::from(video.intrinsic_height()),
    );
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let scale = (most / width).min(1.0);
    let snapshot = gtk::Snapshot::new();
    video.snapshot(&snapshot, width * scale, height * scale);
    let frame = snapshot.to_node()?;
    let renderer = overlay.native()?.renderer()?;
    Some(renderer.render_texture(frame, None).upcast())
}

impl VideoShell {
    /// The subtitle options over the video, its preview drawn on the video
    /// as it plays; `from_preferences` when Preferences closed to show them,
    /// which then come back at Subtitles.
    pub(super) fn show_subtitle_options(
        &mut self,
        page: crate::video::ui::track_options::SubtitlePage,
        from_preferences: bool,
        sender: &ComponentSender<Self>,
    ) {
        let Some(mpv) = self.mpv.borrow().clone() else {
            return;
        };
        self.close_panel(sender);
        let (steps, dialog) = crate::video::ui::track_options::present_subtitle_options(
            self.main_overlay.upcast_ref(),
            &mpv,
            &self.settings,
            video_paintable(&self.main_overlay),
            video_still(&self.main_overlay, TILE_STILL),
            page,
            Rc::new(|| super::send_to_shell(VideoShellInput::RefreshAdjustments)),
        );
        self.speech_steps = steps;
        if from_preferences {
            // leak-guard: allow(closed-unparent) This is AdwDialog, not GtkPopover.
            dialog.connect_closed(|_| {
                super::send_to_shell(VideoShellInput::ShowSubtitlePreferences);
            });
        }
    }

    /// The audio options over the video: equalizer and sound sync.
    pub(super) fn show_audio_options(
        &mut self,
        page: crate::video::ui::track_options::AudioPage,
        sender: &ComponentSender<Self>,
    ) {
        let Some(mpv) = self.mpv.borrow().clone() else {
            return;
        };
        self.close_panel(sender);
        crate::video::ui::track_options::present_audio_options(
            self.main_overlay.upcast_ref(),
            &mpv,
            &self.settings,
            page,
            Rc::new(|| super::send_to_shell(VideoShellInput::RefreshAdjustments)),
        );
    }

    /// "Play on a TV", the settings panel's page: hand the loaded video,
    /// at its current position, to a Chromecast or DLNA TV, pausing it here once the
    /// TV plays.
    pub(super) fn tv_page(&self) -> gtk::Widget {
        use crate::cast::daemon::{PlaybackStart, TvTracks};
        use big_media_runtime::cast::tv::{TvMedia, tv_page};
        let mpv = self.mpv.borrow().clone();
        let current = mpv.clone();
        let settings = self.settings.clone();
        // A file renamed since it opened is sent by its new name.
        let opened_as = mpv.as_ref().and_then(|mpv| mpv.get_current_file());
        let on_disk = self.current_file();
        let media = move || {
            let mpv = current.as_ref()?;
            let playing = mpv.get_current_file()?;
            Some(TvMedia {
                source: on_disk
                    .clone()
                    .filter(|_| opened_as.as_ref() == Some(&playing))
                    .unwrap_or(playing),
                title: mpv.get_media_title().unwrap_or_default(),
                audio: false,
                format: mpv.get_file_format(),
                start: PlaybackStart::from_player(mpv),
                tracks: TvTracks::of(mpv),
                subtitle_style: crate::cast::daemon::tv_subtitle_style(&settings),
            })
        };
        tv_page(&self.tv, &self.settings, true, media, move || {
            if let Some(mpv) = &mpv {
                mpv.pause();
            }
            // The card over the video says it from here; the panel repeating
            // it beside the card only doubled it.
            super::send_to_shell(VideoShellInput::ClosePanel);
        })
    }

    /// "Online Video Quality": the page that plays opens again in the one chosen.
    pub(super) fn show_ytdl_quality_dialog(&self, root: &adw::ApplicationWindow) {
        let Some(mpv) = self.mpv.borrow().as_ref().map(Arc::clone) else {
            return;
        };
        let group = BigPreferencesGroupSpec::untitled().build();
        // Titles/subtitles are wrapped in `i18n()` on string literals here (not
        // `i18n(title)` in the loop) so `xgettext` can extract them into the POT.
        let choices = [
            (
                i18n("Best available"),
                BEST_QUALITY,
                i18n("Highest video and audio quality"),
            ),
            (
                i18n("Up to 1080p"),
                "bestvideo*[height<=1080]+bestaudio/best[height<=1080]/best",
                i18n("Prefer Full HD or lower"),
            ),
            (
                i18n("Up to 720p"),
                "bestvideo*[height<=720]+bestaudio/best[height<=720]/best",
                i18n("Prefer HD or lower"),
            ),
            (
                i18n("Up to 480p"),
                "bestvideo*[height<=480]+bestaudio/best[height<=480]/best",
                i18n("Prefer SD or lower"),
            ),
            (
                i18n("Audio only"),
                "bestaudio/best",
                i18n("Use the best audio stream"),
            ),
        ];

        let page = BigDialogPage::scrolled_clamped(420, 360);
        page.content().append(&group);

        let dialog = big_gtk_kit::dialog::Dialog::builder(Some(root))
            .title(i18n("Online Video Quality"))
            .content_width(420)
            .content_height(360)
            .child(&page.into_root())
            .build();
        let in_use = mpv.ytdl_format();
        for (title, format, subtitle) in choices {
            // Unset, yt-dlp takes the best it finds.
            let is_current = in_use == format || (in_use.is_empty() && format == BEST_QUALITY);
            let subtitle = if is_current {
                format!("{subtitle}\n{}", i18n("Playing"))
            } else {
                subtitle
            };
            let row = BigNavigationRow::new(
                BigNavigationRowSpec::new(title)
                    .subtitle(subtitle)
                    .action_label(i18n("Use This Quality")),
            )
            .into_root();
            if is_current {
                row.add_prefix(&gtk::Image::from_icon_name("object-select-symbolic"));
            }
            row.connect_activated({
                let mpv = Arc::clone(&mpv);
                let dialog = dialog.downgrade();
                move |_| {
                    if !is_current {
                        mpv.set_ytdl_format(format);
                        super::send_to_shell(VideoShellInput::ReopenWebPage);
                    }
                    if let Some(dialog) = dialog.upgrade() {
                        dialog.close();
                    }
                }
            });
            group.add(&row);
        }
        dialog.present();
    }

    /// Present the live media-details dialog for the loaded media.
    pub(super) fn show_media_details(&self, root: &adw::ApplicationWindow) {
        if !self.holds_file(&i18n("Open a video to see its details")) {
            return;
        }
        if let Some(mpv) = self.mpv.borrow().as_ref() {
            let file_path = mpv.get_current_file().unwrap_or_default();
            // A channel with no stored URL may show the provider's password:
            // its title alone says which it is.
            let shown = match self.stored_urls.unlisted(&file_path) {
                Some(_) => "",
                None => self.stored_urls.stored_url(&file_path),
            };
            show_video_media_details_dialog(root, mpv, shown);
        }
    }

    /// Present the IPTV browser in a dialog over the main window. The browser
    /// widget is unparented on close so it can be re-presented later (a relm4
    /// `Controller`'s widget is a single long-lived instance).
    pub(super) fn show_iptv_browser(&self, root: &adw::ApplicationWindow) {
        present_controller_dialog(self.iptv.widget(), &i18n("IPTV"), 720, 720, root);
    }
    /// Present the open-file picker (video + playlist filters, multi-select).
    pub(super) fn show_open_file_dialog(root: &impl gtk::prelude::IsA<gtk::Window>) {
        let Some(sender) = shell_input_sender() else {
            log::warn!("video open-file dialog ignored before shell input registration");
            return;
        };
        big_gtk_kit::file_dialog::present_multiple(
            Some(root.upcast_ref::<gtk::Window>()),
            big_gtk_kit::file_dialog::FileRequest::open_files()
                .titled(i18n("Open Video"))
                .offering_suffixes(i18n("Video files"), VIDEO_EXTENSIONS)
                .offering_suffixes(i18n("Playlist files"), PLAYLIST_EXTENSIONS)
                .offering(i18n("All files"), &["*"]),
            move |answer| {
                let paths = big_gtk_kit::file_dialog::local_paths(answer);
                if paths.is_empty() {
                    return;
                }
                let strs: Vec<String> = paths
                    .into_iter()
                    .map(|p| big_media_engines::url::path_text(&p).into_owned())
                    .collect();
                if !strs.is_empty() {
                    let _ = sender.send(VideoShellInput::OpenFiles(strs));
                }
            },
        );
    }

    /// Present the open-URL entry dialog → `open_files([url])`. Validates the URL
    /// shape and rejects a leading `-` (option-injection guard for mpv).
    pub(super) fn show_open_url_dialog(root: &adw::ApplicationWindow) {
        let Some(sender) = shell_input_sender() else {
            log::warn!("video open-url dialog ignored before shell input registration");
            return;
        };
        let spec = BigNamePromptSpec {
            title: i18n("Open URL"),
            description: Some(i18n(
                "Supports YouTube, HTTP streams, RTSP, RTMP, DVD, and Blu-ray URLs.",
            )),
            entry_title: i18n("Media URL"),
            prefill: String::new(),
            accept_label: i18n("Play"),
            content_width: 460,
            content_height: -1,
        };
        prompt_name(
            Some(root.upcast_ref()),
            &spec,
            accepted_open_url,
            move |url| {
                let _ = sender.send(VideoShellInput::OpenFiles(vec![url]));
                true
            },
        );
    }

    /// Present the open-disc entry dialog (DVD / Blu-ray device or ISO/folder).
    /// Validates the device string (rejects empty and the `--` option-injection
    /// sequence) before handing mpv the device and the `dvd://` / `bd://` URI.
    pub(super) fn show_open_disc_dialog(root: &adw::ApplicationWindow) {
        let Some(sender) = shell_input_sender() else {
            log::warn!("video open-disc dialog ignored before shell input registration");
            return;
        };
        let dialog = big_gtk_kit::dialog::Dialog::builder(Some(root))
            .title(i18n("Open Disc"))
            .content_width(460)
            .content_height(320)
            .build();
        let page = BigDialogPage::plain();
        page.content().set_spacing(12);

        let group = BigPreferencesGroupSpec::untitled()
            .description(i18n(
                "Choose a disc type and enter the device, ISO, or folder path.",
            ))
            .build();
        let disc_type_row = BigDropdownRow::new(BigDropdownRowSpec::new(
            i18n("Disc type"),
            [i18n("DVD"), i18n("Blu-ray")],
        ));
        let entry = big_relm4_components::input::entry_row::build(
            adw::EntryRow::builder().title(i18n("Disc device path")),
        );
        entry.set_text("/dev/sr0");
        entry.add_css_class("monospace");
        group.add(disc_type_row.root());
        group.add(&entry);
        page.content().append(&group);

        let footer = BigDialogFooter::new(&BigDialogFooterSpec::new(i18n("Cancel"), i18n("Open")));
        page.root().add_bottom_bar(footer.root());
        dialog.set_child(Some(page.root()));

        let refresh_accept: Rc<dyn Fn()> = Rc::new({
            let accept_button = footer.accept_button().downgrade();
            let dropdown = disc_type_row.dropdown().downgrade();
            let entry = entry.downgrade();
            move || {
                let (Some(accept_button), Some(dropdown), Some(entry)) =
                    (accept_button.upgrade(), dropdown.upgrade(), entry.upgrade())
                else {
                    return;
                };
                accept_button
                    .set_sensitive(build_disc_input(dropdown.selected(), &entry.text()).is_some());
            }
        });
        refresh_accept();

        entry.connect_changed({
            let refresh_accept = Rc::clone(&refresh_accept);
            move |_| refresh_accept()
        });
        disc_type_row.dropdown().connect_selected_notify({
            let refresh_accept = Rc::clone(&refresh_accept);
            move |_| refresh_accept()
        });

        let accept_button = footer.accept_button().downgrade();
        entry.connect_entry_activated(move |_| {
            if let Some(accept_button) = accept_button.upgrade()
                && accept_button.is_sensitive()
            {
                accept_button.emit_clicked();
            }
        });

        footer.close_on_cancel(&dialog);

        let dialog_ref = dialog.downgrade();
        let dropdown = disc_type_row.dropdown().clone();
        let entry_for_accept = entry.clone();
        footer.accept_button().connect_clicked(move |_| {
            if let Some(input) = build_disc_input(dropdown.selected(), &entry_for_accept.text()) {
                let _ = sender.send(input);
                if let Some(dialog) = dialog_ref.upgrade() {
                    dialog.close();
                }
            }
        });

        focus_when_shown(&entry, 0, -1);
        dialog.present();
    }

    /// Open the preferences window at General.
    pub(super) fn show_preferences(&self, root: &adw::ApplicationWindow) {
        self.open_preferences(root, OpenAt::General);
    }

    /// Open the preferences window at Subtitles.
    pub(super) fn show_subtitle_preferences(&self, root: &adw::ApplicationWindow) {
        self.open_preferences(root, OpenAt::Subtitles);
    }

    /// Open the preferences window bound to the live settings and mpv backend:
    /// rows persist and apply mpv properties live, and an appearance change
    /// re-applies the OSD CSS through the shell's theme slot and places the
    /// buttons again.
    fn open_preferences(&self, root: &adw::ApplicationWindow, open_at: OpenAt) {
        let mpv = self.mpv.borrow().as_ref().map(Arc::clone);
        let settings = self.settings.clone();
        let appearance = self.appearance.clone();
        let osd_buttons = self.osd_buttons.clone();
        let window = crate::video::ui::preferences::show_preferences(
            root,
            &self.settings,
            mpv,
            open_at,
            || {
                if let Some(sender) = shell_input_sender() {
                    let _ = sender.send(VideoShellInput::VolumeMaxChanged);
                }
            },
            move || {
                appearance.apply(&settings);
                osd_buttons.apply_settings(&settings);
            },
            |preferences| {
                // The preferences show the old values after a reset, so close them.
                let preferences_ref = preferences.downgrade();
                Self::show_restore_defaults_dialog(preferences, move || {
                    if let Some(preferences) = preferences_ref.upgrade() {
                        preferences.close();
                    }
                });
            },
        );
        if let Some(sender) = shell_input_sender() {
            window.connect_close_request(move |_| {
                let _ = sender.send(VideoShellInput::PreferencesClosed);
                glib::Propagation::Proceed
            });
        }
    }

    /// Reset the preferences and put them on the running player: mpv, the
    /// volume ceiling of the sliders, the theme, the controls layout, the file
    /// browser and the screen inhibitor.
    pub(super) fn restore_defaults(&mut self, window: Option<&adw::ApplicationWindow>) {
        self.settings.reset_to_defaults();
        if let Some(mpv) = self.mpv.borrow().as_ref() {
            crate::video::ui::preferences::apply_saved_preferences(mpv, &self.settings);
        }
        let volume_max = f64::from(self.settings.volume_max_percent());
        self.controls
            .emit(VideoControlsBarInput::SetMaxVolume(volume_max));
        self.appearance.apply(&self.settings);
        self.osd_buttons.apply_settings(&self.settings);
        self.playlist.emit(VideoBrowserSidebarInput::RefreshFolder);
        self.sync_screen_inhibit(window);
    }

    /// Confirm, then reset the preferences; `on_confirmed` runs after the
    /// reset request is sent.
    pub(super) fn show_restore_defaults_dialog(
        parent: &impl IsA<gtk::Widget>,
        on_confirmed: impl Fn() + 'static,
    ) {
        let Some(sender) = shell_input_sender() else {
            log::warn!("video restore-defaults dialog ignored before shell input registration");
            return;
        };
        big_relm4_components::feedback::confirm::confirm_destructive(
            Some(parent),
            &i18n("Restore Default Settings?"),
            &i18n(
                "Settings and appearance go back to their defaults. Your library folders, keyboard shortcuts, volume, shuffle, and voice and equalizer levels are kept. Compatibility Mode, Audio Output and the custom mpv options take effect after reopening the player.",
            ),
            &i18n("Reset"),
            &i18n("Cancel"),
            move |restore| {
                if restore {
                    let _ = sender.send(VideoShellInput::RestoreDefaultsConfirmed);
                    on_confirmed();
                }
            },
        );
    }
}

/// The disc in `device`: Blu-ray for the dropdown's second entry, else DVD.
/// mpv takes the device as a property, not inside the `dvd://` URI, where
/// `--dvd-device=…` was read as a title.
fn build_disc_input(selected: u32, device: &str) -> Option<VideoShellInput> {
    let device = device.trim();
    if device.is_empty() || device.starts_with('-') {
        return None;
    }
    Some(VideoShellInput::OpenDisc {
        bluray: selected == 1,
        device: device.to_string(),
    })
}

pub(super) fn accepted_open_url(input: &str) -> Option<String> {
    let url = input.trim();
    if url.starts_with('-') || !is_remote_uri(url) {
        return None;
    }
    let (_, target) = url.split_once("://")?;
    if target.trim().is_empty() {
        return None;
    }
    Some(url.to_string())
}

/// Mount a controller's long-lived widget in a dialog and present it, detaching
/// the widget on close so it can be re-mounted next open (mirrors the IPTV
/// browser pattern).
pub(super) fn present_controller_dialog(
    widget: &impl IsA<gtk::Widget>,
    title: &str,
    content_width: i32,
    content_height: i32,
    root: &adw::ApplicationWindow,
) {
    let widget = widget.as_ref();
    if widget.parent().is_some() {
        return;
    }
    let page = BigDialogPage::plain();
    page.root().set_content(Some(widget));
    let dialog_root = page.into_root();
    let dialog = big_gtk_kit::dialog::Dialog::builder(Some(root))
        .title(title)
        .content_width(content_width)
        .content_height(content_height)
        .child(&dialog_root)
        .build();
    let dialog_root_weak = dialog_root.downgrade();
    let widget = widget.clone();
    // leak-guard: allow(closed-unparent) This is AdwDialog, not GtkPopover.
    dialog.connect_closed(move |_| {
        if let Some(dialog_root) = dialog_root_weak.upgrade() {
            dialog_root.set_content(None::<&gtk::Widget>);
        }
        widget.unparent();
    });
    dialog.present();
}

#[cfg(test)]
mod tests {
    use super::{VideoShellInput, accepted_open_url, build_disc_input};

    #[test]
    fn open_url_accepts_trimmed_remote_media_urls() {
        assert_eq!(
            accepted_open_url("  https://example.test/video.mp4  ").as_deref(),
            Some("https://example.test/video.mp4")
        );
        assert_eq!(
            accepted_open_url("rtsp://camera.local/stream").as_deref(),
            Some("rtsp://camera.local/stream")
        );
    }

    #[test]
    fn open_url_rejects_unsafe_targets() {
        for input in [
            "",
            "/home/user/video.mp4",
            "file:///home/user/video.mp4",
            "--profile=evil",
            "-https://example.test/video.mp4",
            "https://",
            "rtmp://   ",
        ] {
            assert_eq!(accepted_open_url(input), None, "{input} should be rejected");
        }
    }

    fn disc(selected: u32, device: &str) -> Option<(bool, String)> {
        match build_disc_input(selected, device)? {
            VideoShellInput::OpenDisc { bluray, device } => Some((bluray, device)),
            other => panic!("expected OpenDisc, got {other:?}"),
        }
    }

    #[test]
    fn disc_input_picks_kind_and_device() {
        assert_eq!(disc(0, "/dev/sr0"), Some((false, "/dev/sr0".to_string())));
        assert_eq!(disc(1, " /dev/sr1 "), Some((true, "/dev/sr1".to_string())));
        // A folder or ISO path may contain dashes.
        assert_eq!(
            disc(0, "/media/a--b.iso"),
            Some((false, "/media/a--b.iso".to_string()))
        );
    }

    #[test]
    fn disc_input_rejects_blank_or_option_device() {
        assert_eq!(disc(0, ""), None);
        assert_eq!(disc(1, "  "), None);
        assert_eq!(disc(1, "--foo"), None);
    }
}
