//! Bounded metadata import. A scan never deletes unavailable tracks.
//! One batch has at most 64 records; filesystem metadata is read outside the
//! DB mutex and transaction. Earlier committed batches survive later failures.
use crate::db::models::Track;
use crate::db::{DbHandle, queries};
use crate::library::{metadata, scanner};
#[cfg(test)]
use std::path::Path;
#[cfg(test)]
use std::sync::PoisonError;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, MutexGuard};
/// Live counters need no UI-thread mutex.
#[derive(Debug, Default)]
pub struct ScanControl {
    pub cancelled: AtomicBool,
    pub finished: AtomicBool,
    pub failed: AtomicBool,
    pub examined: AtomicUsize,
    pub imported: AtomicUsize,
    pub skipped: AtomicUsize,
}
#[derive(Debug, Clone, Default)]
pub struct ScanReport {
    pub imported: usize,
    pub skipped: usize,
    pub cancelled: bool,
    pub failed: bool,
}
impl ScanControl {
    pub fn report(&self) -> ScanReport {
        ScanReport {
            imported: self.imported.load(Ordering::Acquire),
            skipped: self.skipped.load(Ordering::Acquire),
            cancelled: self.cancelled.load(Ordering::Acquire),
            failed: self.failed.load(Ordering::Acquire),
        }
    }
}
/// Slot owned by the shell; dropping the component revokes an in-flight scan.
#[derive(Default)]
pub(crate) struct ScanSlot(pub std::cell::RefCell<Option<Arc<ScanControl>>>);
impl Drop for ScanSlot {
    fn drop(&mut self) {
        if let Some(control) = self.0.get_mut().take() {
            control.cancelled.store(true, Ordering::Release);
        }
    }
}
const MAX_SCANS: usize = 2;
static ACTIVE_SCANS: AtomicUsize = AtomicUsize::new(0);
/// A bound on admitted scans, not merely on threads actively consuming CPU.
pub(crate) struct ScanAdmission {
    _drain: big_media_data::background::OperationGuard,
}
impl ScanAdmission {
    pub(crate) fn reserve() -> Option<Self> {
        ACTIVE_SCANS
            .try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                (count < MAX_SCANS).then_some(count + 1)
            })
            .ok()
            .map(|_| Self {
                _drain: big_media_data::background::track_operation(),
            })
    }
}
impl Drop for ScanAdmission {
    fn drop(&mut self) {
        ACTIVE_SCANS.fetch_sub(1, Ordering::AcqRel);
    }
}
fn lock_db<'a>(
    db: &'a DbHandle,
    cancelled: &AtomicBool,
) -> Result<MutexGuard<'a, rusqlite::Connection>, String> {
    crate::db::lock_within(db, crate::db::BACKGROUND_LOCK_WAIT, cancelled).map_err(|error| {
        match error {
            big_media_runtime::Error::Cancelled => "Scan cancelled",
            big_media_runtime::Error::Io(_) => "Library busy",
            _ => "Library connection failed",
        }
        .to_owned()
    })
}
#[cfg(test)]
pub(crate) fn scan_folder_blocking(db: &DbHandle, folder: &str) -> Result<(usize, usize), String> {
    let control = ScanControl::default();
    scan_folder_cancellable(db, folder, &control)?;
    Ok((
        control.imported.load(Ordering::Acquire),
        control.skipped.load(Ordering::Acquire),
    ))
}
pub(crate) fn scan_folder_cancellable(
    db: &DbHandle,
    folder: &str,
    control: &ScanControl,
) -> Result<(), String> {
    let cancelled = &control.cancelled;
    if cancelled.load(Ordering::Acquire) {
        return Err("Scan cancelled".into());
    }
    if !std::fs::metadata(big_media_engines::url::media_path(folder))
        .map_err(|_| "Folder is unavailable")?
        .is_dir()
    {
        return Err("Choose an available folder".into());
    }
    {
        let conn = lock_db(db, cancelled)?;
        queries::add_watch_folder(&conn, folder).map_err(|_| "Could not save watch folder")?;
    }
    let mut pending: Vec<String> = Vec::with_capacity(64);
    let walked = scanner::visit_audio_files_cancellable(folder, cancelled, |path| {
        control.examined.fetch_add(1, Ordering::Relaxed);
        let path = big_media_engines::url::path_text(path);
        let exists: bool = {
            let conn = lock_db(db, cancelled).map_err(std::io::Error::other)?;
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM tracks WHERE file_path=?1)",
                [&path],
                |r| r.get(0),
            )?
        };
        if exists {
            return Ok(());
        }
        pending.push(path.into_owned());
        if pending.len() == 64 {
            import_scan_batch(db, &std::mem::take(&mut pending), control)?;
        }
        Ok(())
    });
    // A walk that ended early still found the songs of this last batch.
    let flushed = if pending.is_empty() {
        Ok(())
    } else {
        import_scan_batch(db, &pending, control)
    };
    let unreadable = walked
        .and_then(|unreadable| flushed.map(|()| unreadable))
        .map_err(|_| "Scan incomplete; confirmed batches were kept")?;
    control.skipped.fetch_add(unreadable, Ordering::Relaxed);
    Ok(())
}

