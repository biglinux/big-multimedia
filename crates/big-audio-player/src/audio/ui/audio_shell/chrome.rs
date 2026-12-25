use super::*;

impl AudioShell {
    /// Push the current queue snapshot into the queue panel and re-light the
    /// now-playing indicator across both panels.
    pub(super) fn sync_queue_to_panels(&self) {
        let tracks = self.queue.tracks().to_vec();
        let current_idx = self.queue.current_index();
        self.playlist.emit(PlaylistPanelInput::SetQueue {
            tracks,
            current_idx,
            playlist_name: self.current_playlist_name.clone(),
            podcasts: self.podcast_mode,
            moves: self.queue_moves,
        });
        self.sync_now_playing();
    }

    /// After a move within the queue (next, previous, jump): scroll the queue
    /// panel to the new current track and re-light it. The tracks are
    /// unchanged, so the panel keeps its rows instead of rebuilding all of them.
    pub(super) fn sync_current_to_panels(&self) {
        if let Some(idx) = self.queue.current_index() {
            self.playlist
                .emit(PlaylistPanelInput::ScrollToCurrent { idx });
        }
        self.sync_now_playing();
    }

    /// Re-light the queue's now-playing indicator from its current track while
    /// it plays or is paused. While a radio stream plays, nothing in the queue
    /// is "playing", so clear it. Before anything was opened, the song Play
    /// starts is marked as paused.
    pub(super) fn sync_now_playing(&self) {
        let status = *self
            .mpris_state
            .status
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let is_waiting = self.current_file.is_empty() && !self.queue.tracks().is_empty();
        let playback = if self.is_stream {
            PlaybackStatus::Stopped
        } else if self.is_playing {
            PlaybackStatus::Playing
        } else if status == PlaybackStatus::Paused || is_waiting {
            PlaybackStatus::Paused
        } else {
            PlaybackStatus::Stopped
        };
        let current = (playback != PlaybackStatus::Stopped
            && self.beside_queue.is_none()
            && self
                .queue
                .current()
                .is_some_and(|track| is_waiting || track.file_path == self.current_file))
        .then(|| self.queue.current_index())
        .flatten();
        self.playlist.emit(PlaylistPanelInput::SetPlaying {
            idx: current,
            playback,
        });
    }

    /// Show `text` on the playback bar's status line; empty clears it.
    pub(super) fn set_bar_status(&self, text: String) {
        self.bar_status.replace(text.clone());
        self.playback_bar
            .emit(AudioPlaybackBarInput::SetStatus(text));
    }

    /// Tell a screen reader what started, through the window: GTK drops an
    /// announcement from an unmapped widget, and the now-playing card is
    /// hidden until something plays and with the sidebar folded.
    pub(super) fn announce_now_playing(&self, title: &str) {
        let Some(window) = self.view_stack.root() else {
            return;
        };
        window.announce(
            &i18n("Now playing: {title}").replace("{title}", title),
            gtk::AccessibleAnnouncementPriority::Medium,
        );
    }

    /// The two lines a station shows: its song over its name, or its name over
    /// "Radio" while it names no song.
    pub(super) fn radio_labels(&self) -> (String, String) {
        if self.radio_song.is_empty() {
            (self.radio_station_name.clone(), i18n("Radio"))
        } else {
            (self.radio_song.clone(), self.radio_station_name.clone())
        }
    }

    /// Refresh the sidebar-bottom now-playing card from the current track (or a
    /// radio stream). Hidden when nothing is loaded.
    pub(super) fn sync_now_playing_card(&self) {
        if self.is_stream {
            if self.radio_station_name.is_empty() {
                self.np_box.set_visible(false);
                return;
            }
            self.np_box.set_visible(true);
            let (title, source) = self.radio_labels();
            self.np_title.set_label(&title);
            self.np_artist.set_label(&source);
            self.np_album.set_visible(false);
            match &self.radio_station_icon {
                Some(icon) => self.np_art.set_paintable(Some(icon)),
                None => self
                    .np_art
                    .set_icon_name(Some(big_player_ui::radio_panel::RADIO_ICON)),
            }
            return;
        }
        let Some(track) = self.loaded_track() else {
            self.np_box.set_visible(false);
            return;
        };
        self.np_box.set_visible(true);
        self.np_title.set_label(&track.display_title());
        self.np_artist.set_label(track.display_artist());
        let album = track.album.clone().unwrap_or_default();
        self.np_album.set_label(&album);
        self.np_album.set_visible(!album.is_empty());
    }

    /// The top-level window (resolved via a mounted child widget).
    pub(super) fn window(&self) -> Option<gtk::Window> {
        self.playback_bar
            .widget()
            .root()
            .and_downcast::<gtk::Window>()
    }

    /// Parent for feedback raised by a playlist-library action. That library is
    /// its own modal `adw::Window`, so an alert parented to the main window is
    /// created and announced but stays underneath it, unseen and undismissable.
    pub(super) fn playlist_library_parent(&self) -> Option<gtk::Window> {
        let library = self.playlist_library_dialog.widget();
        if library.is_visible() {
            return Some(library.clone().upcast());
        }
        self.window()
    }

    /// Bundled illustration loader (audio-player gresource path).
    pub(super) fn illustration(filename: &str) -> gtk::Image {
        big_media_runtime::resources::illustration(
            "/br/com/biglinux/AudioPlayer/illustrations/",
            filename,
        )
    }

