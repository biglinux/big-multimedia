use super::*;
use big_media_runtime::media::playlist_export::{
    playlist_export_message, playlist_save_request, show_playlist_export_result,
};

impl AudioShell {
    pub(super) fn refresh_playlist_dialog_entries(&self, sender: &ComponentSender<Self>) {
        let Some(db) = self.deferred_reader() else {
            return;
        };
        let input = sender.input_sender().clone();
        spawn_db_query(
            db,
            move |conn| {
                let playlists = queries::get_all_playlists(conn)?;
                playlists
                    .into_iter()
                    .map(|playlist| {
                        let (count, dur) = queries::get_playlist_stats(conn, playlist.id)?;
                        Ok((playlist.id, playlist.name, count, dur))
                    })
                    .collect::<big_media_runtime::Result<Vec<_>>>()
            },
            move |result| {
                let message = match result {
                    Ok(entries) => AudioShellInput::ManagePlaylistsResolved(entries),
                    Err(_) => AudioShellInput::PlaylistReadFailed,
                };
                let _ = input.send(message);
            },
        );
    }

    /// Resolve a playlist's tracks → replace the queue and play
    /// (`PlaylistTracksForQueue`). This is the dialog's "Load" action.
    pub(super) fn load_playlist_to_queue(&self, id: i64, sender: &ComponentSender<Self>) {
        let Some(db) = self.reader() else {
            return;
        };
        let input = sender.input_sender().clone();
        spawn_db_query(
            db,
            move |conn| queries::get_playlist_tracks(conn, id),
            move |result| {
                let message = match result {
                    Ok(tracks) => AudioShellInput::PlaylistTracksForQueue(tracks),
                    Err(_) => AudioShellInput::PlaylistReadFailed,
                };
                let _ = input.send(message);
            },
        );
    }

    /// Say what playlist work did where the person did it: in Manage Playlists
    /// while it is open, as it covers the main window.
    pub(super) fn tell_playlists(&self, message: Option<String>) {
        if self.playlist_library_dialog.widget().is_visible() {
            self.playlist_library_dialog
                .emit(PlaylistLibraryDialogInput::SetNotice(message));
        } else if let Some(message) = message {
            self.notify(&message);
        }
    }

    /// Run `change` on the library and say what it returns, or `failure`.
    pub(super) fn change_playlists(
        &self,
        failure: String,
        sender: &ComponentSender<Self>,
        change: impl FnOnce(&rusqlite::Connection) -> big_media_runtime::Result<Option<String>>
        + Send
        + 'static,
    ) {
        let Some(db) = self.writer() else {
            return;
        };
        let input = sender.input_sender().clone();
        spawn_db_query(db, change, move |changed| {
            let message = changed.unwrap_or_else(|error| {
                log::warn!("the playlists could not be changed: {error}");
                Some(failure)
            });
            let _ = input.send(AudioShellInput::PlaylistChanged(message));
        });
    }

    /// Ask the name of the playlist the queue is saved as.
    pub(super) fn ask_queue_playlist_name(&self, sender: &ComponentSender<Self>) {
        let Some(db) = self.writer() else {
            return;
        };
        let window = self
            .playlist_library_parent()
            .map(|window| window.downgrade());
        let input = sender.input_sender().clone();
        spawn_db_query(db, queries::get_all_playlists, move |playlists| {
            let Ok(playlists) = playlists else {
                let _ = input.send(AudioShellInput::PlaylistReadFailed);
                return;
            };
            let window = window.and_then(|window| window.upgrade());
            prompt_playlist_name(
                window.as_ref().map(AsRef::as_ref),
                &save_queue_prompt_spec(),
                playlists.into_iter().map(|p| p.name).collect(),
                move |name| {
                    let _ = input.send(AudioShellInput::PlaylistLibraryDialog(
                        PlaylistLibraryDialogOutput::SaveCurrent { name },
                    ));
                },
            );
        });
    }

