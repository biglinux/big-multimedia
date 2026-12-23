use super::*;
use crate::audio::ui::playlist_panel::FoundMusic;
use big_media_components::media::files::is_audio_file;
use big_media_components::playlist_order::natural_path_cmp;
use std::sync::atomic::AtomicBool;

pub(super) struct TreeRequest {
    db: DbHandle,
    ticket: library_generation::LibraryTicket,
    grouping: LibraryGrouping,
    filter: String,
    age: Option<i64>,
}
fn start_tree(
    mailbox: library_generation::LatestMailbox<TreeRequest>,
    input: relm4::Sender<AudioShellInput>,
    request: TreeRequest,
) {
    let generation = request.ticket.value;
    glib::spawn_future_local(async move {
        let result = gio::spawn_blocking(move || {
            if !request.ticket.is_current() {
                return Ok(None);
            }
            let conn = request.db.lock().map_err(|_| "library lock failed")?;
            if !request.ticket.is_current() {
                return Ok(None);
            }
            let tree = library_query::try_build_library_tree_snapshot(
                &conn,
                &request.grouping,
                &request.filter,
                request.age,
            )?;
            let has_items = queries::get_library_track_count(&conn, "", None)
                .map_err(|_| "library count failed")?
                > 0;
            Ok::<_, &'static str>(request.ticket.is_current().then_some((tree, has_items)))
        })
        .await;
        match result {
            Ok(Ok(Some((data, has_items)))) => {
                let _ = input.send(AudioShellInput::LibraryTreeResolved {
                    generation,
                    data,
                    has_items,
                });
            }
            Ok(Ok(None)) => {} // stale: do not display empty results or an error
            _ => {
                let _ = input.send(AudioShellInput::LibraryTreeFailed { generation });
            }
        }
        if let Some(next) = mailbox.complete() {
            start_tree(mailbox, input, next);
        }
    });
}
impl AudioShell {
    /// The writer connection; without one, says why what was asked is not done.
    pub(super) fn writer(&self) -> Option<DbHandle> {
        if self.library_failed_to_open() {
            self.notify(&i18n(
                "This needs the music library, which could not be opened. Press Retry to try again.",
            ));
        } else if self.db.is_none() {
            self.notify(&i18n(
                "The music library is still opening. Try again in a moment.",
            ));
        }
        self.db.clone()
    }

    fn library_failed_to_open(&self) -> bool {
        self.db.is_none()
            && self.queue_persistence.status().phase == big_media_data::deferred::Phase::Failed
    }

    pub(super) fn reader(&self) -> Option<DbHandle> {
        self.db_read.clone().or_else(|| self.writer())
    }

    /// For reads that `QueueRestored` repeats once the database opens: `None`
    /// without a notice until it does.
    pub(super) fn deferred_reader(&self) -> Option<DbHandle> {
        self.db_read.clone().or_else(|| self.db.clone())
    }

    pub(super) fn rebuild_library_tree(&self, sender: &ComponentSender<Self>) {
        let Some(db) = self.deferred_reader() else {
            return;
        };
        let request = TreeRequest {
            db,
            ticket: self.library_generation.begin(),
            grouping: self.library_grouping.clone(),
            filter: self.library_filter.clone(),
            age: AgeFilter::from_index(self.library_age).seconds_ago(),
        };
        if let Some(request) = self.library_queries.submit(request) {
            start_tree(
                self.library_queries.clone(),
                sender.input_sender().clone(),
                request,
            );
        }
    }

    /// Delete a custom playlist, then refresh the manager dialog.
    pub(super) fn delete_playlist(&self, id: i64, sender: &ComponentSender<Self>) {
        let Some(db) = self.writer() else {
            return;
        };
        let input = sender.input_sender().clone();
        spawn_db_query(
            db,
            move |conn| queries::delete_playlist(conn, id).is_ok(),
            move |success| {
                let _ = input.send(AudioShellInput::PlaylistMutationFinished(success));
            },
        );
    }

