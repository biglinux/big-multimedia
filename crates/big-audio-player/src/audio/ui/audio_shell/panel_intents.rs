use super::playlist_library_dialog_actions::{
    added_to_playlist_text, not_changed_text, not_created_text, saved_playlist_text,
};
use super::queue_state::{BesideQueue, remove_rows};
use super::*;

impl AudioShell {
    pub(super) fn handle_library(
        &mut self,
        out: LibraryPanelOutput,
        sender: &ComponentSender<Self>,
    ) {
        match out {
            LibraryPanelOutput::NodesChosen { nodes, play_now } => {
                let age = AgeFilter::from_index(self.library_age).seconds_ago();
                self.queue_nodes(nodes, self.library_filter.clone(), age, play_now, sender);
            }
            LibraryPanelOutput::GroupingChanged(grouping) => {
                self.settings
                    .put_string(keys::LIBRARY_GROUPING, &grouping.serialize());
                self.library_grouping = grouping;
                self.rebuild_library_tree(sender);
            }
            LibraryPanelOutput::AgeFilterChanged(index) => {
                self.library_age = index;
                self.rebuild_library_tree(sender);
            }
            LibraryPanelOutput::SearchTextChanged(text) => {
                self.library_filter = text;
                self.rebuild_library_tree(sender);
            }
            LibraryPanelOutput::RevealInFileManager(path) => {
                big_media_app::desktop::reveal_in_file_manager(
                    &big_media_engines::url::media_path(&path),
                );
            }
            LibraryPanelOutput::ShowAddToPlaylist(paths) => {
                self.request_add_to_playlist(paths, sender);
            }
            LibraryPanelOutput::AddTracksToPlaylist {
                track_ids,
                playlist_id,
                name,
            } => self.change_playlists(not_changed_text(), sender, move |conn| {
                let added = queries::add_tracks_to_playlist(conn, playlist_id, &track_ids)?;
                Ok(Some(added_to_playlist_text(&name, track_ids.len(), added)))
            }),
            LibraryPanelOutput::CreatePlaylistWithTracks { name, track_ids } => {
                self.change_playlists(not_created_text(), sender, move |conn| {
                    queries::create_playlist_with_tracks(conn, &name, &track_ids)?;
                    Ok(Some(saved_playlist_text(&name, track_ids.len())))
                });
            }
            LibraryPanelOutput::AddWatchFolder { path } => self.add_music_folder(&path, sender),
            LibraryPanelOutput::ReviewUnavailable => {
                if let Some(parent) = self.window()
                    && let Some(db) = self.writer()
                {
                    let input = sender.input_sender().clone();
                    let queue = self.queue_persistence.clone();
                    let removed = move |ids| {
                        let _ = input.send(AudioShellInput::RecordsRemoved(ids));
                    };
                    super::super::unavailable_dialog::show(&parent, db, removed, move || {
                        queue.unsaved()
                    });
                }
            }
            LibraryPanelOutput::ScanNow => self.scan_all_watch_folders(sender),
            LibraryPanelOutput::RemoveWatchFolder { id } => self.remove_watch_folder(id),
            LibraryPanelOutput::WriteTags {
                track_id,
                file_path,
                edits,
                outcome,
            } => self.write_tags(track_id, file_path, edits, outcome, sender),
            LibraryPanelOutput::MusicBrainzLookup(track) => {
                Self::lookup_musicbrainz(&track, sender);
            }
        }
    }