    /// Create a playlist from the queue's songs the library holds, and say how
    /// many other entries it leaves out.
    fn save_queue_as_playlist(&self, name: String, sender: &ComponentSender<Self>) {
        let queued = self.queue.tracks().iter();
        let paths: Vec<String> = queued.map(|track| track.file_path.clone()).collect();
        self.change_playlists(not_created_text(), sender, move |conn| {
            save_listed_songs(conn, &name, paths).map(Some)
        });
    }

    /// Dispatch a playlist-dialog action: save current queue, load, rename,
    /// delete, export, or import. Mutations re-resolve the dialog list.
    pub(super) fn handle_playlist_library_dialog(
        &mut self,
        dialog_output: PlaylistLibraryDialogOutput,
        sender: &ComponentSender<Self>,
    ) {
        match dialog_output {
            // Mutations refresh the dialog via their completion → PlaylistChanged
            // (not immediately, which would read before the write commits).
            PlaylistLibraryDialogOutput::NameQueue => self.ask_queue_playlist_name(sender),
            PlaylistLibraryDialogOutput::SaveCurrent { name } => {
                self.save_queue_as_playlist(name, sender);
            }
            PlaylistLibraryDialogOutput::Load(id) => self.load_playlist_to_queue(id, sender),
            PlaylistLibraryDialogOutput::Rename { id, name } => {
                self.change_playlists(not_changed_text(), sender, move |conn| {
                    queries::rename_playlist(conn, id, &name).map(|()| None)
                });
            }
            PlaylistLibraryDialogOutput::Delete(id) => {
                self.change_playlists(not_changed_text(), sender, move |conn| {
                    queries::delete_playlist(conn, id).map(|()| None)
                });
            }
            PlaylistLibraryDialogOutput::Export(id) => self.export_playlist(id),
            PlaylistLibraryDialogOutput::Import => self.import_playlist(sender),
            PlaylistLibraryDialogOutput::ImportFolder => self.import_playlist_folder(sender),
            PlaylistLibraryDialogOutput::ExportAll => self.export_all_playlists(),
            PlaylistLibraryDialogOutput::GenerateLoad(kind) => {
                self.generate_smart_to_queue(&kind, sender);
            }
        }
    }

    /// Load a smart-generator preset's tracks into the queue and play.
    pub(super) fn generate_smart_to_queue(&self, kind: &str, sender: &ComponentSender<Self>) {
        let Some(db) = self.reader() else {
            return;
        };
        let kind = kind.to_string();
        let input = sender.input_sender().clone();
        spawn_db_query(
            db,
            move |conn| match kind.as_str() {
                "most-played" => queries::get_most_played(conn, 100),
                "recently-added" => queries::get_recently_added(conn, 100),
                "never-played" => queries::get_never_played(conn, 100),
                _ => Err(big_media_runtime::Error::invalid_argument(
                    "playlist",
                    "Unknown smart playlist",
                )),
            },
            move |result| {
                let message = match result {
                    Ok(tracks) => AudioShellInput::PlaylistTracksForQueue(tracks),
                    Err(_) => AudioShellInput::PlaylistReadFailed,
                };
                let _ = input.send(message);
            },
        );
    }

    /// Import every `.m3u`/`.m3u8`/`.pls` file in a chosen folder, each as a new
    /// playlist named after its file.
    pub(super) fn import_playlist_folder(&self, sender: &ComponentSender<Self>) {
        if self.writer().is_none() {
            return;
        }
        let input = sender.input_sender().clone();
        file_dialog::present(
            self.playlist_library_parent().as_ref(),
            FileRequest::select_folder().titled(i18n("Import Playlists Folder")),
            move |answer| {
                let Some(folder) = file_dialog::local_path(answer) else {
                    return;
                };
                let _ = input.send(AudioShellInput::ImportPlaylistFolder(folder));
            },
        );
    }