    /// Resolve the existing playlists off-thread, then open the add-to-playlist
    /// picker (shared library dialog) for `track`.
    pub(super) fn request_add_to_playlist(&self, track: Track, sender: &ComponentSender<Self>) {
        let Some(db) = self.reader() else {
            return;
        };
        let input = sender.input_sender().clone();
        spawn_db_query(
            db,
            move |conn| {
                queries::get_all_playlists(conn).map(|playlists| {
                    playlists
                        .into_iter()
                        .map(|p| (p.id, p.name))
                        .collect::<Vec<_>>()
                })
            },
            move |playlists| match playlists {
                Ok(playlists) => {
                    let _ = input.send(AudioShellInput::AddToPlaylistResolved { track, playlists });
                }
                Err(_) => {
                    let _ = input.send(AudioShellInput::PlaylistReadFailed);
                }
            },
        );
    }

    /// Add one track atomically and report failures instead of silently losing the action.
    pub(super) fn add_track_to_playlist(
        &self,
        track_id: i64,
        playlist_id: i64,
        sender: &ComponentSender<Self>,
    ) {
        let Some(db) = self.writer() else {
            return;
        };
        let input = sender.input_sender().clone();
        spawn_db_query(
            db,
            move |conn| queries::add_track_to_playlist(conn, playlist_id, track_id).is_ok(),
            move |success| {
                let _ = input.send(AudioShellInput::PlaylistMutationFinished(success));
            },
        );
    }

    /// Create a new playlist seeded with one track, then refresh manager data.
    pub(super) fn create_playlist_with_track(
        &self,
        name: String,
        track_id: i64,
        sender: &ComponentSender<Self>,
    ) {
        self.save_tracks_as_playlist_db(name, vec![track_id], sender);
    }

    /// Create a playlist from a set of track ids, then refresh manager data.
    pub(super) fn save_tracks_as_playlist_db(
        &self,
        name: String,
        track_ids: Vec<i64>,
        sender: &ComponentSender<Self>,
    ) {
        let Some(db) = self.writer() else {
            return;
        };
        let input = sender.input_sender().clone();
        spawn_db_query(
            db,
            move |conn| queries::create_playlist_with_tracks(conn, &name, &track_ids).is_ok(),
            move |success| {
                let _ = input.send(AudioShellInput::PlaylistMutationFinished(success));
            },
        );
    }

    /// Resolve a browse-tree node to its tracks off-thread, then append them
    /// via `NodeTracksResolved`, playing the first when idle. `play_all`
    /// ignores the sidebar's search and age filter and plays at once, even over
    /// a radio station.
    pub(super) fn resolve_node_and_enqueue(
        &self,
        kind: u32,
        key: String,
        secondary: String,
        play_all: bool,
        sender: &ComponentSender<Self>,
    ) {
        let Some(db) = self.reader() else {
            return;
        };
        let node_kind = library_query::kind_from_u32(kind);
        let grouping = self.library_grouping.clone();
        let (filter, age) = if play_all {
            (String::new(), None)
        } else {
            (
                self.library_filter.clone(),
                AgeFilter::from_index(self.library_age).seconds_ago(),
            )
        };
        let input = sender.input_sender().clone();
        spawn_db_query(
            db,
            move |conn| {
                library_query::query_tracks_for_node(
                    conn, node_kind, &key, &secondary, &filter, age, &grouping,
                )
            },
            move |tracks| match tracks {
                Ok(tracks) => {
                    let _ = input.send(AudioShellInput::NodeTracksResolved {
                        tracks,
                        play_now: play_all,
                    });
                }
                Err(error) => {
                    log::warn!("library tracks could not be read: {error}");
                    let _ = input.send(AudioShellInput::Notify(i18n(
                        "The library could not be read. The queue was not changed.",
                    )));
                }
            },
        );
    }

    /// Resolve dropped/opened paths off-thread and insert them via
    /// `DroppedResolved` (the async result can't borrow `self`): a library
    /// track as the library holds it, another file as an external track whose
    /// tags load after it is queued. Without a library every file is one.
    pub(super) fn resolve_and_insert(
        &self,
        insert_pos: usize,
        paths: Vec<String>,
        sender: &ComponentSender<Self>,
    ) {
        let db = if self.library_failed_to_open() {
            None
        } else if let Some(db) = self.writer() {
            Some(db)
        } else {
            return;
        };
        let sender = sender.clone();
        // Folders and playlists are read before the library lock is taken.
        spawn_blocking_result(
            move || expand_paths(paths),
            move |expanded| {
                let notice = expanded.notice();
                let files = expanded.files;
                let insert = move |tracks| insert_resolved(insert_pos, tracks, notice, &sender);
                match db {
                    Some(db) => spawn_db_query(db, move |conn| tracks_for(conn, files), insert),
                    None => insert(Ok(files
                        .into_iter()
                        .map(Track::new_external_path)
                        .collect())),
                }
            },
        );
    }
}