    /// Resolve a queue-panel intent. Pure queue mutations are handled here;
    /// playback, undo, DB, and file ops land in follow-up commits.
    pub(super) fn handle_playlist(
        &mut self,
        out: PlaylistPanelOutput,
        sender: &ComponentSender<Self>,
    ) {
        match out {
            PlaylistPanelOutput::JumpTo { index } => {
                self.queue.jump_to(index);
                self.play_current();
            }
            PlaylistPanelOutput::RemoveTracks { indices } => {
                self.snapshot_queue();
                let removed = remove_rows(&mut self.queue, indices);
                self.keep_loaded_beside(removed);
                self.commit_queue();
            }
            PlaylistPanelOutput::ReorderTrack { from, to } => {
                self.snapshot_queue();
                self.queue.move_track(from, to);
                self.commit_queue();
            }
            PlaylistPanelOutput::CommitOrder { order } => {
                let before = self.queue.tracks().to_vec();
                if self.queue.reorder(&order) {
                    self.history().snapshot(&before);
                    self.commit_queue();
                }
            }
            PlaylistPanelOutput::MoveRows {
                order,
                number,
                continues,
            } => {
                self.queue_moves = number;
                let before = self.queue.tracks().to_vec();
                if self.queue.reorder(&order) {
                    self.history().snapshot_step(&before, continues);
                    self.commit_queue();
                } else {
                    self.sync_queue_to_panels();
                }
            }
            PlaylistPanelOutput::ClearQueue => {
                self.cancel_pending_opens();
                self.snapshot_queue();
                let rows = (0..self.queue.len()).collect();
                let removed = remove_rows(&mut self.queue, rows);
                self.keep_loaded_beside(removed);
                self.commit_queue();
            }
            PlaylistPanelOutput::RemoveDuplicates => {
                let before = self.queue.tracks().to_vec();
                let removed = self.queue.remove_duplicates();
                self.snapshot_queue_change(&before);
                self.commit_queue();
                // A list that does not change would read as a button that failed.
                if removed == 0 {
                    self.set_bar_status(i18n("No song appears twice in the queue."));
                }
            }
            PlaylistPanelOutput::RateTrack { id, rating } => self.rate_track(id, rating),
            PlaylistPanelOutput::SaveQueueAsPlaylist => self.ask_queue_playlist_name(sender),
            PlaylistPanelOutput::PersistColumnLayout(spec) => {
                self.settings
                    .put_string(keys::PLAYLIST_COLUMN_WIDTHS, &spec);
            }
            PlaylistPanelOutput::ConvertTracks(paths) => {
                let files: Vec<_> = paths.iter().map(gio::File::for_commandline_arg).collect();
                super::export::open_converter(&files, &[]);
            }
            PlaylistPanelOutput::RevealInFileManager(path) => {
                big_media_app::desktop::reveal_in_file_manager(
                    &big_media_engines::url::media_path(&path),
                );
            }
            PlaylistPanelOutput::DeleteTracksFromStorage { tracks, permanent } => {
                Self::delete_tracks_from_storage(tracks, permanent, sender);
            }
            PlaylistPanelOutput::DropPaths { insert_pos, paths } => {
                self.resolve_and_insert(insert_pos, paths, sender);
            }
            PlaylistPanelOutput::AddMusicFolder(path) => self.add_music_folder(&path, sender),
            PlaylistPanelOutput::ShowTab(page) => self.view_stack.set_visible_child_name(page),
            PlaylistPanelOutput::WelcomeShown(shown) => {
                self.library.emit(LibraryPanelInput::SetWelcomeShown(shown));
            }
            // All of them, whatever the sidebar's search and age filter hide.
            PlaylistPanelOutput::PlayAll => self.queue_nodes(
                vec![LibraryTreeSelection::default()],
                String::new(),
                None,
                true,
                sender,
            ),
            PlaylistPanelOutput::OpenFiles(paths) => {
                self.resolve_and_insert(self.queue.len(), paths, sender);
            }
            PlaylistPanelOutput::ShowAddToPlaylistDialog(path) => {
                self.request_add_to_playlist(vec![path], sender);
            }
            PlaylistPanelOutput::ShowTrackInfo(track) => self.show_track_metadata_dialog(&track),
            PlaylistPanelOutput::DownloadEpisodes(episodes) => {
                self.download_episodes(episodes, sender);
            }
        }
    }

    /// Watch `folder` and scan it into the library, shown on the Music page.
    fn add_music_folder(&self, folder: &Path, sender: &ComponentSender<Self>) {
        self.view_stack.set_visible_child_name("music");
        self.scan_folder(
            big_media_engines::url::path_text(folder).into_owned(),
            sender,
        );
    }