    /// Import one bounded file at a time; parse outside the DB lock. Each
    /// playlist is committed atomically, and later failure preserves prior ones.
    pub(super) fn import_playlist_folder_db(
        &self,
        folder: PathBuf,
        sender: &ComponentSender<Self>,
    ) {
        let Some(db) = self.writer() else {
            return;
        };
        let input = sender.input_sender().clone();
        crate::settings::acknowledged_task(
            false,
            move || {
                let mut paths = Vec::new();
                let unread = |error: std::io::Error| {
                    log::warn!("{} could not be read: {error}", folder.display());
                    std::io::Error::other(i18n("This folder could not be read to the end."))
                };
                for (index, entry) in std::fs::read_dir(&folder).map_err(unread)?.enumerate() {
                    if index >= 4096 {
                        return Err(std::io::Error::other(i18n(
                            "Too many entries in the chosen folder",
                        )));
                    }
                    let path = entry.map_err(unread)?.path();
                    if crate::media::playlist::is_playlist_file(&path.to_string_lossy()) {
                        paths.push(path);
                        if paths.len() > 100 {
                            return Err(std::io::Error::other(i18n(
                                "Choose at most 100 playlist files per import",
                            )));
                        }
                    }
                }
                paths.sort();
                let mut imported = ImportedPlaylists::default();
                for path in paths {
                    let name = imported_playlist_name(&path);
                    if import_one_playlist(&db, &path, &name, &mut imported).is_err() {
                        return Err(std::io::Error::other(format!(
                            "{}: {}",
                            i18n("Import stopped. Confirmed tracks were kept"),
                            imported.songs
                        )));
                    }
                }
                Ok(imported)
            },
            move |result| {
                let _ = input.send(AudioShellInput::PlaylistChanged(Some(import_text(result))));
            },
        );
    }

    /// Export private snapshots on the persistence worker. Publication never
    /// replaces an existing document; a partial set is reported and retained.
    pub(super) fn export_all_playlists(&self) {
        let Some(db) = self.reader() else {
            return;
        };
        let parent = self.playlist_library_parent();
        let weak_parent = parent.as_ref().map(glib::object::ObjectExt::downgrade);
        file_dialog::present(
            parent.as_ref(),
            FileRequest::select_folder().titled(i18n("Export All Playlists")),
            move |answer| {
                let Some(folder) = file_dialog::local_path(answer) else {
                    return;
                };
                crate::settings::acknowledged_task(
                    false,
                    move || export_playlists(&db, &folder),
                    move |result| {
                        let body = match result {
                            Ok(count) => format!("{}: {count}", i18n("Playlists exported")),
                            Err(error) => format!(
                                "{} {error}",
                                i18n(
                                    "Export was not fully completed. Published files were kept; choose an empty destination and try again.",
                                )
                            ),
                        };
                        show_playlist_export_result(weak_parent.as_ref(), &body);
                    },
                );
            },
        );
    }

    /// Export with an acknowledged disk task; read failures never become an
    /// empty successful playlist, and a chosen existing document stays intact.
    pub(super) fn export_playlist(&self, id: i64) {
        let Some(db) = self.reader() else {
            return;
        };
        let parent = self.playlist_library_parent();
        let weak_parent = parent.as_ref().map(glib::object::ObjectExt::downgrade);
        let request = playlist_save_request(i18n("Export Playlist"));
        let window = parent.as_ref();
        file_dialog::present(window, request, move |answer| {
            let Some(path) = file_dialog::local_path(answer) else {
                return;
            };
            crate::settings::acknowledged_task(
                false,
                move || {
                    let items = playlist_items(&db, id)?;
                    crate::media::playlist_scan::write_m3u(&path, &items)
                        .map_err(std::io::Error::other)
                },
                move |result| {
                    let text = playlist_export_message(result.is_ok());
                    show_playlist_export_result(weak_parent.as_ref(), &text);
                },
            );
        });
    }

    /// Import a playlist file → resolve its paths → save as a new playlist.
    pub(super) fn import_playlist(&self, sender: &ComponentSender<Self>) {
        if self.writer().is_none() {
            return;
        }
        let input = sender.input_sender().clone();
        file_dialog::present(
            self.playlist_library_parent().as_ref(),
            FileRequest::open_file()
                .titled(i18n("Import Playlist"))
                .offering_suffixes(i18n("Playlists"), PLAYLIST_EXTENSIONS),
            move |answer| {
                let Some(path) = file_dialog::local_path(answer) else {
                    return;
                };
                let name = imported_playlist_name(&path);
                let _ = input.send(AudioShellInput::ImportPlaylistFile { path, name });
            },
        );
    }