/// The library track of each of `files`, or an external one.
fn tracks_for(
    conn: &rusqlite::Connection,
    files: Vec<String>,
) -> big_media_runtime::Result<Vec<Track>> {
    let mut tracks = Vec::with_capacity(files.len());
    for path in files {
        let track = queries::get_track_by_path(conn, &path)?;
        tracks.push(track.unwrap_or_else(|| Track::new_external_path(path)));
    }
    Ok(tracks)
}

fn insert_resolved(
    insert_pos: usize,
    tracks: big_media_runtime::Result<Vec<Track>>,
    notice: Option<String>,
    sender: &ComponentSender<AudioShell>,
) {
    let tracks = match tracks {
        Ok(tracks) => tracks,
        Err(error) => {
            log::warn!("library tracks could not be read: {error}");
            let _ = sender.input_sender().send(AudioShellInput::Notify(i18n(
                "The library could not be read. The queue was not changed.",
            )));
            return;
        }
    };
    if let Some(notice) = notice {
        let _ = sender.input_sender().send(AudioShellInput::Notify(notice));
    }
    if tracks.is_empty() {
        return;
    }
    let external: Vec<String> = tracks
        .iter()
        .filter(|track| track.id == 0)
        .map(|track| track.file_path.clone())
        .collect();
    let queued = sender
        .input_sender()
        .send(AudioShellInput::DroppedResolved { insert_pos, tracks })
        .is_ok();
    if queued && !external.is_empty() {
        AudioShell::load_external_metadata(external, sender);
    }
}

/// What a drop or an open names, read off the main loop.
#[derive(Debug, Default, PartialEq)]
struct ExpandedPaths {
    /// The files to queue, in the order named.
    files: Vec<String>,
    /// Names of the folders that hold no audio file.
    empty_folders: Vec<String>,
    /// Name of the first folder the walk could not read to the end.
    unreadable_folder: Option<String>,
    /// A playlist could not be read.
    playlist_failed: bool,
    /// A playlist listed more entries than were kept.
    truncated: bool,
    /// Playlist entries left out as neither a stream nor a usable file.
    skipped: usize,
}

impl ExpandedPaths {
    /// What the person is told about the paths that added nothing or only part.
    fn notice(&self) -> Option<String> {
        if self.playlist_failed {
            return Some(i18n(
                "The playlist could not be read safely. Check its format and permissions.",
            ));
        }
        if let Some(folder) = &self.unreadable_folder {
            return Some(
                i18n("“{folder}” could not be read in full. Check its permissions.")
                    .replace("{folder}", folder),
            );
        }
        match self.empty_folders.as_slice() {
            [] => left_out_notice(self.truncated, self.skipped),
            [folder] => Some(i18n("No songs in “{folder}”").replace("{folder}", folder)),
            folders => Some(
                ni18n(
                    "No songs in {count} folder",
                    "No songs in {count} folders",
                    folders.len() as u64,
                )
                .replace("{count}", &folders.len().to_string()),
            ),
        }
    }
}

impl AudioShell {
    /// Count the audio files in the person's music folder off the main loop,
    /// for the first-run welcome to offer it.
    pub(super) fn read_music_folder(sender: &ComponentSender<Self>) {
        let input = sender.input_sender().clone();
        spawn_blocking_result(
            || {
                let folder = super::sources::music_dir()?;
                // xdg-user-dirs names the home folder when ~/Music is gone:
                // offering it would import every sound under hidden folders.
                if !folder.is_dir()
                    || folder.parent().is_none()
                    || big_os_kit::settings::home_dir() == Some(folder.clone())
                {
                    return None;
                }
                let mut songs = 0_u64;
                let walked = crate::library::scanner::visit_audio_files_cancellable(
                    &big_media_engines::url::path_text(&folder),
                    &AtomicBool::new(false),
                    |_| {
                        songs += 1;
                        Ok(())
                    },
                );
                if let Err(error) = walked {
                    log::warn!("the music folder was read in part: {error}");
                }
                (songs > 0).then_some(FoundMusic { folder, songs })
            },
            move |found| {
                let _ = input.send(AudioShellInput::MusicFolderRead(found));
            },
        );
    }
}