    /// Save the rating of a library track and set it on every copy the
    /// shell holds, which the queue panel is drawn from.
    fn rate_track(&mut self, id: i64, rating: i32) {
        // Opened files and episodes have no library row, and share their ids.
        if id <= 0 {
            return;
        }
        for track in self.queued_tracks_mut().filter(|track| track.id == id) {
            track.rating = rating;
        }
        // The panel drew the row pressed; the song can have others.
        if self.queue.tracks().iter().filter(|t| t.id == id).count() > 1 {
            self.sync_queue_to_panels();
        }
        self.music_history.update(|track| {
            (track.id == id).then(|| Track {
                rating,
                ..track.clone()
            })
        });
        let Some(db) = self.writer() else {
            return;
        };
        spawn_db_query(
            db,
            move |conn| {
                if let Err(e) = queries::update_track_rating(conn, id, rating) {
                    log::warn!("rating write failed for track {id}: {e}");
                }
            },
            |()| {},
        );
    }

    /// Write edited tags to the file, then mirror what it holds into the DB and,
    /// through `TagsWritten`, the queue and the tree. Closing waits for it.
    pub(super) fn write_tags(
        &self,
        track_id: i64,
        file_path: String,
        edits: Vec<(TagField, String)>,
        outcome: async_channel::Sender<Result<(), String>>,
        sender: &ComponentSender<Self>,
    ) {
        let Some(db) = self.writer() else {
            let _ = outcome.try_send(Err(tags_not_saved_text(None)));
            return;
        };
        let input = sender.input_sender().clone();
        let pending = big_media_data::background::track_operation();
        spawn_blocking_result(
            move || {
                let _pending = pending;
                crate::library::tags::write_tags(&file_path, &edits)?;
                let track = match crate::library::metadata::read_track_metadata(&file_path) {
                    Ok(track) => track,
                    Err(error) => {
                        log::warn!("written tags of track {track_id} not read back: {error}");
                        return Ok(None);
                    }
                };
                let conn = db.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                // The file already holds the new tags, so a failed mirror is no failed save.
                if let Err(error) = update_track_metadata(
                    &conn,
                    track_id,
                    TrackMetadataUpdate {
                        title: track.title.as_deref(),
                        artist: track.artist.as_deref(),
                        album: track.album.as_deref(),
                        album_artist: track.album_artist.as_deref(),
                        track_number: track.track_number,
                        disc_number: track.disc_number,
                        year: track.year,
                        genre: track.genre.as_deref(),
                    },
                ) {
                    log::warn!("tag DB mirror failed for track {track_id}: {error}");
                }
                Ok::<_, big_media_data::Error>(Some(track))
            },
            move |written| {
                let answer = match written {
                    Ok(track) => {
                        if let Some(track) = track {
                            let _ = input.send(AudioShellInput::TagsWritten(Box::new(track)));
                        }
                        Ok(())
                    }
                    Err(error) => {
                        log::warn!("tag write failed: {error}");
                        Err(tags_not_saved_text(Some(&error)))
                    }
                };
                // The editor was closed meanwhile: only a failure is still news.
                if let Err(unread) = outcome.try_send(answer)
                    && let Err(reason) = unread.into_inner()
                {
                    let _ = input.send(AudioShellInput::Notify(reason));
                }
            },
        );
    }

    /// Delete tracks from disk (trash or permanent), the queue, and the DB.
    pub(super) fn delete_tracks_from_storage(
        tracks: Vec<Track>,
        permanent: bool,
        sender: &ComponentSender<Self>,
    ) {
        // Delete (or trash) the files off the main loop: trashing many tracks,
        // or any track on a network mount, would otherwise freeze the UI for the
        // whole batch. Only the (id, path) pairs cross to the worker; the queue +
        // DB reconciliation happens back on the main thread, keyed by track id so
        // it stays correct even if the queue shifts during the deletes.
        let targets: Vec<(i64, String)> = tracks
            .into_iter()
            .map(|track| (track.id, track.file_path))
            .collect();
        let input = sender.input_sender().clone();
        spawn_blocking_result(
            move || delete_files(targets, permanent),
            move |(deleted, kept)| {
                if let Some(message) = kept_files_text(&kept) {
                    let _ = input.send(AudioShellInput::Notify(message));
                }
                let _ = input.send(AudioShellInput::TracksDeletedFromStorage(deleted));
            },
        );
    }