    /// Parse outside the database lock; report only an acknowledged transaction.
    pub(super) fn import_playlist_file(
        &self,
        path: PathBuf,
        name: String,
        sender: &ComponentSender<Self>,
    ) {
        let Some(db) = self.writer() else {
            return;
        };
        let input = sender.input_sender().clone();
        crate::settings::acknowledged_task(
            false,
            move || {
                let mut imported = ImportedPlaylists::default();
                import_one_playlist(&db, &path, &name, &mut imported)?;
                Ok(imported)
            },
            move |result| {
                let _ = input.send(AudioShellInput::PlaylistChanged(Some(import_text(result))));
            },
        );
    }
}

/// The playlist name for an imported file: its stem, with any invalid
/// UTF-8 replaced and control characters as spaces.
fn imported_playlist_name(path: &Path) -> String {
    path.file_stem().map_or_else(
        || i18n("Imported"),
        |stem| stem.to_string_lossy().replace(char::is_control, " "),
    )
}

/// What an import made, and what it left out.
#[derive(Debug, Default, PartialEq, Eq)]
struct ImportedPlaylists {
    names: Vec<String>,
    songs: usize,
    /// What the playlists list that is not in the library.
    left_out: ListedSongs,
    /// Entries that name nothing the player opens.
    skipped: usize,
    /// A playlist listed more entries than were read.
    truncated: bool,
}

fn import_text(result: std::io::Result<ImportedPlaylists>) -> String {
    let imported = match result {
        Ok(imported) => imported,
        Err(error) => {
            return sentences([
                Some(i18n(
                    "Playlist import was not fully completed. Previously confirmed imports were kept.",
                )),
                Some(error.to_string()),
            ]);
        }
    };
    let made = match imported.names.as_slice() {
        [] if imported.left_out != ListedSongs::default() => {
            return imported.left_out.nothing_to_list_text();
        }
        [] => i18n("No songs were found to import."),
        [name] => saved_playlist_text(name, imported.songs),
        names => i18n("Playlists imported: {playlists}. Songs in them: {songs}.")
            .replace("{playlists}", &names.len().to_string())
            .replace("{songs}", &imported.songs.to_string()),
    };
    sentences([
        Some(made),
        imported.left_out.left_out_text(),
        left_out_notice(imported.truncated, imported.skipped),
    ])
}

/// Which entries of a list a playlist can hold: the library's songs.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct ListedSongs {
    /// The library's track of each song.
    pub(super) ids: Vec<i64>,
    /// Files the library does not hold.
    files: usize,
    /// Stations and episodes, which no folder brings into the library.
    streams: usize,
}

/// Look up `paths` in the library, each once. By path: a file opened before
/// its folder was added has no library id, and a removed record leaves one
/// behind.
pub(super) fn listed_songs(
    conn: &rusqlite::Connection,
    paths: Vec<String>,
) -> big_media_runtime::Result<ListedSongs> {
    let mut songs = ListedSongs::default();
    let mut seen = std::collections::HashSet::new();
    for path in paths {
        if seen.contains(&path) {
            continue;
        }
        match queries::get_track_by_path(conn, &path)? {
            Some(track) => songs.ids.push(track.id),
            None if big_media_engines::url::is_stream_uri(&path) => songs.streams += 1,
            None => songs.files += 1,
        }
        seen.insert(path);
    }
    Ok(songs)
}

impl ListedSongs {
    /// Why no playlist can hold any of these.
    pub(super) fn nothing_to_list_text(&self) -> String {
        if self.files == 0 && self.streams > 0 {
            return i18n(
                "No playlist was changed: playlists hold songs from the library, \
                 not internet addresses.",
            );
        }
        i18n(
            "No playlist was changed: playlists hold only songs from the library. \
             Add their folder in Music Folders first.",
        )
    }

