//! What the window does for each message of `input.rs`: most lines call the
//! file that owns the subject.

use super::*;

impl AudioShell {
    pub(super) fn handle_shell_input(
        &mut self,
        message: AudioShellInput,
        sender: ComponentSender<Self>,
    ) {
        match message {
            AudioShellInput::QueueRestored(result) => {
                let first_load = !self.queue_ready;
                self.queue_ready = true;
                let library_open = result.is_ok() || self.db.is_some();
                match result {
                    Ok(restored) => {
                        // Asked once a retry reads the open library no better.
                        if restored.session.is_none()
                            && self.db.is_some()
                            && !self.queue_persistence.is_loaded()
                        {
                            self.offer_new_queue(&sender);
                        }
                        self.restore_queue(restored, &sender);
                    }
                    Err(detail) => self.queue_persistence.open_failed(detail),
                }
                self.playlist
                    .emit(QueuePanelInput::QueueRestored { library_open });
                self.library
                    .emit(LibraryPanelInput::SetLibraryOpen(library_open));
                if first_load {
                    self.resolve_next_open(&sender);
                }
            }
            AudioShellInput::RetryQueueSave => {
                self.queue_persistence.load(&sender);
            }
            AudioShellInput::StartNewQueue => {
                if let Some(db) = self.db.clone() {
                    self.queue_persistence.loaded(db, true);
                    self.save_queue_to_db();
                }
            }
            AudioShellInput::QueuedSongsImported(songs) => self.adopt_library_songs(songs),
            AudioShellInput::RecordsRemoved(ids) => {
                self.forget_records(&ids);
                self.rebuild_library_tree(&sender);
                self.refresh_playlist_dialog_entries(&sender);
            }
            AudioShellInput::ShowPreferences => {
                if let Some(window) = self.notice.widget().root().and_downcast::<gtk::Window>() {
                    let (taskbar_input, tray_input, volume_input, appearance_input) = (
                        sender.input_sender().clone(),
                        sender.input_sender().clone(),
                        sender.input_sender().clone(),
                        sender.input_sender().clone(),
                    );
                    crate::audio::preferences::show_preferences(
                        &window,
                        &self.settings,
                        self.mpv.as_ref(),
                        crate::audio::preferences::DesktopToggles {
                            taskbar_progress: Box::new(move |enabled| {
                                let _ = taskbar_input
                                    .send(AudioShellInput::TaskbarProgressChanged(enabled));
                            }),
                            tray_icon: Box::new(move |enabled| {
                                let _ = tray_input.send(AudioShellInput::TrayIconChanged(enabled));
                            }),
                        },
                        move || {
                            let _ = volume_input.send(AudioShellInput::VolumeMaxChanged);
                        },
                        move || {
                            let _ = appearance_input.send(AudioShellInput::AppearanceChanged);
                        },
                    );
                }
            }
            AudioShellInput::TaskbarProgressChanged(enabled) => {
                self.mpris.set_taskbar_progress(enabled);
            }
            AudioShellInput::TrayIconChanged(enabled) => self.set_tray_icon(enabled, &sender),
            AudioShellInput::VolumeMaxChanged => {
                let maximum = f64::from(self.settings.volume_max_percent());
                self.playback_bar
                    .emit(AudioPlaybackBarInput::SetMaxVolume(maximum));
            }
            AudioShellInput::Tray(command) => self.handle_tray_command(command, &sender),
            AudioShellInput::TracksDeletedFromStorage(ids) => {
                self.reconcile_deleted_tracks(ids, &sender);
            }
            AudioShellInput::Library(out) => self.handle_library(out, &sender),
            AudioShellInput::Playlist(out) => self.handle_playlist(out, &sender),
            AudioShellInput::Playback(out) => self.handle_playback(out, &sender),
            AudioShellInput::NoiseSettingsChanged => {
                if let Some(mpv) = &self.mpv
                    && self.settings.noise_strength() > 0.0
                {
                    big_media_runtime::audio_effects::apply_voice_change(&self.settings, mpv);
                }
            }
            AudioShellInput::Trim(out) => self.handle_trim(out),
            AudioShellInput::Files(out) => self.handle_files(out, &sender),
            AudioShellInput::Radio(out) => self.handle_radio(out, &sender),
            AudioShellInput::StationIconLoaded { url, icon } => {
                if self.is_stream && self.current_file == url {
                    self.radio_station_icon = Some(icon);
                    self.sync_now_playing_card();
                }
            }
            AudioShellInput::RadioRecordingPrepared {
                generation,
                source,
                path,
                result,
            } => {
                self.start_prepared_recording(generation, &source, path, result, &sender);
            }
            AudioShellInput::RadioRecordingFailed { generation } => {
                self.radio_recording_failed(generation);
            }
            AudioShellInput::Lyrics(LyricsPanelOutput::ExpandToggled(only_lyrics)) => {
                let pos = lyrics_paned_position(self.lyrics_paned.height(), only_lyrics);
                self.lyrics_paned.set_position(pos);
            }
            AudioShellInput::LyricsResolved { r#gen, text } => {
                if r#gen == self.now_playing_gen {
                    let text = text.filter(|text| !text.trim().is_empty());
                    self.lyrics.emit(text.map_or(
                        LyricsPanelInput::SetState(LyricsState::Empty),
                        LyricsPanelInput::SetText,
                    ));
                }
            }
            AudioShellInput::Podcast(out) => self.handle_podcast(out, &sender),
            AudioShellInput::PodcastFeedResolved { request, feed } => {
                self.podcast_feed_resolved(request, feed);
            }
            AudioShellInput::ViewTabChanged(name) => self.handle_tab_changed(&name, &sender),
            AudioShellInput::RadioStationsResolved(stations) => {
                self.radio.emit(RadioPanelInput::RefreshStations(stations));
            }
            AudioShellInput::FolderWatched { folder, saved } => {
                self.folder_watched(folder, saved, &sender);
            }
            AudioShellInput::LibraryScanFinished(control) => {
                self.library_scan_finished(&control, &sender);
            }
            AudioShellInput::Player(event) => self.handle_player_event(event, &sender),
            AudioShellInput::DroppedResolved { insert_pos, tracks } => {
                // A drop among podcast episodes goes to the end of the music
                // queue: the place it was dropped is in the other list.
                let left_podcasts = self.leave_podcast_mode();
                self.snapshot_queue();
                let base = if left_podcasts {
                    self.queue.len()
                } else {
                    insert_pos.min(self.queue.len())
                };
                for (offset, track) in tracks.into_iter().enumerate() {
                    self.queue.insert_at(base + offset, track);
                }
                // When idle, start at the first inserted track, not the queue tail.
                if self.is_idle() {
                    self.queue.jump_to(base);
                    self.play_current();
                }
                self.commit_queue();
            }
            AudioShellInput::NodeTracksResolved { tracks, play_now } => {
                self.enqueue_tracks(tracks, play_now);
            }
            AudioShellInput::RebuildLibraryTree => self.rebuild_library_tree(&sender),
            AudioShellInput::LibraryTreeFailed { generation } => {
                if self.library_generation.is_current(generation) {
                    self.set_bar_status(library_unread_text());
                }
            }
            AudioShellInput::LibraryTreeResolved {
                generation,
                data,
                has_items,
            } => {
                if self.library_generation.is_current(generation) {
                    if *self.bar_status.borrow() == library_unread_text() {
                        self.set_bar_status(String::new());
                    }
                    self.library.emit(LibraryPanelInput::SetLibraryTree {
                        tree: data,
                        has_items,
                    });
                    self.playlist
                        .emit(QueuePanelInput::SetLibraryHasItems(has_items));
                    // Counted once, for the welcome an empty library and an
                    // empty queue show; the saved queue is restored by now.
                    if !has_items && self.queue.is_empty() && !self.music_folder_read {
                        self.music_folder_read = true;
                        Self::read_music_folder(&sender);
                    }
                }
            }
            AudioShellInput::MusicFolderRead(found) => {
                self.playlist.emit(QueuePanelInput::SetFoundMusic(found));
            }
            AudioShellInput::SaveQueueAs(name) => self.save_queue_as_playlist(name, &sender),
            AudioShellInput::PlaylistChanged(message) => {
                self.tell_playlists(message);
                self.refresh_playlist_dialog_entries(&sender);
            }
            AudioShellInput::PlaylistReadFailed => {
                self.tell_playlists(Some(i18n(
                    "Playlists could not be opened. Please try again.",
                )));
            }
            AudioShellInput::AddToPlaylistResolved {
                track_ids,
                playlists,
            } => {
                self.library
                    .emit(LibraryPanelInput::ShowAddToPlaylistPicker {
                        track_ids,
                        playlists,
                    });
            }
            AudioShellInput::TagsWritten(track) => {
                self.apply_file_tags(vec![*track], &sender);
                self.rebuild_library_tree(&sender);
            }
            AudioShellInput::MusicBrainzLookupResolved { track_id, found } => {
                self.library
                    .emit(LibraryPanelInput::MusicBrainzLookupResolved { track_id, found });
            }
            AudioShellInput::OpenPaths(paths) => self.open_paths(paths, &sender),
            AudioShellInput::OpenPathsResolved {
                generation,
                items,
                failed,
                unreachable,
                truncated,
                skipped,
            } => {
                if generation != self.open_generation {
                    return;
                }
                self.pending_opens.pop_front();
                if failed {
                    self.notify(&i18n(
                        "The playlist could not be read safely. Check its format and permissions.",
                    ));
                } else if unreachable {
                    self.notify(&i18n(
                        "The playlist could not be opened from the internet. Check its address and your connection.",
                    ));
                } else if let Some(notice) = left_out_notice(truncated, skipped) {
                    self.notify(&notice);
                }
                self.append_opened(items, &sender);
                self.resolve_next_open(&sender);
            }
            AudioShellInput::ExternalMetadataResolved(tracks) => {
                self.resolve_external_metadata(tracks, &sender);
            }
            AudioShellInput::ShowEqualizer => {
                if let Some(win) = self.window() {
                    big_media_runtime::audio_effects::present_equalizer_dialog(
                        &win,
                        &self.settings,
                        self.mpv.clone(),
                    );
                }
            }
            AudioShellInput::ShowManageFolders => self.resolve_watch_folders(&sender),
            AudioShellInput::ManageFoldersResolved(folders) => {
                self.library
                    .emit(LibraryPanelInput::ShowManageFolders(folders));
            }
            AudioShellInput::ShowCast => self.show_tv_dialog(),
            AudioShellInput::TvChanged => self.on_tv_changed(),
            AudioShellInput::Tv(action) => self.on_tv_card(action),
            AudioShellInput::AppearanceChanged => {
                crate::audio::ui::theming::apply_appearance(
                    &self.settings,
                    &self.theme_slot,
                    &self.high_contrast_slot,
                );
                self.refresh_blur_art();
            }
            AudioShellInput::ShowManagePlaylists => {
                let dialog = self.playlist_library_dialog.widget();
                dialog.set_transient_for(self.window().as_ref());
                dialog.set_visible(true);
                dialog.present();
                self.tell_playlists(None);
                // Without the library the list stays empty: say why.
                if self.reader().is_some() {
                    self.refresh_playlist_dialog_entries(&sender);
                }
            }
            AudioShellInput::ManagePlaylistsResolved(entries) => {
                self.playlist_library_dialog
                    .emit(PlaylistLibraryDialogInput::SetPlaylists(entries));
            }
            AudioShellInput::PlaylistLibraryDialog(out) => {
                self.handle_playlist_library_dialog(out, &sender);
            }
            AudioShellInput::PlaylistTracksForQueue(tracks) => {
                if tracks.is_empty() {
                    self.tell_playlists(Some(i18n("This playlist has no songs yet.")));
                } else {
                    self.cancel_pending_opens();
                    self.leave_podcast_mode();
                    self.snapshot_queue();
                    self.queue.set_tracks(tracks);
                    self.queue.jump_to(0);
                    self.play_current();
                    self.commit_queue();
                }
            }
            AudioShellInput::ImportPlaylistFile { path, name } => {
                self.import_playlist_file(path, name, &sender);
            }
            AudioShellInput::ImportPlaylistFolder(folder) => {
                self.import_playlist_folder_db(folder, &sender);
            }
            AudioShellInput::ShowSleepTimer => self.show_sleep_timer(&sender),
            AudioShellInput::ConvertTrack => self.open_in_converter(&[]),
            AudioShellInput::ShowTrimExport => self.enter_trim_mode(),
            AudioShellInput::SleepTimerStart { minutes, action } => {
                let input = sender.input_sender().clone();
                self.sleep_timer
                    .start(minutes, action, self.mpv.as_deref(), move || {
                        let _ = input.send(AudioShellInput::SleepTick);
                    });
            }
            AudioShellInput::SleepTimerCancel => self.sleep_timer.cancel(self.mpv.as_deref()),
            AudioShellInput::SleepTick => {
                let input = sender.input_sender().clone();
                let cancel = move || {
                    let _ = input.send(AudioShellInput::SleepTimerCancel);
                };
                if self
                    .sleep_timer
                    .tick(self.mpv.as_deref(), &self.notice, cancel)
                {
                    self.tv.pause();
                }
            }
            AudioShellInput::Notify(message) => self.notify(&message),
            AudioShellInput::RadioReconnect { generation } => self.radio_reconnect(generation),
            AudioShellInput::Undo => self.undo_queue(&sender),
            AudioShellInput::Redo => self.redo_queue(&sender),
            AudioShellInput::SeekBy(seconds) => self.seek_by(seconds),
            AudioShellInput::ScrollToPlaying => self.sync_current_to_panels(),
            AudioShellInput::SelectAllInQueue => self.playlist.emit(QueuePanelInput::SelectAll),
            AudioShellInput::MoveSelectedInQueue { down } => {
                self.playlist.emit(QueuePanelInput::MoveSelected { down });
            }
            AudioShellInput::ToggleShuffleShortcut => {
                self.handle_playback(
                    AudioPlaybackBarOutput::ToggleShuffle(!self.queue.shuffle()),
                    &sender,
                );
                self.say_queue_order(if self.queue.shuffle() {
                    i18n("Shuffle on")
                } else {
                    i18n("Shuffle off")
                });
            }
            AudioShellInput::CycleRepeatShortcut => {
                self.handle_playback(AudioPlaybackBarOutput::CycleRepeat, &sender);
                self.say_queue_order(match self.queue.repeat() {
                    RepeatMode::None => i18n("Repeat off"),
                    RepeatMode::All => i18n("Repeat All"),
                    RepeatMode::One => i18n("Repeat One"),
                });
            }
            AudioShellInput::MprisCommand(command) => self.on_media_control(command, &sender),
            AudioShellInput::ArtResolved { r#gen, art } => {
                if r#gen == self.now_playing_gen {
                    self.apply_resolved_art(art);
                }
            }
        }
    }
}

/// Lyrics paned split position: full height when only-lyrics is requested, else
/// ~40% of the height with a 150px floor.
pub(super) fn lyrics_paned_position(height: i32, only_lyrics: bool) -> i32 {
    if only_lyrics {
        height
    } else {
        (f64::from(height) * 0.4).max(150.0) as i32
    }
}

fn library_unread_text() -> String {
    i18n("The library could not be read. Previous results were kept; try searching again.")
}

#[cfg(test)]
mod tests {
    use super::lyrics_paned_position;

    #[test]
    fn lyrics_position_full_height_when_only_lyrics() {
        assert_eq!(lyrics_paned_position(800, true), 800);
        assert_eq!(lyrics_paned_position(0, true), 0);
    }

    #[test]
    fn lyrics_split_is_40_percent_floored() {
        assert_eq!(lyrics_paned_position(800, false), 320); // 800 * 0.4
        assert_eq!(lyrics_paned_position(1000, false), 400);
        // Below the floor the 150px minimum wins (300 * 0.4 = 120 < 150).
        assert_eq!(lyrics_paned_position(300, false), 150);
        assert_eq!(lyrics_paned_position(0, false), 150);
    }
}