    /// Reconcile the queue + database after files were deleted off the main loop.
    pub(super) fn reconcile_deleted_tracks(
        &mut self,
        deleted: Vec<(i64, String)>,
        sender: &ComponentSender<Self>,
    ) {
        if deleted.is_empty() {
            return;
        }
        let before = self.queue.tracks().to_vec();
        let (ids, removed) = remove_deleted_files(&mut self.queue, &deleted);
        self.snapshot_queue_change(&before);
        self.keep_loaded_beside(removed);
        self.commit_queue();
        if ids.is_empty() {
            return;
        }
        // Delete every row in one connection lock (not N racing spawns), then
        // rebuild the library tree once the deletes commit so the removed tracks
        // leave the browse view. `spawn_db_query` runs on a pool, so ordering the
        // rebuild after the deletes requires chaining it off their completion.
        if let Some(db) = self.writer() {
            let input = sender.input_sender().clone();
            spawn_db_query(
                db,
                move |conn| {
                    for id in ids {
                        if let Err(e) = queries::delete_track(conn, id) {
                            log::warn!("deleting track {id} from the library failed: {e}");
                        }
                    }
                },
                move |()| {
                    let _ = input.send(AudioShellInput::RebuildLibraryTree);
                },
            );
        }
    }

    /// Download selected podcast episodes: a single episode prompts for a save
    /// path; multiple prompt for a destination folder. Each pick is fed to the
    /// self-driven download panel as an `Enqueue`.
    pub(super) fn download_episodes(
        &self,
        episodes: Vec<(String, String)>,
        sender: &ComponentSender<Self>,
    ) {
        let Some(window) = self.window() else {
            return;
        };
        let downloads = self.downloads.sender().clone();
        match episodes.as_slice() {
            [] => {}
            [(url, title)] => {
                let (url, title) = (url.clone(), title.clone());
                file_dialog::present(
                    Some(window.upcast_ref::<gtk::Window>()),
                    FileRequest::save_file(filename_from_url(&url, &title))
                        .titled(i18n("Save Episode"))
                        .accepting(i18n("Save")),
                    move |answer| {
                        let Some(dest) = file_dialog::local_path(answer) else {
                            return;
                        };
                        let _ = downloads.send(DownloadQueueInput::Enqueue { url, title, dest });
                    },
                );
            }
            _ => {
                let input = sender.input_sender().clone();
                file_dialog::present(
                    Some(window.upcast_ref::<gtk::Window>()),
                    FileRequest::select_folder().titled(i18n("Save Episodes")),
                    move |answer| {
                        let Some(dir) = file_dialog::local_path(answer) else {
                            return;
                        };
                        spawn_blocking_result(
                            move || {
                                let destinations = episode_destinations(&dir, &episodes);
                                (episodes, destinations)
                            },
                            move |(episodes, destinations)| match destinations {
                                Ok(destinations) => {
                                    for ((url, title), dest) in
                                        episodes.into_iter().zip(destinations)
                                    {
                                        let _ =
                                            downloads.send(DownloadQueueInput::EnqueueNoReplace {
                                                url,
                                                title,
                                                dest,
                                            });
                                    }
                                }
                                Err(e) => {
                                    log::warn!("choosing episode file names failed: {e}");
                                    let _ = input.send(AudioShellInput::Notify(i18n(
                                    "The episodes could not be saved in this folder. Check its permissions and try again.",
                                )));
                                }
                            },
                        );
                    },
                );
            }
        }
    }

    /// Resolve MusicBrainz metadata off-thread and push the result back into the
    /// currently open tag editor via `LibraryPanelInput`.
    pub(super) fn lookup_musicbrainz(track: &Track, sender: &ComponentSender<Self>) {
        let artist = track.display_artist().to_string();
        let title = track.display_title().to_string();
        let track_id = track.id;
        let input = sender.input_sender().clone();
        spawn_blocking_result(
            move || crate::library::musicbrainz::lookup_metadata(&artist, &title),
            move |found| {
                let _ = input.send(AudioShellInput::MusicBrainzLookupResolved { track_id, found });
            },
        );
    }
}

