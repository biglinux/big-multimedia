//! What the library holds of each kind the audio player's reset can forget,
//! and forgetting it.

use rusqlite::Connection;

/// One flag per kind of library content: in [`library_contents`] whether any
/// is stored, in [`delete_parts`] whether to delete it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LibraryParts {
    /// Music folders and the songs found in them, with their ratings and play
    /// counts.
    pub library: bool,
    /// Playlists and smart playlists.
    pub playlists: bool,
    /// Saved radio stations and their groups.
    pub stations: bool,
    /// The music and podcast queues.
    pub queue: bool,
    /// Play counts and when each song last played.
    pub play_history: bool,
}

/// Which kinds of content the library holds.
///
/// # Errors
///
/// SQLite refuses a query.
pub fn library_contents(conn: &Connection) -> crate::Result<LibraryParts> {
    let any = |sql: &str| -> crate::Result<bool> { Ok(conn.prepare(sql)?.exists([])?) };
    Ok(LibraryParts {
        // Songs a playlist holds outlive the library's reset, so they do not
        // count as library left to forget.
        library: any("SELECT 1 FROM watch_folders
             UNION ALL SELECT 1 FROM tracks
              WHERE id NOT IN (SELECT track_id FROM playlist_tracks)
             LIMIT 1")?,
        playlists: any("SELECT 1 FROM playlists UNION ALL SELECT 1 FROM smart_playlists LIMIT 1")?,
        stations: any("SELECT 1 FROM radio_stations LIMIT 1")?,
        queue: any(
            "SELECT 1 FROM playback_queue_items UNION ALL SELECT 1 FROM queue_tracks LIMIT 1",
        )?,
        play_history: any(
            "SELECT 1 FROM tracks WHERE play_count > 0 OR last_played IS NOT NULL LIMIT 1",
        )?,
    })
}

/// Delete the kinds `parts` names, all or none. Forgetting the library keeps
/// the songs a kept playlist holds, so the playlist does not empty, without
/// their ratings and play counts.
///
/// # Errors
///
/// SQLite refuses a statement; nothing is deleted then.
pub fn delete_parts(conn: &mut Connection, parts: LibraryParts) -> crate::Result<()> {
    let tx = conn.transaction()?;
    if parts.playlists {
        tx.execute_batch(
            "DELETE FROM playlist_tracks;
             DELETE FROM playlists;
             DELETE FROM smart_playlists;",
        )?;
    }
    if parts.stations {
        tx.execute_batch(
            "DELETE FROM radio_stations;
             DELETE FROM radio_groups;",
        )?;
    }
    if parts.queue {
        tx.execute_batch(
            "DELETE FROM playback_queue_items;
             DELETE FROM playback_queues;
             DELETE FROM queue_tracks;",
        )?;
    }
    if parts.play_history {
        tx.execute_batch("UPDATE tracks SET play_count = 0, last_played = NULL;")?;
    }
    // A queue saved before queues were named lists library rows: kept as
    // paths, it outlives them, as a named queue does.
    if parts.library && !parts.queue {
        let named: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM playback_queues WHERE name = 'music')",
            [],
            |row| row.get(0),
        )?;
        if !named {
            tx.execute_batch(
                "INSERT INTO playback_queues (name, current_position)
                     SELECT 'music', 0
                     WHERE EXISTS (SELECT 1 FROM queue_tracks qt JOIN tracks t ON t.id = qt.track_id
                                   WHERE length(t.file_path) > 0);
                 INSERT INTO playback_queue_items
                     (queue_name, position, file_path, track_id, title, artist, album, duration_secs)
                     SELECT 'music', ROW_NUMBER() OVER (ORDER BY qt.position) - 1, t.file_path, 0,
                            t.title, t.artist, t.album, max(coalesce(t.duration_secs, 0), 0)
                     FROM queue_tracks qt JOIN tracks t ON t.id = qt.track_id
                     WHERE length(t.file_path) > 0;",
            )?;
        }
    }
    if parts.library {
        tx.execute_batch(
            "DELETE FROM watch_folders;
             DELETE FROM queue_tracks
              WHERE track_id NOT IN (SELECT track_id FROM playlist_tracks);
             DELETE FROM tracks
              WHERE id NOT IN (SELECT track_id FROM playlist_tracks);
             UPDATE tracks SET rating = 0, play_count = 0, last_played = NULL;",
        )?;
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library_with_everything() -> Connection {
        let conn = Connection::open_in_memory().expect("memory database");
        super::super::schema::run_migrations(&conn).expect("schema");
        conn.execute_batch(
            "INSERT INTO watch_folders (path) VALUES ('/music');
             INSERT INTO tracks (id, file_path, play_count, last_played)
                 VALUES (1, '/music/kept.ogg', 3, 100), (2, '/music/loose.ogg', 1, 50);
             UPDATE tracks SET rating = 4;
             INSERT INTO playlists (id, name) VALUES (1, 'Road');
             INSERT INTO playlist_tracks (playlist_id, track_id, position) VALUES (1, 1, 0);
             INSERT INTO smart_playlists (name, rules_json) VALUES ('Loud', '[]');
             INSERT INTO radio_stations (name, url) VALUES ('News', 'https://radio.invalid');
             INSERT INTO playback_queues (name, current_position) VALUES ('music', 0);
             INSERT INTO playback_queue_items
                 (queue_name, position, file_path, track_id, duration_secs)
                 VALUES ('music', 0, '/music/loose.ogg', 2, 60);
             INSERT INTO queue_tracks (position, track_id) VALUES (0, 2);",
        )
        .expect("fixture");
        conn
    }

    fn count(conn: &Connection, table: &str) -> i64 {
        conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .expect("count")
    }

    const EVERYTHING: LibraryParts = LibraryParts {
        library: true,
        playlists: true,
        stations: true,
        queue: true,
        play_history: true,
    };

    #[test]
    fn contents_track_each_kind() {
        let empty = Connection::open_in_memory().expect("memory database");
        super::super::schema::run_migrations(&empty).expect("schema");
        assert_eq!(
            library_contents(&empty).expect("read"),
            LibraryParts::default()
        );
        let full = library_with_everything();
        assert_eq!(library_contents(&full).expect("read"), EVERYTHING);
    }

    #[test]
    fn forgets_only_chosen_kinds() {
        let mut conn = library_with_everything();
        delete_parts(
            &mut conn,
            LibraryParts {
                queue: true,
                play_history: true,
                ..LibraryParts::default()
            },
        )
        .expect("forget");
        assert_eq!(
            library_contents(&conn).expect("read"),
            LibraryParts {
                library: true,
                playlists: true,
                stations: true,
                ..LibraryParts::default()
            }
        );
        assert_eq!(count(&conn, "tracks"), 2);
    }

    #[test]
    fn library_keeps_playlist_songs() {
        let mut conn = library_with_everything();
        delete_parts(
            &mut conn,
            LibraryParts {
                library: true,
                ..LibraryParts::default()
            },
        )
        .expect("forget");
        assert_eq!(count(&conn, "watch_folders"), 0);
        let kept: (String, i64, i64) = conn
            .query_row(
                "SELECT file_path, rating, play_count FROM tracks",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("one song left");
        assert_eq!(kept, ("/music/kept.ogg".to_owned(), 0, 0));
        assert_eq!(count(&conn, "playlist_tracks"), 1);
        // Nothing of the library is left to offer again.
        assert!(!library_contents(&conn).expect("read").library);
    }

    /// Guards: persisted format: the legacy queue survives a library reset.
    #[test]
    fn library_reset_keeps_legacy_queue() {
        let mut conn = library_with_everything();
        conn.execute_batch(
            "DELETE FROM playback_queue_items;
             DELETE FROM playback_queues;
             INSERT INTO queue_tracks (position, track_id) VALUES (1, 1);",
        )
        .expect("legacy queue only");
        delete_parts(
            &mut conn,
            LibraryParts {
                library: true,
                ..LibraryParts::default()
            },
        )
        .expect("forget");
        let session = crate::db::queries_advanced::load_queue_session(&conn).expect("load");
        let paths: Vec<&str> = session
            .music
            .tracks
            .iter()
            .map(|track| track.file_path.as_str())
            .collect();
        assert_eq!(paths, ["/music/loose.ogg", "/music/kept.ogg"]);
        assert_eq!(session.music.current, Some(0));
    }

    /// Guards: persisted format: a music queue the person emptied stays empty
    /// through a library reset, whatever the legacy table still holds.
    #[test]
    fn library_reset_keeps_emptied_queue() {
        let mut conn = library_with_everything();
        conn.execute_batch(
            "DELETE FROM playback_queue_items;
             UPDATE playback_queues SET current_position = NULL;",
        )
        .expect("emptied named queue");
        delete_parts(
            &mut conn,
            LibraryParts {
                library: true,
                ..LibraryParts::default()
            },
        )
        .expect("forget");
        let session = crate::db::queries_advanced::load_queue_session(&conn).expect("load");
        assert!(session.music.tracks.is_empty());
    }

    #[test]
    fn everything_leaves_empty_library() {
        let mut conn = library_with_everything();
        delete_parts(&mut conn, EVERYTHING).expect("forget");
        assert_eq!(
            library_contents(&conn).expect("read"),
            LibraryParts::default()
        );
        assert_eq!(count(&conn, "tracks"), 0);
    }
}
