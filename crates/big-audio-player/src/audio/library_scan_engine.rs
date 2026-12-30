//! Adds the songs of the music folders to the library, on a worker thread.
//!
//! It never removes a song whose file is gone, and reads a known song again
//! only when its size or time changed. Songs are written 64 at a time and read
//! before the database is locked, so what was added stays when a later file
//! fails.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use big_media_data::db::models::Track;
use big_media_data::db::{DbHandle, queries, unavailable};
use big_media_data::library::{metadata, scanner};

/// Why a scan left a file or a folder out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeftOut {
    /// The folder is not there, as on an unplugged drive.
    FolderMissing,
    /// The walk ended before the folder did.
    FolderIncomplete,
    /// The person may not read the folder.
    FolderLocked,
    /// The file could not be read as audio.
    Unreadable,
}
/// What a scan left out; names past [`MAX_NAMED_PROBLEMS`] are only counted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanProblems {
    pub named: Vec<(String, LeftOut)>,
    pub count: usize,
}
const MAX_NAMED_PROBLEMS: usize = 100;

/// Live counters need no UI-thread mutex.
#[derive(Debug, Default)]
pub struct ScanControl {
    pub cancelled: AtomicBool,
    pub finished: AtomicBool,
    pub failed: AtomicBool,
    /// Songs in the scanned folders; 0 until all of them were walked.
    pub total: AtomicUsize,
    pub examined: AtomicUsize,
    pub imported: AtomicUsize,
    pub updated: AtomicUsize,
    pub skipped: AtomicUsize,
    /// Songs of the library whose files are gone from the scanned folders.
    pub missing: AtomicUsize,
    /// Taken only for a push or a copy.
    problems: Mutex<ScanProblems>,
    /// What the files of the songs read again hold.
    retagged: Mutex<Vec<Track>>,
    /// The person closed the progress window while the scan ran.
    pub in_background: AtomicBool,
}
impl ScanControl {
    pub fn problems(&self) -> ScanProblems {
        self.problems
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn take_retagged(&self) -> Vec<Track> {
        std::mem::take(&mut self.retagged.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn leave_out(&self, path: &str, reason: LeftOut) {
        log::warn!("library scan: {path} left out: {reason:?}");
        match reason {
            LeftOut::FolderMissing | LeftOut::FolderIncomplete => {
                self.failed.store(true, Ordering::Release);
            }
            LeftOut::FolderLocked | LeftOut::Unreadable => {
                self.skipped.fetch_add(1, Ordering::Relaxed);
            }
        }
        let mut problems = self.problems.lock().unwrap_or_else(PoisonError::into_inner);
        problems.count += 1;
        if problems.named.len() < MAX_NAMED_PROBLEMS {
            problems.named.push((path.to_owned(), reason));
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

/// Leave to run one of [`MAX_SCANS`] scans. Closing the player waits for it.
pub(crate) struct ScanPermit {
    _drain: big_media_data::background::OperationGuard,
}
impl ScanPermit {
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
impl Drop for ScanPermit {
    fn drop(&mut self) {
        ACTIVE_SCANS.fetch_sub(1, Ordering::AcqRel);
    }
}
fn lock_db<'a>(
    db: &'a DbHandle,
    cancelled: &AtomicBool,
) -> Result<MutexGuard<'a, rusqlite::Connection>, String> {
    big_media_data::db::lock_within(db, big_media_data::db::BACKGROUND_LOCK_WAIT, cancelled)
        .map_err(|error| {
            match error {
                big_media_data::Error::Cancelled => "Scan cancelled",
                big_media_data::Error::Io(_) => "Library busy",
                _ => "Library connection failed",
            }
            .to_owned()
        })
}
/// Import the songs of those of `folders` still watched. A folder that cannot
/// be read is left out and the others still scanned.
///
/// # Errors
///
/// The scan is cancelled, or the library cannot be read or written; the
/// batches before that stay.
pub(crate) fn scan_folders(
    db: &DbHandle,
    folders: &[String],
    control: &ScanControl,
) -> Result<(), String> {
    let cancelled = &control.cancelled;
    let mut files = Vec::new();
    let mut walked_whole = Vec::new();
    for folder in folders {
        if cancelled.load(Ordering::Acquire) {
            return Err("Scan cancelled".into());
        }
        // Removed since the scan was asked for.
        if !queries::is_watched(&*lock_db(db, cancelled)?, folder)
            .map_err(|_| "Could not read watch folders")?
        {
            continue;
        }
        if let Some(reason) = unopened(&big_media_engines::url::media_path(folder)) {
            control.leave_out(folder, reason);
            continue;
        }
        let walked = scanner::visit_audio_files_cancellable(folder, cancelled, |path| {
            files.push(big_media_engines::url::path_text(path).into_owned());
            Ok(())
        });
        match walked {
            Ok(locked) => {
                for path in locked {
                    let path = big_media_engines::url::path_text(&path);
                    control.leave_out(&path, LeftOut::FolderLocked);
                }
                walked_whole.push(big_media_engines::url::media_path(folder));
            }
            Err(big_media_data::Error::Cancelled) => return Err("Scan cancelled".into()),
            Err(_) => control.leave_out(folder, LeftOut::FolderIncomplete),
        }
    }
    // A folder and one inside it can both be watched.
    files.sort_unstable();
    files.dedup();
    control.total.store(files.len(), Ordering::Release);
    let known = queries::get_all_file_paths(&*lock_db(db, cancelled)?)
        .map_err(|_| "Could not read the library")?;
    let missing = known.iter().filter(|path| {
        files.binary_search(path).is_err()
            && walked_whole
                .iter()
                .any(|folder| big_media_engines::url::media_path(path).starts_with(folder))
            && unavailable::availability(path) == unavailable::Availability::Missing
    });
    control.missing.store(missing.count(), Ordering::Release);
    import_new_and_changed(db, files, control).map_err(|error| {
        log::warn!("library scan ended early: {error}");
        "Scan incomplete; confirmed batches were kept".to_owned()
    })
}

/// Why `folder` does not open, if it does not.
fn unopened(folder: &Path) -> Option<LeftOut> {
    use std::io::ErrorKind::{NotADirectory, NotFound, PermissionDenied};
    let error = std::fs::read_dir(folder).err()?;
    log::warn!("{} does not open: {error}", folder.display());
    Some(match error.kind() {
        NotFound | NotADirectory => LeftOut::FolderMissing,
        PermissionDenied => LeftOut::FolderLocked,
        _ => LeftOut::FolderIncomplete,
    })
}

fn import_new_and_changed(
    db: &DbHandle,
    files: Vec<String>,
    control: &ScanControl,
) -> big_media_data::Result<()> {
    let mut pending: Vec<ScannedFile> = Vec::with_capacity(BATCH);
    let mut files = files.into_iter();
    loop {
        let looked_up: Vec<String> = files.by_ref().take(BATCH).collect();
        if looked_up.is_empty() {
            return import_scan_batch(db, &pending, control);
        }
        let stamps = {
            let conn = lock_db(db, &control.cancelled).map_err(std::io::Error::other)?;
            queries::get_file_stamps(&conn, &looked_up)?
        };
        for (path, stamp) in looked_up.into_iter().zip(stamps) {
            if let Some(stamp) = stamp {
                let now = metadata::FileStamp::of(&big_media_engines::url::media_path(&path));
                if now == stamp {
                    control.examined.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
            }
            pending.push(ScannedFile {
                path,
                known: stamp.is_some(),
            });
            if pending.len() == BATCH {
                import_scan_batch(db, &std::mem::take(&mut pending), control)?;
            }
        }
    }
}

/// Most songs one transaction writes.
const BATCH: usize = 64;

struct ScannedFile {
    path: String,
    /// The library holds the song, read from an older state of the file.
    known: bool,
}

/// Probe `files` and commit the readable ones as one batch. Each probe waits on
/// ffprobe (and ffmpeg for embedded art), so up to four run at once: one at a
/// time imported 13 files a second.
fn import_scan_batch(
    db: &DbHandle,
    files: &[ScannedFile],
    control: &ScanControl,
) -> big_media_data::Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    let cancelled = &control.cancelled;
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
    let probes: Vec<_> = std::thread::scope(|scope| {
        let handles: Vec<_> = files
            .chunks(files.len().div_ceil(workers))
            .map(|chunk| {
                scope.spawn(move || {
                    chunk
                        .iter()
                        .map(|file| {
                            let probe =
                                metadata::read_track_metadata_cancellable(&file.path, cancelled);
                            control.examined.fetch_add(1, Ordering::Relaxed);
                            (file, probe)
                        })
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
    let mut retagged = Vec::new();
    for (file, probe) in probes {
        match probe {
            Ok(track) => {
                if file.known {
                    retagged.push(track.clone());
                }
                batch.push(track);
            }
            Err(big_media_data::Error::Cancelled) => {
                return Err(big_media_data::Error::Cancelled);
            }
            Err(_) => control.leave_out(&file.path, LeftOut::Unreadable),
        }
    }
    insert_scan_batch(db, &batch, cancelled)?;
    control
        .imported
        .fetch_add(batch.len() - retagged.len(), Ordering::Release);
    control.updated.fetch_add(retagged.len(), Ordering::Release);
    control
        .retagged
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .extend(retagged);
    Ok(())
}
fn insert_scan_batch(
    db: &DbHandle,
    tracks: &[Track],
    cancelled: &AtomicBool,
) -> std::io::Result<()> {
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
        .map_err(|_| std::io::Error::other("Library commit failed"))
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
    use big_media_data::Result as MediaResult;
    use big_media_data::db::models::Track;
    use big_media_data::db::{DbHandle, schema};
    use rusqlite::Connection;
    use std::fs;

    fn watch(db: &DbHandle, folder: &str) {
        let conn = db.lock().unwrap_or_else(PoisonError::into_inner);
        queries::add_watch_folder(&conn, folder).expect("watched folder");
    }

    /// Scan `folder` alone: the songs imported and the files skipped.
    fn scan_one(db: &DbHandle, folder: &str) -> Result<(usize, usize), String> {
        watch(db, folder);
        let control = ScanControl::default();
        scan_folders(db, &[folder.to_owned()], &control)?;
        Ok((
            control.imported.load(Ordering::Acquire),
            control.skipped.load(Ordering::Acquire),
        ))
    }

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

        let scan_result = scan_one(&db, &scan_folder.to_string_lossy())?;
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
        let scanned = scan_one(&db, &scan_dir.path().to_string_lossy());
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755))?;
        assert_eq!(scanned, Ok((2, 1)));
        Ok(())
    }

    /// An unplugged drive's folder comes first in path order.
    #[test]
    fn missing_folder_leaves_others_scanned() -> std::result::Result<(), Box<dyn std::error::Error>>
    {
        let db = memory_library_db()?;
        let scan_dir = tempfile::tempdir()?;
        let missing = scan_dir.path().join("a").to_string_lossy().into_owned();
        let present = scan_dir.path().join("b");
        fs::create_dir(&present)?;
        fs::write(present.join("song.wav"), silent_wav_file_bytes(800))?;
        fs::write(present.join("damaged.mp3"), b"not audio")?;

        let control = ScanControl::default();
        let folders = [missing.clone(), present.to_string_lossy().into_owned()];
        for folder in &folders {
            watch(&db, folder);
        }
        scan_folders(&db, &folders, &control)?;

        assert_eq!(control.imported.load(Ordering::Acquire), 1);
        assert_eq!(control.total.load(Ordering::Acquire), 2);
        assert_eq!(control.examined.load(Ordering::Acquire), 2);
        assert!(control.failed.load(Ordering::Acquire));
        let damaged = present.join("damaged.mp3").to_string_lossy().into_owned();
        assert_eq!(
            control.problems(),
            ScanProblems {
                named: vec![
                    (missing, LeftOut::FolderMissing),
                    (damaged, LeftOut::Unreadable)
                ],
                count: 2,
            }
        );
        Ok(())
    }

    /// Guards: a changed file keeps what the person gave the
    /// song, and an unchanged one is not read.
    #[test]
    fn rescan_reads_changed_files_only() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let db = memory_library_db()?;
        let scan_dir = tempfile::tempdir()?;
        let folder = scan_dir.path().to_string_lossy().into_owned();
        let changed = scan_dir.path().join("changed.wav");
        for name in ["changed.wav", "same.wav"] {
            fs::write(scan_dir.path().join(name), silent_wav_file_bytes(800))?;
        }
        assert_eq!(scan_one(&db, &folder), Ok((2, 0)));
        {
            let conn = db.lock().unwrap_or_else(PoisonError::into_inner);
            // Only a second read would bring the unchanged song's own title back.
            conn.execute_batch(
                "UPDATE tracks SET rating = 4, play_count = 7, date_added = 11, title = 'Old';",
            )?;
            let ids: Vec<i64> = queries::get_library_tracks(&conn, &[], "", None)?
                .iter()
                .map(|track| track.id)
                .collect();
            queries::create_playlist_with_tracks(&conn, "Kept", &ids)?;
        }
        fs::write(&changed, silent_wav_file_bytes(1600))?;

        let control = ScanControl::default();
        scan_folders(&db, &[folder], &control)?;

        assert_eq!(control.imported.load(Ordering::Acquire), 0);
        assert_eq!(control.updated.load(Ordering::Acquire), 1);
        assert_eq!(control.take_retagged().len(), 1);
        let conn = db.lock().unwrap_or_else(PoisonError::into_inner);
        let song = |path: &Path| {
            queries::get_track_by_path(&conn, &path.to_string_lossy())
                .unwrap()
                .unwrap()
        };
        let read_again = song(&changed);
        assert_eq!(read_again.title, None);
        assert_eq!(read_again.file_size, Some(44 + 3200));
        assert_eq!(
            (
                read_again.rating,
                read_again.play_count,
                read_again.date_added
            ),
            (4, 7, 11)
        );
        assert_eq!(
            song(&scan_dir.path().join("same.wav")).title.as_deref(),
            Some("Old")
        );
        let playlist = queries::get_all_playlists(&conn)?[0].id;
        assert_eq!(queries::get_playlist_tracks(&conn, playlist)?.len(), 2);
        Ok(())
    }

    /// A folder past the path limit ends the walk; the songs found before it stay.
    #[test]
    fn failed_walk_keeps_found_songs() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let db = memory_library_db()?;
        let scan_dir = tempfile::tempdir()?;
        // Two chains of folders within the limit, joined into one beyond it.
        // Some disks list by a hash of the name: names that differ at each
        // level put a song before the folder in one of them.
        let mut ends = Vec::new();
        for chain in ["scan", "tail"] {
            let mut folder = scan_dir.path().join(chain);
            for level in 0..10 {
                fs::create_dir(&folder)?;
                fs::write(
                    folder.join(format!("a{level}.wav")),
                    silent_wav_file_bytes(800),
                )?;
                let next = folder.join(format!("{level}{}", "d".repeat(239)));
                fs::create_dir(&next)?;
                fs::write(
                    folder.join(format!("z{level}.wav")),
                    silent_wav_file_bytes(800),
                )?;
                folder = next.join("in");
            }
            ends.push(folder);
        }
        big_os_kit::file_io::rename(scan_dir.path().join("tail"), &ends[0])?;

        let control = ScanControl::default();
        let folder = scan_dir.path().join("scan");
        let folder = folder.to_string_lossy().into_owned();
        watch(&db, &folder);
        scan_folders(&db, std::slice::from_ref(&folder), &control)?;
        assert_eq!(
            control.problems().named,
            [(folder, LeftOut::FolderIncomplete)]
        );
        assert!(control.failed.load(Ordering::Acquire));
        assert!(control.imported.load(Ordering::Acquire) > 0);
        Ok(())
    }

    /// Guards: the library keeps a name in an older encoding, as a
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
        let folder = scan_dir.path().to_string_lossy().into_owned();
        watch(&db, &folder);
        scan_folders(&db, &[folder], &control)?;
        assert_eq!(control.imported.load(Ordering::Acquire), 2);
        assert!(!control.failed.load(Ordering::Acquire));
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

    /// Guards: the limit is on a folder's name, not on its
    /// percent-encoded text, which is up to three times as long.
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

    /// Guards: a folder removed while a scan runs stays removed.
    #[test]
    fn removed_folder_stays_removed() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let db = memory_library_db()?;
        let scan_dir = tempfile::tempdir()?;
        fs::write(scan_dir.path().join("song.wav"), silent_wav_file_bytes(800))?;
        let folder = scan_dir.path().to_string_lossy().into_owned();
        scan_folders(&db, &[folder], &ScanControl::default())?;
        let conn = db.lock().unwrap_or_else(PoisonError::into_inner);
        assert!(queries::get_watch_folders(&conn)?.is_empty());
        assert!(queries::get_all_file_paths(&conn)?.is_empty());
        Ok(())
    }

    /// Guards: a folder the person may not read is not reported as
    /// one on a drive to connect.
    #[test]
    fn locked_folder_is_told_from_missing() -> std::result::Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let db = memory_library_db()?;
        let scan_dir = tempfile::tempdir()?;
        let locked = scan_dir.path().join("locked");
        fs::create_dir_all(locked.join("music"))?;
        let folders = [
            locked.clone(),
            locked.join("music"),
            scan_dir.path().join("gone"),
        ]
        .map(|folder| folder.to_string_lossy().into_owned());
        for folder in &folders {
            watch(&db, folder);
        }
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000))?;
        let control = ScanControl::default();
        let scanned = scan_folders(&db, &folders, &control);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755))?;
        scanned?;
        let reasons: Vec<LeftOut> = control
            .problems()
            .named
            .iter()
            .map(|named| named.1)
            .collect();
        assert_eq!(
            reasons,
            [
                LeftOut::FolderLocked,
                LeftOut::FolderLocked,
                LeftOut::FolderMissing
            ]
        );
        Ok(())
    }

    /// No other test reserves a scan, so the process-wide count starts at zero.
    #[test]
    fn scan_admission_caps_concurrent_scans() {
        let first = ScanPermit::reserve().expect("first scan runs");
        let second = ScanPermit::reserve().expect("second scan runs");
        assert!(ScanPermit::reserve().is_none());
        drop(first);
        let third = ScanPermit::reserve().expect("a scan ended");
        drop((second, third));
    }
}