/// Delete each `(id, path)` file, or move it to the trash: those that went, and
/// the paths of those that stayed.
fn delete_files(files: Vec<(i64, String)>, permanent: bool) -> (Vec<(i64, String)>, Vec<String>) {
    let mut deleted = Vec::with_capacity(files.len());
    let mut kept = Vec::new();
    for (id, path) in files {
        let file = big_media_engines::url::media_path(&path);
        let removed = if permanent {
            std::fs::remove_file(&file).map_err(big_media_runtime::Error::from)
        } else {
            big_media_runtime::media::playlist::trash_file(&file)
        };
        match removed {
            Ok(()) => deleted.push((id, path)),
            Err(error) => {
                log::warn!("failed to delete from storage: {path}: {error}");
                kept.push(path);
            }
        }
    }
    (deleted, kept)
}

/// What the person is told about the files that could not be deleted.
fn kept_files_text(kept: &[String]) -> Option<String> {
    let name = big_media_engines::url::media_path(kept.first()?)
        .file_name()
        .map_or_default(|name| name.to_string_lossy().into_owned());
    Some(
        ni18n(
            "“{name}” could not be deleted. Check the permissions of its folder.",
            "{count} files could not be deleted, such as “{name}”. Check the permissions of their folders.",
            kept.len() as u64,
        )
        .replace("{count}", &kept.len().to_string())
        .replace("{name}", &name),
    )
}

/// Drops every queue entry whose file was deleted and returns the library ids to
/// forget, with the current entry if it went. Entries match by path, because
/// files opened from outside the library all share id 0.
fn remove_deleted_files(
    queue: &mut PlayQueue,
    deleted: &[(i64, String)],
) -> (Vec<i64>, Option<BesideQueue>) {
    let paths: std::collections::HashSet<&str> =
        deleted.iter().map(|(_, path)| path.as_str()).collect();
    let doomed: Vec<usize> = queue
        .tracks()
        .iter()
        .enumerate()
        .filter(|(_, track)| paths.contains(track.file_path.as_str()))
        .map(|(index, _)| index)
        .collect();
    let removed = remove_rows(queue, doomed);
    let ids = deleted
        .iter()
        .filter(|(id, _)| *id != 0)
        .map(|(id, _)| *id)
        .collect();
    (ids, removed)
}

/// One path in `dir` per episode that replaces neither an existing file nor
/// another episode of the batch, numbered ` (2)`, ` (3)` before the extension.
/// Leading dots are dropped, so a feed cannot name a hidden file.
fn episode_destinations(
    dir: &Path,
    episodes: &[(String, String)],
) -> std::io::Result<Vec<PathBuf>> {
    let mut destinations: Vec<PathBuf> = Vec::with_capacity(episodes.len());
    for (url, title) in episodes {
        let name = filename_from_url(url, title);
        let name = name.trim_start_matches('.');
        let mut dest = dir.join(name);
        let mut copy = 1;
        while destinations.contains(&dest) || std::fs::exists(&dest)? {
            copy += 1;
            let numbered = match name.rsplit_once('.') {
                Some((stem, extension)) => format!("{stem} ({copy}).{extension}"),
                None => format!("{name} ({copy})"),
            };
            dest = dir.join(numbered);
        }
        destinations.push(dest);
    }
    Ok(destinations)
}

/// That the tags were not saved, and why when a person can act on it.
fn tags_not_saved_text(error: Option<&big_media_data::Error>) -> String {
    use std::io::ErrorKind;
    let kind = match error {
        Some(big_media_data::Error::Io(error)) => Some(error.kind()),
        _ => None,
    };
    let kept = i18n("The tags could not be saved. The file was not changed.");
    let reason = match kind {
        Some(ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem) => {
            i18n("You do not have permission to change files in this folder.")
        }
        Some(ErrorKind::StorageFull | ErrorKind::QuotaExceeded) => {
            i18n("There is no space left to save this file.")
        }
        Some(ErrorKind::NotFound) => i18n("The file was not found."),
        _ => return kept,
    };
    format!("{kept} {reason}")
}