    fn left_out_text(&self) -> Option<String> {
        let files = (self.files > 0).then(|| {
            ni18n(
                "{count} file is not in the library and was left out. Add its folder in Music Folders to include it.",
                "{count} files are not in the library and were left out. Add their folders in Music Folders to include them.",
                self.files as u64,
            )
            .replace("{count}", &self.files.to_string())
        });
        let streams = (self.streams > 0).then(|| {
            ni18n(
                "{count} internet address was left out.",
                "{count} internet addresses were left out.",
                self.streams as u64,
            )
            .replace("{count}", &self.streams.to_string())
        });
        (self.files + self.streams > 0).then(|| sentences([files, streams]))
    }
}

/// Save the library's songs among `paths` as playlist `name`; returns what to
/// tell the person.
fn save_listed_songs(
    conn: &rusqlite::Connection,
    name: &str,
    paths: Vec<String>,
) -> big_media_runtime::Result<String> {
    let songs = listed_songs(conn, paths)?;
    if songs.ids.is_empty() {
        return Ok(songs.nothing_to_list_text());
    }
    queries::create_playlist_with_tracks(conn, name, &songs.ids)?;
    let saved = saved_playlist_text(name, songs.ids.len());
    Ok(sentences([Some(saved), songs.left_out_text()]))
}

pub(super) fn not_changed_text() -> String {
    i18n("The playlist could not be changed. Your previous playlist was kept.")
}

pub(super) fn not_created_text() -> String {
    i18n("The playlist could not be created.")
}

pub(super) fn saved_playlist_text(name: &str, songs: usize) -> String {
    ni18n(
        "“{name}” was saved with {count} song.",
        "“{name}” was saved with {count} songs.",
        songs as u64,
    )
    .replace("{count}", &songs.to_string())
    .replace("{name}", name)
}

/// What adding `asked` songs to playlist `name` did, `added` of them new to it.
pub(super) fn added_to_playlist_text(name: &str, asked: usize, added: usize) -> String {
    if added == 0 {
        return ni18n(
            "This song is already in “{name}”.",
            "These songs are already in “{name}”.",
            asked as u64,
        )
        .replace("{name}", name);
    }
    let said = ni18n(
        "{count} song was added to “{name}”.",
        "{count} songs were added to “{name}”.",
        added as u64,
    )
    .replace("{count}", &added.to_string())
    .replace("{name}", name);
    let known = asked - added;
    let known = (known > 0).then(|| {
        ni18n(
            "{count} song was already there.",
            "{count} songs were already there.",
            known as u64,
        )
        .replace("{count}", &known.to_string())
    });
    sentences([Some(said), known])
}

fn sentences<const N: usize>(parts: [Option<String>; N]) -> String {
    parts.into_iter().flatten().collect::<Vec<_>>().join(" ")
}

/// Most library tracks one import saves.
const MAX_IMPORTED_SONGS: usize = 100_000;

/// Save the library tracks `path` lists as playlist `name`, or that name
/// numbered when taken, and count it in `imported`.
fn import_one_playlist(
    db: &DbHandle,
    path: &Path,
    name: &str,
    imported: &mut ImportedPlaylists,
) -> std::io::Result<()> {
    let unavailable = |error: big_media_runtime::Error| {
        log::warn!("{} could not be imported: {error}", path.display());
        std::io::Error::other(i18n("Library unavailable"))
    };
    let list = crate::media::playlist::parse_playlist_file(path).map_err(|error| {
        log::warn!("{} could not be read: {error}", path.display());
        std::io::Error::other(i18n(
            "The playlist could not be read safely. Check its format and permissions.",
        ))
    })?;
    let paths: Vec<String> = list.entries.into_iter().map(|item| item.address).collect();
    if paths.len() > MAX_IMPORTED_SONGS - imported.songs {
        return Err(std::io::Error::other(i18n(
            "The batch import limit was reached. Split the playlists into smaller imports.",
        )));
    }
    let conn = lock_library(db)?;
    let songs = listed_songs(&conn, paths).map_err(unavailable)?;
    if !songs.ids.is_empty() {
        let name = queries::free_playlist_name(&conn, name).map_err(unavailable)?;
        queries::create_playlist_with_tracks(&conn, &name, &songs.ids).map_err(unavailable)?;
        imported.names.push(name);
        imported.songs += songs.ids.len();
    }
    imported.left_out.files += songs.files;
    imported.left_out.streams += songs.streams;
    imported.skipped += list.skipped;
    imported.truncated |= list.truncated;
    Ok(())
}