/// `paths` with each folder replaced by the audio files under it, in natural
/// order, by the walk the library scan uses, and each playlist by its
/// entries. Another file is kept only when it is audio.
fn expand_paths(paths: Vec<String>) -> ExpandedPaths {
    let mut expanded = ExpandedPaths::default();
    for path in paths {
        if crate::media::playlist::is_playlist_file(&path) {
            match crate::media::playlist::parse_playlist_file(&big_media_engines::url::media_path(
                &path,
            )) {
                Ok(list) => {
                    expanded.truncated |= list.truncated;
                    expanded.skipped += list.skipped;
                    expanded.files.extend(list.entries);
                }
                Err(error) => {
                    log::warn!("the playlist could not be read: {error}");
                    expanded.playlist_failed = true;
                }
            }
            continue;
        }
        if !big_media_engines::url::media_path(&path).is_dir() {
            if is_audio_file(&path) {
                expanded.files.push(path);
            }
            continue;
        }
        let files = &mut expanded.files;
        let start = files.len();
        let walked = crate::library::scanner::visit_audio_files_cancellable(
            &path,
            &AtomicBool::new(false),
            |file| {
                files.push(big_media_engines::url::path_text(file).into_owned());
                Ok(())
            },
        );
        files[start..].sort_by(|a, b| natural_path_cmp(a, b));
        let found_none = files.len() == start;
        let name = || {
            big_media_engines::url::media_path(&path)
                .file_name()
                .map_or_else(|| path.clone(), |name| name.to_string_lossy().into_owned())
        };
        match walked {
            Ok(unreadable) if unreadable.is_empty() => {
                if found_none {
                    expanded.empty_folders.push(name());
                }
            }
            Ok(unreadable) => {
                log::warn!("folders could not be read: {unreadable:?}");
                expanded.unreadable_folder.get_or_insert_with(name);
            }
            Err(error) => {
                log::warn!("the folder was read in part: {error}");
                expanded.unreadable_folder.get_or_insert_with(name);
            }
        }
    }
    expanded
}

#[cfg(test)]
mod tests {
    use super::{ExpandedPaths, expand_paths};
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn drop_paths_expand_in_order() -> std::io::Result<()> {
        let root = tempfile::tempdir()?;
        let album = root.path().join("album");
        fs::create_dir_all(album.join("zz"))?;
        fs::create_dir(root.path().join("scans"))?;
        let locked = root.path().join("locked");
        fs::create_dir(&locked)?;
        fs::write(locked.join("hidden.ogg"), [])?;
        for name in [
            "album/track 10.ogg",
            "album/track 2.ogg",
            "album/cover.jpg",
            "album/zz/inner.mp3",
            "scans/cover.jpg",
        ] {
            fs::write(root.path().join(name), [])?;
        }
        let list = root.path().join("list.m3u");
        fs::write(
            &list,
            "#EXTM3U\nalbum/zz/inner.mp3\nhttps://radio.example/live\n",
        )?;
        let text = |path: &std::path::Path| path.to_str().expect("UTF-8 path").to_owned();
        let album = text(&album);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000))?;

        let expanded = expand_paths(vec![
            "/nonexistent/song.flac".to_owned(),
            "/nonexistent/notes.txt".to_owned(),
            album.clone(),
            text(&root.path().join("scans")),
            text(&locked),
            text(&list),
            text(&root.path().join("missing.m3u")),
        ]);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755))?;

        let expected = ExpandedPaths {
            files: vec![
                "/nonexistent/song.flac".to_owned(),
                format!("{album}/track 2.ogg"),
                format!("{album}/track 10.ogg"),
                format!("{album}/zz/inner.mp3"),
                format!("{album}/zz/inner.mp3"),
                "https://radio.example/live".to_owned(),
            ],
            empty_folders: vec!["scans".to_owned()],
            unreadable_folder: Some("locked".to_owned()),
            playlist_failed: true,
            truncated: false,
            skipped: 0,
        };
        assert_eq!(expanded, expected);
        Ok(())
    }
}
