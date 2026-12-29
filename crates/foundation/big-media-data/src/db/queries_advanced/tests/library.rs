use rusqlite::Connection;

use super::setup_db;
use crate::db::queries_advanced::library::validate_column;
use crate::db::queries_advanced::{get_library_track_count, get_library_tracks};

/// Insert a track with an explicit INTEGER `year`/`bitrate` so the integer
/// column affinity tests have non-zero values to group and filter on.
fn insert_year_track(conn: &Connection, id: i64, artist: &str, year: i32, bitrate: i32) {
    conn.execute(
        "INSERT INTO tracks (id, file_path, title, artist, album, album_artist, genre, year, \
         track_number, duration_secs, format, bitrate, sample_rate, play_count, rating, \
         date_added, last_played) \
         VALUES (?1, ?2, ?3, ?4, 'Album', '', 'Rock', ?5, 0, 0.0, 'MP3', ?6, 0, 0, 0, \
         strftime('%s','now'), NULL)",
        rusqlite::params![
            id,
            format!("/{id}.mp3"),
            format!("t{id}"),
            artist,
            year,
            bitrate
        ],
    )
    .unwrap();
}

#[test]
fn validate_column_known() {
    assert_eq!(validate_column("artist").unwrap(), "artist");
    assert_eq!(validate_column("album").unwrap(), "album");
    assert_eq!(validate_column("genre").unwrap(), "genre");
    assert_eq!(validate_column("year").unwrap(), "year");
    assert_eq!(validate_column("sample_rate").unwrap(), "sample_rate");
}

#[test]
fn validate_column_injection_attempt() {
    assert!(validate_column("title; DROP TABLE tracks").is_err());
    assert!(validate_column("unknown_field").is_err());
    assert!(validate_column("").is_err());
}

#[test]
fn library_counts_empty() {
    let conn = setup_db();
    assert_eq!(get_library_track_count(&conn, "", None).unwrap(), 0);
}

#[test]
fn integer_year_column_filters_by_string_param() {
    let conn = setup_db();
    insert_year_track(&conn, 1, "Alice", 2000, 320);
    insert_year_track(&conn, 2, "Alice", 2000, 320);
    insert_year_track(&conn, 3, "Bob", 2010, 256);

    // Regression: filtering the INTEGER `year` column with the string key the
    // library tree passes must match (int-vs-text affinity bug).
    let yr2000 = get_library_tracks(&conn, &[("year", "2000")], "", None).unwrap();
    assert_eq!(yr2000.len(), 2);
    let yr2010 = get_library_tracks(&conn, &[("year", "2010")], "", None).unwrap();
    assert_eq!(yr2010.len(), 1);
    let missing = get_library_tracks(&conn, &[("year", "1999")], "", None).unwrap();
    assert!(missing.is_empty());
}

#[test]
fn untitled_song_is_found_by_its_file_name() {
    let conn = setup_db();
    conn.execute_batch(
        "INSERT INTO tracks (id, file_path, title) VALUES
             (1, '/music/live/gravação 2.wav', NULL),
             (2, '/music/live/100%_real.wav', ''),
             (3, '/music/gravação 2.wav.flac', 'Titled');",
    )
    .unwrap();
    let found = |text: &str| -> Vec<i64> {
        let songs = get_library_tracks(&conn, &[], text, None).unwrap();
        songs.iter().map(|song| song.id).collect()
    };
    assert_eq!(found("gravação 2"), [1]);
    assert_eq!(found("2 grav"), [1]);
    assert_eq!(found("0%_r"), [2]);
    assert_eq!(found("%"), [2], "no wildcard");
    assert_eq!(found("live"), [0_i64; 0], "a folder is no name");
    assert_eq!(found("Titled"), [3]);
    assert_eq!(get_library_track_count(&conn, "gravação", None).unwrap(), 1);
}