/// The library connection for playlist import and export. A short wait: a busy
/// library gives a retryable error instead of holding up every later save.
fn lock_library(db: &DbHandle) -> std::io::Result<std::sync::MutexGuard<'_, rusqlite::Connection>> {
    crate::db::lock_within(
        db,
        std::time::Duration::from_secs(2),
        &std::sync::atomic::AtomicBool::new(false),
    )
    .map_err(|_| std::io::Error::other(i18n("Library unavailable")))
}

/// Most playlists one "Export All" run writes.
const MAX_EXPORTED_PLAYLISTS: usize = 1000;

/// Write every playlist into `folder` as `<name>-<id>.m3u8` and return how many
/// were published. Stops at the first failure; files already written stay.
fn export_playlists(db: &DbHandle, folder: &Path) -> std::io::Result<usize> {
    let unread = |error: rusqlite::Error| {
        log::warn!("the playlists could not be read: {error}");
        std::io::Error::other(i18n("Library unavailable"))
    };
    let playlists = {
        let conn = lock_library(db)?;
        let mut statement = conn
            .prepare("SELECT id,name FROM playlists ORDER BY id LIMIT ?1")
            .map_err(unread)?;
        let rows = statement
            .query_map([MAX_EXPORTED_PLAYLISTS as i64 + 1], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(unread)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(unread)?
    };
    if playlists.len() > MAX_EXPORTED_PLAYLISTS {
        return Err(std::io::Error::other(i18n(
            "Too many playlists for one export",
        )));
    }
    let mut published = 0;
    for (id, name) in playlists {
        let name = big_media_app::files::sanitize_filename_stem_preserve_unicode(&name, "playlist");
        // The id keeps equal or equally sanitized names from colliding.
        let target = folder.join(format!("{name}-{id}.m3u8"));
        let written = playlist_items(db, id).and_then(|items| {
            crate::media::playlist_scan::write_m3u(&target, &items).map_err(std::io::Error::other)
        });
        if written.is_err() {
            return Err(std::io::Error::other(format!(
                "{}: {published}",
                i18n("Export stopped. Confirmed outputs were kept")
            )));
        }
        published += 1;
    }
    Ok(published)
}

fn playlist_items(db: &DbHandle, id: i64) -> std::io::Result<Vec<PlaylistItem>> {
    let conn = lock_library(db)?;
    let tracks = queries::get_playlist_tracks(&conn, id).map_err(std::io::Error::other)?;
    Ok(tracks.into_iter().map(playlist_item).collect())
}

/// `track` as other players name it in a list: its artist, then its title.
fn playlist_item(track: Track) -> PlaylistItem {
    PlaylistItem {
        title: match (track.artist, track.title) {
            (Some(artist), Some(title)) => Some(format!("{artist} - {title}")),
            (_, title) => title,
        },
        seconds: (track.duration_secs > 0.0).then_some(track.duration_secs),
        address: track.file_path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, mpsc};
    use std::time::Duration;

    #[test]
    fn imported_name_keeps_lossy_stem() {
        use std::os::unix::ffi::OsStrExt;
        let name =
            |bytes: &[u8]| imported_playlist_name(Path::new(std::ffi::OsStr::from_bytes(bytes)));
        assert_eq!(name(b"/music/Road Trip.m3u8"), "Road Trip");
        assert_eq!(name(b"/music/Caf\xe9.m3u"), "Caf\u{fffd}");
        assert_eq!(name(b"/"), i18n("Imported"));
    }

    #[test]
    fn import_says_what_it_left_out() {
        let root = tempfile::tempdir().expect("scratch folder");
        let folder = root.path();
        let conn = rusqlite::Connection::open_in_memory().expect("in-memory library");
        crate::db::schema::run_migrations(&conn).expect("schema");
        let db: DbHandle = Arc::new(Mutex::new(conn));
        let song = folder.join("in.flac");
        for file in ["in.flac", "out.flac"] {
            std::fs::write(folder.join(file), []).expect("song");
        }
        queries::insert_track(
            &db.lock().expect("library lock"),
            &Track::new_external_path(big_media_engines::url::path_text(&song)),
        )
        .expect("track");
        let list = folder.join("Mix.m3u");
        std::fs::write(&list, "in.flac\nout.flac\nin.flac\nfile://\n").expect("playlist");
        let outside = folder.join("Outside.m3u");
        std::fs::write(&outside, "out.flac\n").expect("playlist");

        let mut imported = ImportedPlaylists::default();
        for path in [&list, &list, &outside] {
            import_one_playlist(&db, path, &imported_playlist_name(path), &mut imported)
                .expect("import");
        }

        assert_eq!(imported.names, ["Mix", "Mix (2)"]);
        assert_eq!((imported.songs, imported.left_out.files), (2, 3));
        let nothing = ListedSongs::default().nothing_to_list_text();
        assert_ne!(import_text(Ok(imported)), nothing);
        let none = ImportedPlaylists {
            left_out: ListedSongs {
                files: 1,
                ..ListedSongs::default()
            },
            ..ImportedPlaylists::default()
        };
        assert_eq!(import_text(Ok(none)), nothing);
    }

    /// Guards: regression: a playlist is saved by what the library holds, not
    /// by the ids the queue remembers, and a station names no folder to add.
    #[test]
    fn songs_are_listed_by_their_file() {
        let conn = rusqlite::Connection::open_in_memory().expect("in-memory library");
        crate::db::schema::run_migrations(&conn).expect("schema");
        let library_song = |path: &str| {
            queries::insert_track(&conn, &Track::new_external_path(path)).expect("track")
        };
        let removed = library_song("/removed.flac");
        queries::delete_track(&conn, removed).expect("removed record");
        let added_later = library_song("/added-later.flac");
        let paths = [
            "/removed.flac",
            "/added-later.flac",
            "/added-later.flac",
            "/outside.flac",
            "https://radio.example/live",
        ];
        let listed = |paths: &[&str]| {
            let paths = paths.iter().map(|path| (*path).to_owned()).collect();
            listed_songs(&conn, paths).expect("library lookup")
        };
        let songs = listed(&paths);
        assert_eq!(
            songs,
            ListedSongs {
                ids: vec![added_later],
                files: 2,
                streams: 1,
            }
        );
        let stations = listed(&paths[4..]).nothing_to_list_text();
        assert_ne!(stations, listed(&paths[3..]).nothing_to_list_text());

        let paths = paths.map(str::to_owned).to_vec();
        save_listed_songs(&conn, "Mix", paths).expect("playlist");
        let saved = queries::get_all_playlists(&conn).expect("playlists");
        let tracks = queries::get_playlist_tracks(&conn, saved[0].id).expect("tracks");
        assert_eq!(tracks.len(), 1);
    }

    #[test]
    fn added_songs_are_told_from_known_ones() {
        let partly = added_to_playlist_text("Mix", 5, 3);
        assert!(partly.contains('3') && partly.contains('2'), "{partly}");
        assert!(!added_to_playlist_text("Mix", 5, 5).contains('0'));
        assert!(!added_to_playlist_text("Mix", 1, 0).contains('0'));
    }

    #[test]
    fn exports_give_up_on_a_busy_library() {
        let db: DbHandle = Arc::new(Mutex::new(
            rusqlite::Connection::open_in_memory().expect("in-memory library"),
        ));
        let _held = db.lock().expect("library lock");
        let (tx, rx) = mpsc::channel();
        let worker_db = db.clone();
        std::thread::spawn(move || {
            let one = playlist_items(&worker_db, 1).is_err();
            let all = export_playlists(&worker_db, Path::new("/nonexistent")).is_err();
            let _ = tx.send((one, all));
        });

        let failed = rx.recv_timeout(Duration::from_secs(10));

        assert_eq!(failed, Ok((true, true)));
    }
}
