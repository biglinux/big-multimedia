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
                match result {
                    Ok(restored) => self.restore_queue(restored, &sender),
                    Err(detail) => self.queue_persistence.open_failed(detail),
                }
                self.playlist.emit(PlaylistPanelInput::QueueRestored);
                if first_load {
                    self.resolve_next_open(&sender);
                }
            }
            AudioShellInput::RetryQueueSave => {
                self.queue_persistence.load(&sender);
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
                if is_current_generation(r#gen, self.now_playing_gen) {
                    if lyrics_text_is_meaningful(text.as_deref()) {
                        self.lyrics
                            .emit(LyricsPanelInput::SetText(text.unwrap_or_default()));
                    } else {
                        self.lyrics
                            .emit(LyricsPanelInput::SetState(LyricsState::Empty));
                    }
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
            AudioShellInput::LibraryScanFinished { control, report } => {
                let current = self
                    .scan_slot
                    .0
                    .borrow()
                    .as_ref()
                    .is_some_and(|active| Arc::ptr_eq(active, &control));
                if current {
                    self.scan_slot.0.borrow_mut().take();
                }
                self.rebuild_library_tree(&sender);
                // An import changes which tracks a playlist can offer, so the
                // open dialog goes stale exactly as it does after `ScanFinished`.
                self.refresh_playlist_dialog_entries(&sender);
                // A clean import shows in the library itself, so it clears the
                // "Scanning" line; the bar keeps a short line for a scan that
                // did not end well.
                let status = if report.cancelled {
                    i18n("Scan cancelled")
                } else if report.failed {
                    i18n("Scan incomplete")
                } else {
                    String::new()
                };
                self.set_bar_status(status);
            }
            AudioShellInput::ScanFinished(complete) => {
                let status = if complete {
                    String::new()
                } else {
                    i18n(
                        "The operation was incomplete. Imported tracks were kept; check the folder and try again.",
                    )
                };
                self.set_bar_status(status);
                self.rebuild_library_tree(&sender);
                self.refresh_playlist_dialog_entries(&sender);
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
                    drop_insert_base(insert_pos, self.queue.len())
                };
                for (offset, track) in tracks.into_iter().enumerate() {
                    self.queue.insert_at(drop_insert_index(base, offset), track);
                }
                // When idle, start at the first inserted track (not the queue
                // tail, which `play_if_idle` would pick).
                if should_start_playback_on_drop(self.is_playing, self.current_file.is_empty()) {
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
                    self.set_bar_status(i18n(
                        "The library could not be read. Previous results were kept; try searching again.",
                    ));
                }
            }
            AudioShellInput::LibraryTreeResolved {
                generation,
                data,
                has_items,
            } => {
                if self.library_generation.is_current(generation) {
                    self.library.emit(LibraryPanelInput::SetLibraryTree {
                        tree: data,
                        has_items,
                    });
                    self.playlist
                        .emit(PlaylistPanelInput::SetLibraryHasItems(has_items));
                    // Counted once, for the welcome an empty library and an
                    // empty queue show; the saved queue is restored by now.
                    if !has_items && self.queue.is_empty() && !self.music_folder_read {
                        self.music_folder_read = true;
                        Self::read_music_folder(&sender);
                    }
                }
            }
            AudioShellInput::MusicFolderRead(found) => {
                self.playlist.emit(PlaylistPanelInput::SetFoundMusic(found));
            }
            AudioShellInput::PlaylistMutationFinished(success) => {
                if success {
                    self.refresh_playlist_dialog_entries(&sender);
                } else {
                    self.notify(&i18n(
                        "The playlist could not be changed. Your previous playlist was kept.",
                    ));
                }
            }
            AudioShellInput::PlaylistReadFailed => {
                self.notify(&i18n("Playlists could not be opened. Please try again."));
            }
            AudioShellInput::RefreshPlaylists => {
                self.refresh_playlist_dialog_entries(&sender);
            }
            AudioShellInput::AddToPlaylistResolved { track, playlists } => {
                self.library
                    .emit(LibraryPanelInput::ShowAddToPlaylistPicker { track, playlists });
            }
            AudioShellInput::TagsWritten { track_id, fields } => {
                self.apply_written_tags(track_id, &fields);
                self.rebuild_library_tree(&sender);
            }
            AudioShellInput::MusicBrainzLookupResolved { track_id, metadata } => {
                self.library
                    .emit(LibraryPanelInput::MusicBrainzLookupResolved { track_id, metadata });
            }
            AudioShellInput::ImportPaths(paths) => {
                self.resolve_and_insert(self.queue.len(), paths, &sender);
            }
            AudioShellInput::OpenPaths(paths) => self.open_paths(paths, &sender),
            AudioShellInput::OpenPathsResolved {
                generation,
                paths,
                failed,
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
                } else if let Some(notice) = left_out_notice(truncated, skipped) {
                    self.notify(&notice);
                }
                self.append_open_paths(paths, &sender);
                self.resolve_next_open(&sender);
            }
            AudioShellInput::ExternalMetadataResolved(tracks) => {
                self.resolve_external_metadata(tracks, &sender);
            }
            AudioShellInput::ShowEqualizer => {
                if let Some(win) = self.window() {
                    let dialog = big_media_runtime::audio_effects::create_equalizer_dialog(
                        &self.settings,
                        self.mpv.clone(),
                        None,
                    );
                    dialog.set_transient_for(Some(&win));
                    dialog.present();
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
                self.refresh_playlist_dialog_entries(&sender);
            }
            AudioShellInput::ManagePlaylistsResolved(entries) => {
                self.playlist_library_dialog
                    .emit(PlaylistLibraryDialogInput::SetPlaylists(entries));
            }
            AudioShellInput::PlaylistLibraryDialog(out) => {
                self.handle_playlist_library_dialog(out, &sender);
            }
            AudioShellInput::PlaylistTracksForQueue(tracks) => {
                if should_replace_queue_with(tracks.len()) {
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
            AudioShellInput::PlaylistImported(result) => {
                let imported = |added: usize| {
                    ni18n(
                        "{count} track imported",
                        "{count} tracks imported",
                        added as u64,
                    )
                    .replace("{count}", &added.to_string())
                };
                match result {
                    Ok((added, false)) => self.notify(&imported(added)),
                    Ok((added, true)) => self.notify(&format!(
                        "{} {}",
                        imported(added),
                        left_out_notice(true, 0).unwrap_or_default()
                    )),
                    Err(error) => self.notify(&format!(
                        "{} {error}",
                        i18n(
                            "Playlist import was not fully completed. Previously confirmed imports were kept.",
                        )
                    )),
                }
                let _ = sender
                    .input_sender()
                    .send(AudioShellInput::RefreshPlaylists);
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
                if let Some(notice) = self.sleep_timer.tick(self.mpv.as_deref()) {
                    self.notify(&notice);
                }
            }
            AudioShellInput::Notify(message) => self.notify(&message),
            AudioShellInput::RadioReconnect { generation } => self.radio_reconnect(generation),
            AudioShellInput::Undo => self.undo_queue(&sender),
            AudioShellInput::Redo => self.redo_queue(&sender),
            AudioShellInput::SeekBy(seconds) => self.seek_by(seconds),
            AudioShellInput::ScrollToPlaying => self.sync_current_to_panels(),
            AudioShellInput::SelectAllInQueue => self.playlist.emit(PlaylistPanelInput::SelectAll),
            AudioShellInput::ToggleShuffleShortcut => {
                self.handle_playback(
                    AudioPlaybackBarOutput::ToggleShuffle(next_shuffle_state(self.queue.shuffle())),
                    &sender,
                );
            }
            AudioShellInput::MprisCommand(command) => self.handle_mpris_command(command, &sender),
            AudioShellInput::ArtResolved { r#gen, art } => {
                if is_current_generation(r#gen, self.now_playing_gen) {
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

/// Whether resolved lyrics text is worth showing (present and not blank).
fn lyrics_text_is_meaningful(text: Option<&str>) -> bool {
    text.is_some_and(|t| !t.trim().is_empty())
}

/// Clamp a drop insert position to the current queue length.
fn drop_insert_base(insert_pos: usize, queue_len: usize) -> usize {
    insert_pos.min(queue_len)
}

/// Start playback for a drop only when nothing is currently playing.
fn should_start_playback_on_drop(is_playing: bool, current_file_empty: bool) -> bool {
    !is_playing || current_file_empty
}

/// Guard a stale async result against the current now-playing generation.
fn is_current_generation(result_gen: u64, current_gen: u64) -> bool {
    result_gen == current_gen
}

/// Insert index for the `offset`-th track of a multi-track drop, starting at
/// the clamped `base` so the dropped run lands contiguously.
fn drop_insert_index(base: usize, offset: usize) -> usize {
    base + offset
}

/// Whether a `PlaylistTracksForQueue` message carries tracks worth replacing the
/// queue with (an empty resolution must leave the current queue untouched).
fn should_replace_queue_with(track_count: usize) -> bool {
    track_count > 0
}

/// Shuffle state after the toggle shortcut fires: the negation of the current
/// one.
fn next_shuffle_state(current_shuffle: bool) -> bool {
    !current_shuffle
}

#[cfg(test)]
mod tests {
    use super::{
        drop_insert_base, drop_insert_index, is_current_generation, lyrics_paned_position,
        lyrics_text_is_meaningful, next_shuffle_state, should_replace_queue_with,
        should_start_playback_on_drop,
    };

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

    #[test]
    fn lyrics_text_needs_non_blank_content() {
        assert!(lyrics_text_is_meaningful(Some("la la")));
        assert!(!lyrics_text_is_meaningful(Some("")));
        assert!(!lyrics_text_is_meaningful(Some("   \n\t ")));
        assert!(!lyrics_text_is_meaningful(None));
    }

    #[test]
    fn drop_insert_base_clamps_to_queue_len() {
        assert_eq!(drop_insert_base(0, 5), 0);
        assert_eq!(drop_insert_base(3, 5), 3);
        assert_eq!(drop_insert_base(5, 5), 5);
        assert_eq!(drop_insert_base(99, 5), 5);
        assert_eq!(drop_insert_base(1, 0), 0);
    }

    #[test]
    fn start_playback_on_drop_only_when_idle() {
        assert!(should_start_playback_on_drop(false, true));
        assert!(should_start_playback_on_drop(false, false)); // not playing
        assert!(should_start_playback_on_drop(true, true)); // no current file
        assert!(!should_start_playback_on_drop(true, false)); // actively playing
    }

    #[test]
    fn current_generation_matches_only_equal_gen() {
        assert!(is_current_generation(7, 7));
        assert!(!is_current_generation(6, 7));
        assert!(!is_current_generation(8, 7));
    }

    #[test]
    fn drop_insert_index_offsets_from_base() {
        assert_eq!(drop_insert_index(3, 0), 3);
        assert_eq!(drop_insert_index(3, 1), 4);
        assert_eq!(drop_insert_index(3, 2), 5);
        assert_eq!(drop_insert_index(0, 0), 0);
    }

    #[test]
    fn empty_resolution_keeps_queue() {
        assert!(!should_replace_queue_with(0));
        assert!(should_replace_queue_with(1));
        assert!(should_replace_queue_with(42));
    }

    #[test]
    fn shuffle_shortcut_negates_current_state() {
        assert!(next_shuffle_state(false));
        assert!(!next_shuffle_state(true));
    }
}