    /// "Play on a TV": hand the current track, at its current position, to a
    /// Chromecast or DLNA TV, pausing it here once the TV plays.
    pub(super) fn show_tv_dialog(&self) {
        use crate::cast::daemon::{PlaybackStart, TvTracks};
        use big_media_runtime::cast::tv::{TvMedia, present_tv_dialog};
        let Some(win) = self.window() else {
            return;
        };
        let mpv = self.mpv.clone();
        let current = mpv.clone();
        let file = self.current_file.clone();
        let media = move || {
            (!file.is_empty()).then(|| TvMedia {
                source: file.clone(),
                title: current
                    .as_ref()
                    .and_then(|mpv| mpv.get_media_title())
                    .unwrap_or_default(),
                audio: true,
                format: current.as_ref().map_or_default(|mpv| mpv.get_file_format()),
                start: current
                    .as_deref()
                    .map_or_else(PlaybackStart::default, PlaybackStart::from_player),
                // Sound has no subtitle to draw: a lyrics file mpv loads
                // beside a song is not one for the TV.
                tracks: TvTracks::default(),
                subtitle_style: glib::VariantDict::new(None).end(),
            })
        };
        present_tv_dialog(&win, &self.tv, &self.settings, media, move || {
            if let Some(mpv) = &mpv {
                mpv.pause();
            }
        });
    }

    /// Present the sleep-timer dialog: the active countdown (with cancel) when a
    /// timer is armed, otherwise the setup page (duration + on-expiry action).
    pub(super) fn show_sleep_timer(&self, sender: &ComponentSender<Self>) {
        use big_relm4_components::layout::dialog_page::BigDialogPage;

        let Some(win) = self.window() else {
            return;
        };
        let active = self.sleep_timer.is_armed();

        let dialog = big_gtk_kit::dialog::Dialog::builder(Some(&win))
            .title(i18n("Sleep Timer"))
            .content_width(600)
            .content_height(if active { 420 } else { 560 })
            .build();

        let cancel = sender.input_sender().clone();
        let start = sender.input_sender().clone();
        let dialog_ref = dialog.downgrade();
        let page = big_media_runtime::sleep_timer::sleep_timer_page(
            &self.sleep_timer,
            &self.settings,
            big_media_runtime::sleep_timer::SleepTimerArt {
                active: Some(Self::illustration("sleep_timer.svg").upcast()),
                setup: [
                    Some(Self::illustration("sleep_timer.svg").upcast()),
                    Some(Self::illustration("timer_clock.svg").upcast()),
                    Some(Self::illustration("sleep_action.svg").upcast()),
                ],
                icon_sizes: (80, 72),
            },
            &win,
            move || {
                let _ = cancel.send(AudioShellInput::SleepTimerCancel);
            },
            move |minutes, action| {
                let _ = start.send(AudioShellInput::SleepTimerStart { minutes, action });
            },
            move || {
                if let Some(dialog) = dialog_ref.upgrade() {
                    dialog.close();
                }
            },
        );

        let dialog_page = BigDialogPage::scrolled_clamped(560, 480);
        dialog_page.content().append(&page);
        dialog.set_child(Some(&dialog_page.into_root()));
        dialog.present();
    }

    /// Show the read-only track metadata dialog; the file itself is read in a
    /// worker, for it may sit on a slow or sleeping drive.
    pub(super) fn show_track_metadata_dialog(&self, track: &Track) {
        let Some(win) = self.window() else {
            return;
        };
        let labels = BigMediaFileMetadataDialogLabels::translated(i18n);
        let mut spec = BigMediaFileMetadataDialogSpec::new(
            // A stream's address may hold a login, and its query be one.
            if is_stream_uri(&track.file_path) {
                let address = track.file_path.split(['?', '#']).next().unwrap_or_default();
                big_media_engines::url::redact_url(address).into()
            } else {
                big_media_engines::url::media_path(&track.file_path).into_owned()
            },
            labels,
        )
        .duration_secs(track.duration_secs);
        spec.track_title = track.display_title().into_owned();
        track.display_artist().clone_into(&mut spec.artist);
        track.display_album().clone_into(&mut spec.album);
        let dialog = show_media_file_metadata_dialog(&win, spec);
        let path = track.file_path.clone();
        spawn_blocking_result(
            move || read_file_report(&path),
            move |report| dialog.show_report(&report),
        );
    }
}

/// What the file at `path` holds. A stream is not probed: its address, which
/// may hold a login, would show on ffprobe's command line.
fn read_file_report(path: &str) -> BigMediaFileReport {
    if big_media_engines::url::is_stream_uri(path) {
        return BigMediaFileReport::Stream;
    }
    let size = match std::fs::metadata(big_media_engines::url::media_path(path)) {
        Ok(file) => file.len(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return BigMediaFileReport::Missing;
        }
        Err(error) => {
            log::warn!("track information could not be read: {error}");
            return BigMediaFileReport::Unreadable { size: None };
        }
    };
    let never_cancelled = std::sync::atomic::AtomicBool::new(false);
    match big_media_data::media_probe::probe_json(path, &never_cancelled) {
        Ok(media_metadata) => BigMediaFileReport::Read {
            size,
            media_metadata,
        },
        Err(error) => {
            log::warn!("track information could not be read: {error}");
            BigMediaFileReport::Unreadable { size: Some(size) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BigMediaFileReport, read_file_report};

    #[test]
    fn track_info_tells_unread_files_apart() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name).to_str().unwrap().to_owned();
        std::fs::write(path("damaged.m4a"), b"no music here").unwrap();
        assert_eq!(
            read_file_report(&path("gone.flac")),
            BigMediaFileReport::Missing
        );
        assert_eq!(
            read_file_report(&path("damaged.m4a")),
            BigMediaFileReport::Unreadable { size: Some(13) }
        );
        assert_eq!(
            read_file_report("https://feed.test/show.mp3?token=secret"),
            BigMediaFileReport::Stream
        );
    }
}