#[cfg(test)]
mod tests {
    use super::{delete_files, episode_destinations, kept_files_text, remove_deleted_files};
    use crate::db::models::Track;
    use crate::player::queue::PlayQueue;

    fn library_track(id: i64, path: &str) -> Track {
        let mut track = Track::new_external_path(path);
        track.id = id;
        track
    }

    fn paths(queue: &PlayQueue) -> Vec<&str> {
        queue
            .tracks()
            .iter()
            .map(|t| t.file_path.as_str())
            .collect()
    }

    #[test]
    fn deleting_external_file_keeps_others() {
        let mut queue = PlayQueue::new();
        queue.add_track(Track::new_external_path("/downloads/first.mp3"));
        queue.add_track(library_track(7, "/music/library.mp3"));
        queue.add_track(Track::new_external_path("/downloads/second.mp3"));

        let (ids, _) = remove_deleted_files(&mut queue, &[(0, "/downloads/first.mp3".to_string())]);

        assert_eq!(
            paths(&queue),
            ["/music/library.mp3", "/downloads/second.mp3"]
        );
        assert_eq!(ids, Vec::<i64>::new());
    }

    #[test]
    fn deleting_library_track_drops_every_copy() {
        let mut queue = PlayQueue::new();
        queue.add_track(library_track(7, "/music/library.mp3"));
        queue.add_track(Track::new_external_path("/downloads/first.mp3"));
        queue.add_track(library_track(7, "/music/library.mp3"));

        let (ids, _) = remove_deleted_files(&mut queue, &[(7, "/music/library.mp3".to_string())]);

        assert_eq!(paths(&queue), ["/downloads/first.mp3"]);
        assert_eq!(ids, [7]);
    }

    #[test]
    fn file_that_stays_is_named() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let locked = dir.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        let path = |file: std::path::PathBuf| file.to_str().unwrap().to_owned();
        let stays = path(locked.join("stays.mp3"));
        let goes = path(dir.path().join("goes.mp3"));
        for file in [&stays, &goes] {
            std::fs::write(file, b"x").unwrap();
        }
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
        let (deleted, kept) = delete_files(vec![(1, stays.clone()), (2, goes.clone())], true);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();

        assert_eq!(deleted, [(2, goes)]);
        assert_eq!(kept, [stays]);
        assert!(kept_files_text(&kept).unwrap().contains("“stays.mp3”"));
        assert_eq!(kept_files_text(&[]), None);
    }

    /// File names chosen in `dir` for episodes at `urls`.
    fn destination_names(dir: &std::path::Path, urls: &[&str]) -> Vec<String> {
        let episodes: Vec<(String, String)> = urls
            .iter()
            .map(|url| ((*url).to_string(), "Title".to_string()))
            .collect();
        episode_destinations(dir, &episodes)
            .unwrap()
            .iter()
            .map(|dest| {
                dest.strip_prefix(dir)
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .to_string()
            })
            .collect()
    }

    #[test]
    fn batch_download_never_replaces_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("show.mp3"), b"kept").unwrap();
        std::fs::write(dir.path().join("show (2).mp3"), b"kept").unwrap();

        let names = destination_names(
            dir.path(),
            &[
                "https://feed.test/a/show.mp3",
                "https://feed.test/b/show.mp3",
                "https://feed.test/other.ogg",
            ],
        );

        assert_eq!(names, ["show (3).mp3", "show (4).mp3", "other.ogg"]);
    }

    #[test]
    fn batch_download_refuses_hidden_names() {
        let dir = tempfile::tempdir().unwrap();

        let names = destination_names(
            dir.path(),
            &[
                "https://feed.test/.profile",
                "https://feed.test/..hidden.mp3",
            ],
        );

        assert_eq!(names, ["Title.mp3", "Title (2).mp3"]);
    }
}