/// Probe `paths` and commit the readable ones as one batch. Each probe waits on
/// ffprobe (and ffmpeg for embedded art), so up to four run at once: one at a
/// time imported 13 files a second.
fn import_scan_batch(
    db: &DbHandle,
    paths: &[String],
    control: &ScanControl,
) -> big_media_runtime::Result<()> {
    let cancelled = &control.cancelled;
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
    let probes: Vec<_> = std::thread::scope(|scope| {
        let handles: Vec<_> = paths
            .chunks(paths.len().div_ceil(workers).max(1))
            .map(|chunk| {
                scope.spawn(move || {
                    chunk
                        .iter()
                        .map(|path| metadata::read_track_metadata_cancellable(path, cancelled))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().unwrap_or_default())
            .collect()
    });
    let mut batch = Vec::with_capacity(probes.len());
    for probe in probes {
        match probe {
            Ok(track) => batch.push(track),
            Err(big_media_runtime::Error::Cancelled) => {
                return Err(big_media_runtime::Error::Cancelled);
            }
            Err(_) => {
                control.skipped.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
    let count = insert_scan_batch(db, &batch, cancelled)?;
    control.imported.fetch_add(count, Ordering::Release);
    Ok(())
}
fn insert_scan_batch(
    db: &DbHandle,
    tracks: &[Track],
    cancelled: &AtomicBool,
) -> std::io::Result<usize> {
    let conn = lock_db(db, cancelled).map_err(std::io::Error::other)?;
    let tx = conn
        .unchecked_transaction()
        .map_err(|_| std::io::Error::other("Library write failed"))?;
    for track in tracks {
        if cancelled.load(Ordering::Acquire) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "Scan cancelled",
            ));
        }
        queries::insert_track(&tx, track)
            .map_err(|_| std::io::Error::other("Library write failed"))?;
    }
    if cancelled.load(Ordering::Acquire) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Interrupted,
            "Scan cancelled",
        ));
    }
    tx.commit()
        .map_err(|_| std::io::Error::other("Library commit failed"))?;
    Ok(tracks.len())
}
/// Stop monitoring only. Removing tracks/ratings/playlists is a separate,
/// destructive user decision and must not be inferred from removing a watch.
pub(crate) fn remove_watch_folder_blocking(db: &DbHandle, folder_id: i64) -> bool {
    db.lock()
        .is_ok_and(|conn| queries::remove_watch_folder(&conn, folder_id).is_ok())
}
#[cfg(test)]
pub(crate) fn watch_folder_paths_blocking(db: &DbHandle) -> Result<Vec<String>, String> {
    watch_folder_paths_cancellable(db, &AtomicBool::new(false))
}
pub(crate) fn watch_folder_paths_cancellable(
    db: &DbHandle,
    cancelled: &AtomicBool,
) -> Result<Vec<String>, String> {
    let conn = lock_db(db, cancelled)?;
    let mut stmt = conn
        .prepare("SELECT path FROM watch_folders ORDER BY path LIMIT 1025")
        .map_err(|_| "Could not read watch folders")?;
    let paths = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|_| "Could not read watch folders")?;
    let mut result = Vec::new();
    for path in paths {
        if cancelled.load(Ordering::Acquire) {
            return Err("Scan cancelled".into());
        }
        let path = path.map_err(|_| "Could not read watch folders")?;
        // The limit is the folder's, not its percent-encoded text's.
        if result.len() == 1024
            || big_media_engines::url::media_path(&path).as_os_str().len() > 4096
        {
            return Err("Watch-folder safety limit exceeded".into());
        }
        result.push(path);
    }
    Ok(result)
}

