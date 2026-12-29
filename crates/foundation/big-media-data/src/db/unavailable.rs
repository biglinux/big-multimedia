//! Explicit, paged review of unavailable local library entries. Filesystem
//! absence never deletes a row by itself. This API never removes a media file.
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::{Connection, OptionalExtension, params};

use super::models::Track;
use super::{DbHandle, queries};
use crate::{Error, Result};
const CHUNK: usize = 128;
const MAX_CHECKED: usize = 2048;
pub const MAX_SELECTED: usize = 100;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    Present,
    Missing,
    /// The file is not found, and neither is the watched folder it was in: a
    /// drive that is not connected looks like that.
    FolderMissing,
    NoAccess,
    NotRegular,
    NotLocal,
}
#[derive(Debug, Clone)]
pub struct ReviewItem {
    pub track: Track,
    pub availability: Availability,
    pub playlist_count: usize,
    /// Whether a saved playback queue holds the track.
    pub in_queue: bool,
    relations: Relations,
}
/// Where the library uses a track, compared again before its removal.
#[derive(Debug, Clone, PartialEq)]
struct Relations {
    /// Playlist id and position.
    playlists: Vec<(i64, i64)>,
    /// Queue name, empty for the queue of older versions, and position.
    queues: Vec<(String, i64)>,
}
#[derive(Debug)]
pub struct ReviewPage {
    pub entries: Vec<ReviewItem>,
    pub checked: usize,
    pub next_after: Option<i64>,
    pub upper_id: i64,
}
fn stop(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Acquire) {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}
/// Native paths only. Remote media is not "missing" and is not deletable here.
pub fn availability(path: &str) -> Availability {
    let path = big_media_engines::url::media_path(path);
    if !path.is_absolute() {
        return Availability::NotLocal;
    }
    match std::fs::metadata(&path) {
        Ok(meta) if meta.is_file() => Availability::Present,
        Ok(_) => Availability::NotRegular,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Availability::Missing,
        Err(_) => Availability::NoAccess,
    }
}
/// The watched folders that are not found now.
fn missing_folders(conn: &Connection) -> Result<Vec<std::path::PathBuf>> {
    Ok(queries::get_watch_folders(conn)?
        .iter()
        .map(|folder| big_media_engines::url::media_path(&folder.path).into_owned())
        .filter(|folder| folder.try_exists().is_ok_and(|exists| !exists))
        .collect())
}
/// A saved queue holds a track by its path, a playlist by its id. The table of
/// older versions is the queue only until the first save by path.
fn relations(conn: &Connection, track: &Track) -> Result<Relations> {
    let mut stmt=conn.prepare("SELECT playlist_id,position FROM playlist_tracks WHERE track_id=?1 ORDER BY playlist_id,position LIMIT 10001")?;
    let playlists = stmt
        .query_map([track.id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if playlists.len() > 10_000 {
        return Err(Error::internal(
            "Too many playlist references for one reviewed removal",
        ));
    }
    let mut stmt = conn.prepare(
        "SELECT queue_name,position FROM playback_queue_items WHERE file_path=?2
         UNION ALL SELECT '',position FROM queue_tracks WHERE track_id=?1
         AND NOT EXISTS (SELECT 1 FROM playback_queues WHERE name='music')
         ORDER BY 1,2 LIMIT 10001",
    )?;
    let queues = stmt
        .query_map(params![track.id, track.file_path], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if queues.len() > 10_000 {
        return Err(Error::internal(
            "Too many queue references for one reviewed removal",
        ));
    }
    Ok(Relations { playlists, queues })
}
fn bounded_track(row: &rusqlite::Row<'_>) -> rusqlite::Result<Track> {
    for index in 0..row.as_ref().column_count() {
        if let rusqlite::types::ValueRef::Text(text) = row.get_ref(index)?
            && text.len() > 4096
        {
            return Err(rusqlite::Error::InvalidQuery);
        }
    }
    queries::row_to_track(row)
}
/// Examine at most 2048 rows and return at most 100 unavailable records. A fixed
/// high-water id keeps a review finite while new tracks are being imported.
/// Results preserve prior ratings and playlist memberships for CAS at removal.
///
/// # Errors
///
/// The review is cancelled, the library stays locked past the wait, or
/// SQLite refuses a query.
pub fn page(
    db: &DbHandle,
    after: i64,
    upper: Option<i64>,
    cancel: &AtomicBool,
) -> Result<ReviewPage> {
    let high = if let Some(high) = upper {
        high
    } else {
        super::lock_within(db, super::BACKGROUND_LOCK_WAIT, cancel)?.query_row(
            "SELECT COALESCE(MAX(id),0) FROM tracks",
            [],
            |r| r.get(0),
        )?
    };
    let folders = missing_folders(&*super::lock_within(
        db,
        super::BACKGROUND_LOCK_WAIT,
        cancel,
    )?)?;
    let mut cursor = after.max(0);
    let mut checked = 0;
    let mut entries = Vec::new();
    let mut ended = false;
    while checked < MAX_CHECKED && entries.len() < MAX_SELECTED {
        stop(cancel)?;
        let batch = {
            let conn = super::lock_within(db, super::BACKGROUND_LOCK_WAIT, cancel)?;
            let mut statement = conn.prepare(concat!(
                "SELECT ",
                queries::track_columns!(),
                " FROM tracks WHERE id>?1 AND id<=?2 ORDER BY id LIMIT ?3"
            ))?;
            let rows = statement.query_map(params![cursor, high, CHUNK as i64], bounded_track)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        if batch.is_empty() {
            ended = true;
            break;
        }
        for track in batch {
            stop(cancel)?;
            cursor = track.id;
            checked += 1;
            let mut status = availability(&track.file_path);
            if status == Availability::Missing {
                let path = big_media_engines::url::media_path(&track.file_path);
                if folders.iter().any(|folder| path.starts_with(folder)) {
                    status = Availability::FolderMissing;
                }
            }
            if status != Availability::Present {
                let relations = {
                    let conn = super::lock_within(db, super::BACKGROUND_LOCK_WAIT, cancel)?;
                    relations(&conn, &track)?
                };
                entries.push(ReviewItem {
                    track,
                    availability: status,
                    playlist_count: relations.playlists.len(),
                    in_queue: !relations.queues.is_empty(),
                    relations,
                });
            }
            if entries.len() == MAX_SELECTED || checked == MAX_CHECKED {
                break;
            }
        }
        if cursor >= high {
            ended = true;
            break;
        }
    }
    Ok(ReviewPage {
        entries,
        checked,
        next_after: (!ended && cursor < high).then_some(cursor),
        upper_id: high,
    })
}
/// Remove only reviewed Missing rows, never inaccessible/remote files. All rows
/// and their playlist/queue relationships are rechecked before the first DELETE.
/// Changed metadata, a restored file, a cancellation or SQL error rolls back the
/// whole selection. The in-memory playback queue is left running.
///
/// # Errors
///
/// The selection is empty, over 100 or repeats a record; a record changed or
/// its file is back; the removal is cancelled; the library stays locked past
/// the wait; or SQLite refuses a statement.
pub fn remove_reviewed(
    db: &DbHandle,
    selected: &[ReviewItem],
    cancel: &AtomicBool,
) -> Result<usize> {
    if selected.is_empty() || selected.len() > MAX_SELECTED {
        return Err(Error::invalid_argument(
            "selection",
            "choose between 1 and 100 reviewed records",
        ));
    }
    let ids: HashSet<i64> = selected.iter().map(|v| v.track.id).collect();
    if ids.len() != selected.len() {
        return Err(Error::internal("Duplicate reviewed record"));
    }
    let conn = super::lock_within(db, super::BACKGROUND_LOCK_WAIT, cancel)?;
    let tx = conn.unchecked_transaction()?;
    for item in selected {
        stop(cancel)?;
        if item.availability != Availability::Missing
            || availability(&item.track.file_path) != Availability::Missing
        {
            return Err(Error::internal(
                "A selected file is available again or cannot be safely reviewed. Reload before removing.",
            ));
        }
        let current = tx
            .query_row(
                concat!(
                    "SELECT ",
                    queries::track_columns!(),
                    " FROM tracks WHERE id=?1"
                ),
                [item.track.id],
                bounded_track,
            )
            .optional()?;
        if current.as_ref() != Some(&item.track) || relations(&tx, &item.track)? != item.relations {
            return Err(Error::internal(
                "Library metadata changed after review. Reload; nothing was removed.",
            ));
        }
    }
    for item in selected {
        stop(cancel)?;
        // Explicit dependent deletes also protect databases opened without
        // foreign_keys=ON; the reviewed relationships must match above first.
        tx.execute(
            "DELETE FROM playlist_tracks WHERE track_id=?1",
            [item.track.id],
        )?;
        tx.execute(
            "DELETE FROM queue_tracks WHERE track_id=?1",
            [item.track.id],
        )?;
        if tx.execute("DELETE FROM tracks WHERE id=?1", [item.track.id])? != 1 {
            return Err(Error::internal("Reviewed record disappeared"));
        }
    }
    stop(cancel)?;
    tx.commit()?;
    Ok(selected.len())
}
#[cfg(test)]
#[cfg(feature = "library")]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    fn database() -> DbHandle {
        let c = Connection::open_in_memory().unwrap();
        super::super::schema::run_migrations(&c).unwrap();
        Arc::new(Mutex::new(c))
    }
    #[test]
    fn restored_file_blocks_removal() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.wav");
        let db = database();
        let t = Track::new_external_path(p.to_str().unwrap());
        queries::insert_track(&db.lock().unwrap(), &t).unwrap();
        let stop = AtomicBool::new(false);
        let review = page(&db, 0, None, &stop).unwrap();
        std::fs::write(p, b"restored").unwrap();
        assert!(remove_reviewed(&db, &review.entries, &stop).is_err());
        assert_eq!(
            db.lock()
                .unwrap()
                .query_row("SELECT count(*) FROM tracks", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
    }
    #[test]
    fn changed_rating_blocks_removal() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("missing.wav");
        let db = database();
        let id = queries::insert_track(
            &db.lock().unwrap(),
            &Track::new_external_path(p.to_str().unwrap()),
        )
        .unwrap();
        let stop = AtomicBool::new(false);
        let review = page(&db, 0, None, &stop).unwrap();
        db.lock()
            .unwrap()
            .execute("UPDATE tracks SET rating=5 WHERE id=?1", [id])
            .unwrap();
        assert!(remove_reviewed(&db, &review.entries, &stop).is_err());
        let review = page(&db, 0, None, &stop).unwrap();
        assert_eq!(remove_reviewed(&db, &review.entries, &stop).unwrap(), 1);
        assert!(!p.exists());
    }
    /// `count` library rows whose files do not exist, reviewed.
    fn missing(dir: &std::path::Path, count: usize) -> (DbHandle, Vec<ReviewItem>) {
        let db = database();
        for index in 0..count {
            let path = dir.join(format!("{index}.wav"));
            let track = Track::new_external_path(path.to_str().unwrap());
            queries::insert_track(&db.lock().unwrap(), &track).unwrap();
        }
        let stop = AtomicBool::new(false);
        let mut entries = Vec::new();
        let mut after = Some(0);
        while let Some(cursor) = after {
            let review = page(&db, cursor, None, &stop).unwrap();
            entries.extend(review.entries);
            after = review.next_after;
        }
        assert_eq!(entries.len(), count);
        (db, entries)
    }
    /// Removal of `selected` is refused and every one of `rows` stays.
    fn assert_refused(db: &DbHandle, selected: &[ReviewItem], rows: i64, case: &str) {
        let removed = remove_reviewed(db, selected, &AtomicBool::new(false));
        assert!(removed.is_err(), "{case}: {removed:?}");
        let kept: i64 = db
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM tracks", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kept, rows, "{case}");
    }
    #[test]
    fn availability_tells_missing_from_unreachable() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let text = |name: &str| dir.path().join(name).to_str().unwrap().to_owned();
        std::fs::write(text("song.wav"), b"x").unwrap();
        std::fs::create_dir(text("locked")).unwrap();
        std::fs::set_permissions(text("locked"), std::fs::Permissions::from_mode(0o000)).unwrap();
        let states = [
            text("song.wav"),
            text("gone.wav"),
            text("locked/song.wav"),
            text("locked"),
            "https://example.com/song.mp3".to_owned(),
            "song.wav".to_owned(),
        ]
        .map(|path| availability(&path));
        std::fs::set_permissions(text("locked"), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            states,
            [
                Availability::Present,
                Availability::Missing,
                Availability::NoAccess,
                Availability::NotRegular,
                Availability::NotLocal,
                Availability::NotLocal,
            ]
        );
    }
    #[test]
    fn songs_of_an_unplugged_drive_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let (db, _) = missing(&dir.path().join("drive"), 1);
        let watched = dir.path().join("drive");
        queries::add_watch_folder(&db.lock().unwrap(), watched.to_str().unwrap()).unwrap();
        let review = page(&db, 0, None, &AtomicBool::new(false)).unwrap();
        assert_eq!(review.entries[0].availability, Availability::FolderMissing);
        assert_refused(&db, &review.entries, 1, "drive not connected");
        std::fs::create_dir(watched).unwrap();
        let review = page(&db, 0, None, &AtomicBool::new(false)).unwrap();
        assert_eq!(review.entries[0].availability, Availability::Missing);
    }
    #[test]
    fn unfit_selections_remove_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let count = MAX_SELECTED + 1;
        let rows = i64::try_from(count).unwrap();
        let (db, entries) = missing(dir.path(), count);
        assert_refused(&db, &[], rows, "empty");
        assert_refused(&db, &entries, rows, "over the limit");
        let repeated = [entries[0].clone(), entries[0].clone()];
        assert_refused(&db, &repeated, rows, "repeated");
        for state in [
            Availability::Present,
            Availability::FolderMissing,
            Availability::NoAccess,
            Availability::NotRegular,
            Availability::NotLocal,
        ] {
            let mut item = entries[0].clone();
            item.availability = state;
            assert_refused(&db, &[item], rows, &format!("{state:?}"));
        }
    }
    #[test]
    fn changed_relations_block_removal() {
        for change in [
            "INSERT INTO playlists (id, name) VALUES (1, 'Mix');
             INSERT INTO playlist_tracks (playlist_id, track_id, position) VALUES (1, 1, 0);",
            "INSERT INTO queue_tracks (position, track_id) VALUES (0, 1);",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (db, entries) = missing(dir.path(), 1);
            assert_eq!(entries[0].track.id, 1);
            db.lock().unwrap().execute_batch(change).unwrap();
            assert_refused(&db, &entries, 1, change);
        }
    }
    #[test]
    fn changed_saved_queue_blocks_removal() {
        use crate::db::queries_advanced::{
            QueueSession, SavedQueue, load_queue_session, save_queue_session,
        };
        let dir = tempfile::tempdir().unwrap();
        let (db, entries) = missing(dir.path(), 1);
        assert!(!entries[0].in_queue);
        let queue = SavedQueue {
            tracks: vec![entries[0].track.clone()],
            current: None,
        };
        let session = QueueSession {
            music: queue,
            ..QueueSession::default()
        };
        save_queue_session(&db.lock().unwrap(), &session).unwrap();
        assert_refused(&db, &entries, 1, "queued after the review");
        let stop = AtomicBool::new(false);
        let review = page(&db, 0, None, &stop).unwrap();
        assert!(review.entries[0].in_queue);
        assert_eq!(remove_reviewed(&db, &review.entries, &stop).unwrap(), 1);
        let kept = load_queue_session(&db.lock().unwrap()).unwrap();
        assert_eq!(kept.music.tracks[0].file_path, entries[0].track.file_path);
    }
    #[test]
    fn cancelled_review_never_deletes() {
        let db = database();
        assert!(matches!(
            page(&db, 0, None, &AtomicBool::new(true)),
            Err(Error::Cancelled)
        ));
    }
}