#[test]
fn guests_keep_the_order_of_the_album() {
    let conn = setup_db();
    conn.execute_batch(
        "INSERT INTO tracks (id, file_path, title, artist, album, album_artist, track_number) VALUES
             (1, '/1', 'a', 'Zoe', 'One', 'Zoe', 1),
             (2, '/2', 'b', 'Ana', 'One', 'Zoe', 2),
             (3, '/3', 'c', 'Zoe', 'One', 'Zoe', 3),
             (4, '/4', 'd', 'Bea', 'Two', '', 1),
             (5, '/5', 'e', 'Bea', 'Two', NULL, 2);",
    )
    .unwrap();
    let songs = get_library_tracks(&conn, &[], "", None).unwrap();
    let order: Vec<i64> = songs.iter().map(|song| song.id).collect();
    assert_eq!(order, [4, 5, 1, 2, 3]);
}

#[test]
fn integer_bitrate_column_filters() {
    let conn = setup_db();
    insert_year_track(&conn, 1, "Alice", 2000, 320);
    insert_year_track(&conn, 2, "Bob", 2010, 256);

    let hi = get_library_tracks(&conn, &[("bitrate", "320")], "", None).unwrap();
    assert_eq!(hi.len(), 1);
    assert_eq!(hi[0].artist.as_deref(), Some("Alice"));
}

/// Insert with explicit album + `date_added` for compilation / age tests.
fn insert_album_track(conn: &Connection, id: i64, artist: &str, album: &str, date_added: i64) {
    conn.execute(
        "INSERT INTO tracks (id, file_path, title, artist, album, album_artist, genre, year, \
         track_number, duration_secs, format, bitrate, sample_rate, play_count, rating, \
         date_added, last_played) \
         VALUES (?1, ?2, ?3, ?4, ?5, '', 'Rock', 2000, 0, 0.0, 'MP3', 0, 0, 0, 0, ?6, NULL)",
        rusqlite::params![
            id,
            format!("/{id}.mp3"),
            format!("t{id}"),
            artist,
            album,
            date_added
        ],
    )
    .unwrap();
}

#[test]
fn text_filter_narrows_tracks_and_groups() {
    let conn = setup_db();
    insert_year_track(&conn, 1, "Alice", 2000, 320);
    insert_year_track(&conn, 2, "Bob", 2010, 256);

    // Empty filter returns everything; a matching filter narrows by FTS.
    assert_eq!(get_library_tracks(&conn, &[], "", None).unwrap().len(), 2);
    let only_alice = get_library_tracks(&conn, &[], "Alice", None).unwrap();
    assert_eq!(only_alice.len(), 1);
    assert_eq!(only_alice[0].artist.as_deref(), Some("Alice"));
    assert_eq!(get_library_track_count(&conn, "Alice", None).unwrap(), 1);
}

#[test]
fn text_filter_matches_word_prefixes_across_columns() {
    let conn = setup_db();
    insert_year_track(&conn, 1, "Beatles", 1968, 320);
    insert_year_track(&conn, 2, "Bob", 2010, 256);

    let tracks = get_library_tracks(&conn, &[], "beat t1", None).unwrap();
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].artist.as_deref(), Some("Beatles"));
    assert_eq!(get_library_track_count(&conn, "roc bob", None).unwrap(), 1);
}

#[test]
fn age_filter_excludes_tracks_older_than_window() {
    let conn = setup_db();
    let now: i64 = conn
        .query_row("SELECT CAST(strftime('%s','now') AS INTEGER)", [], |r| {
            r.get(0)
        })
        .unwrap();
    insert_album_track(&conn, 1, "Recent", "A", now);
    insert_album_track(&conn, 2, "Old", "B", now - 10_000);

    // No window -> both; a 100s window -> only the recent insert.
    assert_eq!(get_library_track_count(&conn, "", None).unwrap(), 2);
    assert_eq!(get_library_track_count(&conn, "", Some(100)).unwrap(), 1);
    let recent = get_library_tracks(&conn, &[], "", Some(100)).unwrap();
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].artist.as_deref(), Some("Recent"));
}