#[cfg(test)]
#[cfg(not(miri))]
mod tests {
    use super::*;
    use crate::db::models::Track;
    use crate::db::{DbHandle, schema};
    use big_media_runtime::Result as MediaResult;
    use rusqlite::Connection;
    use std::fs;
    use std::sync::{Arc, Mutex};

    fn memory_library_db() -> MediaResult<DbHandle> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        schema::run_migrations(&conn)?;
        Ok(Arc::new(Mutex::new(conn)))
    }

    fn track_for_path(path: &Path) -> Track {
        Track {
            id: 0,
            file_path: path.to_string_lossy().into_owned(),
            title: Some("Existing Track".to_string()),
            artist: Some("Existing Artist".to_string()),
            album: Some("Existing Album".to_string()),
            album_artist: None,
            track_number: Some(1),
            disc_number: None,
            year: Some(2026),
            genre: Some("Test".to_string()),
            duration_secs: 2.0,
            file_size: Some(128),
            bitrate: None,
            sample_rate: Some(8_000),
            channels: Some(1),
            format: Some("MP3".to_string()),
            art_hash: None,
            date_added: 0,
            last_played: None,
            play_count: 0,
            rating: 0,
            modified_at: None,
        }
    }

    fn silent_wav_file_bytes(sample_count: u32) -> Vec<u8> {
        let sample_rate = 8_000_u32;
        let channel_count = 1_u16;
        let bits_per_sample = 16_u16;
        let bytes_per_sample = u32::from(bits_per_sample / 8);
        let sample_chunk_size = sample_count * bytes_per_sample;
        let riff_chunk_size = 36 + sample_chunk_size;

        let mut wav_bytes = Vec::with_capacity(44 + sample_chunk_size as usize);
        wav_bytes.extend_from_slice(b"RIFF");
        wav_bytes.extend_from_slice(&riff_chunk_size.to_le_bytes());
        wav_bytes.extend_from_slice(b"WAVE");
        wav_bytes.extend_from_slice(b"fmt ");
        wav_bytes.extend_from_slice(&16_u32.to_le_bytes());
        wav_bytes.extend_from_slice(&1_u16.to_le_bytes());
        wav_bytes.extend_from_slice(&channel_count.to_le_bytes());
        wav_bytes.extend_from_slice(&sample_rate.to_le_bytes());
        wav_bytes.extend_from_slice(
            &(sample_rate * u32::from(channel_count) * bytes_per_sample).to_le_bytes(),
        );
        wav_bytes.extend_from_slice(&(channel_count * bits_per_sample / 8).to_le_bytes());
        wav_bytes.extend_from_slice(&bits_per_sample.to_le_bytes());
        wav_bytes.extend_from_slice(b"data");
        wav_bytes.extend_from_slice(&sample_chunk_size.to_le_bytes());
        wav_bytes.resize(44 + sample_chunk_size as usize, 0);
        wav_bytes
    }

    #[test]
    fn scan_imports_in_bounded_batches() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let db = memory_library_db()?;
        let scan_dir = tempfile::tempdir()?;
        let scan_folder = scan_dir.path();
        let valid_track_path = scan_folder.join("valid.wav");
        let invalid_track_path = scan_folder.join("invalid.mp3");
        let second_invalid_track_path = scan_folder.join("invalid.opus");
        let ignored_text_path = scan_folder.join("notes.txt");
        let stale_track_path = scan_folder.join("deleted.mp3");

        fs::write(&valid_track_path, silent_wav_file_bytes(800))?;
        fs::write(&invalid_track_path, [])?;
        fs::write(&second_invalid_track_path, [])?;
        fs::write(&ignored_text_path, b"not audio")?;

        {
            let conn = db.lock().unwrap_or_else(PoisonError::into_inner);
            queries::insert_track(&conn, &track_for_path(&stale_track_path))?;
        }

        let scan_result = scan_folder_blocking(&db, &scan_folder.to_string_lossy())?;
        assert_eq!(
            scan_result,
            (1, 2),
            "scanner should add one valid WAV and skip two invalid audio files"
        );

        let conn = db.lock().unwrap_or_else(PoisonError::into_inner);
        let track_paths = queries::get_all_file_paths(&conn)?;
        assert!(
            track_paths.contains(&valid_track_path.to_string_lossy().into_owned()),
            "valid WAV file should be inserted into the library"
        );
        assert!(
            track_paths.contains(&stale_track_path.to_string_lossy().into_owned()),
            "unavailable track metadata must be preserved"
        );
        assert!(
            !track_paths.contains(&invalid_track_path.to_string_lossy().into_owned()),
            "invalid MP3 should not be inserted"
        );
        let watch_folders = queries::get_watch_folders(&conn)?;
        assert_eq!(watch_folders.len(), 1);
        assert_eq!(watch_folders[0].path, scan_folder.to_string_lossy());

        drop(conn);
        scan_dir.close()?;
        Ok(())
    }

    #[test]
    fn unreadable_folder_counts_as_skipped() -> std::result::Result<(), Box<dyn std::error::Error>>
    {
        use std::os::unix::fs::PermissionsExt;
        let db = memory_library_db()?;
        let scan_dir = tempfile::tempdir()?;
        fs::write(scan_dir.path().join("a.wav"), silent_wav_file_bytes(800))?;
        fs::write(scan_dir.path().join("z.wav"), silent_wav_file_bytes(800))?;
        let locked = scan_dir.path().join("lost+found");
        fs::create_dir(&locked)?;
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000))?;
        let scanned = scan_folder_blocking(&db, &scan_dir.path().to_string_lossy());
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755))?;
        assert_eq!(scanned, Ok((2, 1)));
        Ok(())
    }

    /// A folder past the path limit ends the walk; the songs found before it stay.
    #[test]
    fn failed_walk_keeps_found_songs() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let db = memory_library_db()?;
        let scan_dir = tempfile::tempdir()?;
        // Two chains of folders within the limit, joined into one beyond it. A
        // song on each side of a folder precedes it in either listing order.
        let mut ends = Vec::new();
        for chain in ["scan", "tail"] {
            let mut folder = scan_dir.path().join(chain);
            for _ in 0..10 {
                fs::create_dir(&folder)?;
                fs::write(folder.join("a.wav"), silent_wav_file_bytes(800))?;
                let next = folder.join("d".repeat(240));
                fs::create_dir(&next)?;
                fs::write(folder.join("z.wav"), silent_wav_file_bytes(800))?;
                folder = next.join("in");
            }
            ends.push(folder);
        }
        big_os_kit::file_io::rename(scan_dir.path().join("tail"), &ends[0])?;

        let control = ScanControl::default();
        let folder = scan_dir.path().join("scan");
        assert!(scan_folder_cancellable(&db, &folder.to_string_lossy(), &control).is_err());
        assert!(control.report().imported > 0);
        Ok(())
    }

    /// Guards: regression: the library keeps a name in an older encoding, as a
    /// `file://` URI, and the rest of the scan goes on.
    #[test]
    fn older_encoding_name_is_imported() -> std::result::Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::ffi::OsStrExt;
        let db = memory_library_db()?;
        let scan_dir = tempfile::tempdir()?;
        // An album folder named in the DOS code page: 0xE4 is "õ" there.
        let album = scan_dir
            .path()
            .join(std::ffi::OsStr::from_bytes(b"Batalh\xe4es"));
        fs::create_dir(&album)?;
        fs::write(album.join("song.wav"), silent_wav_file_bytes(800))?;
        let readable = scan_dir.path().join("readable.wav");
        fs::write(&readable, silent_wav_file_bytes(800))?;

        let control = ScanControl::default();
        scan_folder_cancellable(&db, &scan_dir.path().to_string_lossy(), &control)?;
        let report = control.report();
        assert_eq!(report.imported, 2);
        assert!(!report.failed);
        let conn = db.lock().unwrap_or_else(PoisonError::into_inner);
        let mut paths = queries::get_all_file_paths(&conn)?;
        paths.sort();
        let song = album.join("song.wav");
        assert_eq!(
            paths,
            [
                readable.to_string_lossy().into_owned(),
                big_media_engines::url::path_text(&song).into_owned(),
            ]
        );
        assert_eq!(big_media_engines::url::media_path(&paths[1]), song);
        Ok(())
    }

    #[test]
    fn watch_folder_paths_are_sorted() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let db = memory_library_db()?;
        let scan_dir = tempfile::tempdir()?;
        let scan_folder = scan_dir.path();
        let album_folder = scan_folder.join("albums");
        fs::create_dir_all(&album_folder)?;

        {
            let conn = db.lock().unwrap_or_else(PoisonError::into_inner);
            queries::add_watch_folder(&conn, &album_folder.to_string_lossy())?;
            queries::add_watch_folder(&conn, &scan_folder.to_string_lossy())?;
        }

        let watch_folder_paths = watch_folder_paths_blocking(&db)?;
        assert_eq!(
            watch_folder_paths,
            vec![
                scan_folder.to_string_lossy().into_owned(),
                album_folder.to_string_lossy().into_owned()
            ]
        );

        scan_dir.close()?;
        Ok(())
    }

    /// Guards: regression: the limit measured a folder's percent-encoded text,
    /// up to three times its name's length, and refused every later scan.
    #[test]
    fn encoded_watch_folder_within_limit() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let db = memory_library_db()?;
        let folder = format!("file:///{}", "%FF".repeat(1400));
        {
            let conn = db.lock().unwrap_or_else(PoisonError::into_inner);
            queries::add_watch_folder(&conn, &folder)?;
        }
        assert_eq!(watch_folder_paths_blocking(&db)?, [folder]);
        Ok(())
    }

    #[test]
    fn removing_watch_folder_keeps_tracks() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let db = memory_library_db()?;
        let scan_dir = tempfile::tempdir()?;
        let scan_folder = scan_dir.path();
        let nested_folder = scan_folder.join("nested");
        fs::create_dir_all(&nested_folder)?;
        let parent_track_path = scan_folder.join("parent.mp3");
        let nested_track_path = nested_folder.join("child.mp3");

        let parent_folder_id;
        let nested_folder_id;
        {
            let conn = db.lock().unwrap_or_else(PoisonError::into_inner);
            parent_folder_id = queries::add_watch_folder(&conn, &scan_folder.to_string_lossy())?;
            nested_folder_id = queries::add_watch_folder(&conn, &nested_folder.to_string_lossy())?;
            queries::insert_track(&conn, &track_for_path(&parent_track_path))?;
            queries::insert_track(&conn, &track_for_path(&nested_track_path))?;
        }

        assert!(
            remove_watch_folder_blocking(&db, parent_folder_id),
            "existing parent watch folder should be removed successfully"
        );

        let conn = db.lock().unwrap_or_else(PoisonError::into_inner);
        let remaining_watch_folders = queries::get_watch_folders(&conn)?;
        assert_eq!(remaining_watch_folders.len(), 1);
        assert_eq!(remaining_watch_folders[0].id, nested_folder_id);
        assert_eq!(
            remaining_watch_folders[0].path,
            nested_folder.to_string_lossy()
        );

        let remaining_track_paths = queries::get_all_file_paths(&conn)?;
        assert!(
            remaining_track_paths.contains(&parent_track_path.to_string_lossy().into_owned()),
            "unwatching a folder does not delete tracks"
        );
        assert!(
            remaining_track_paths.contains(&nested_track_path.to_string_lossy().into_owned()),
            "track under still-registered nested watch folder should remain"
        );

        drop(conn);
        scan_dir.close()?;
        Ok(())
    }

    /// No other test reserves a scan, so the process-wide count starts at zero.
    #[test]
    fn scan_admission_caps_concurrent_scans() {
        let first = ScanAdmission::reserve().expect("first scan admitted");
        let second = ScanAdmission::reserve().expect("second scan admitted");
        assert!(ScanAdmission::reserve().is_none());
        drop(first);
        let third = ScanAdmission::reserve().expect("a released slot is reused");
        drop((second, third));
    }
}
