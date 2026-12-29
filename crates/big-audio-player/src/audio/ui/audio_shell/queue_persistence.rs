//! Writes the queue to the library's database, one save at a time and always
//! the newest queue. A save that failed stays marked, so that closing the
//! window can ask about it.

use std::sync::Mutex;

use big_media_data::db::queries_advanced::{
    QueueSession, load_queue_session, save_queue_positions, save_queue_session,
};
use big_media_data::deferred::{Phase, Status};

use super::*;

#[derive(Default)]
struct State {
    desired: Option<QueueSession>,
    /// The current music and podcast entries to save when `desired` is `None`.
    positions: (Option<usize>, Option<usize>),
    /// The library holds the tracks of the last session given to `replace`.
    tracks_saved: bool,
    revision: u64,
    saved: u64,
    writing: bool,
    loaded: bool,
    failed: bool,
    /// Why the library could not be opened; the banner states it instead of the save failure.
    open_failure: Option<String>,
}

#[derive(Clone)]
pub(super) struct QueuePersistence {
    db: Option<DbHandle>,
    state: Arc<Mutex<State>>,
    changes: async_channel::Sender<()>,
}

impl QueuePersistence {
    pub(super) fn new() -> (Self, async_channel::Receiver<()>) {
        let (changes, receiver) = async_channel::bounded(1);
        (
            Self {
                db: None,
                state: Arc::new(Mutex::new(State::default())),
                changes,
            },
            receiver,
        )
    }

    pub(super) fn bind_failure_banner(
        &self,
        banner: &adw::Banner,
        updates: async_channel::Receiver<()>,
    ) {
        let state = Arc::downgrade(&self.state);
        let banner = banner.downgrade();
        glib::spawn_future_local(async move {
            while updates.recv().await.is_ok() {
                let (Some(state), Some(banner)) = (state.upgrade(), banner.upgrade()) else {
                    break;
                };
                let state = state.lock().unwrap_or_else(PoisonError::into_inner);
                banner.set_revealed(state.failed);
                // A hidden banner keeps no text: screen readers read it anyway.
                if !state.failed {
                    banner.set_title("");
                    banner.set_button_label(None);
                } else if let Some(cause) = &state.open_failure {
                    banner.set_title(
                        &i18n("The music library could not be opened: {}").replace("{}", cause),
                    );
                    banner.set_button_label(Some(&i18n("Retry")));
                } else if !state.loaded {
                    banner.set_title(&i18n(
                        "The saved playback queue could not be read. It was kept.",
                    ));
                    banner.set_button_label(Some(&i18n("Try Again")));
                } else {
                    banner.set_title(&i18n(
                        "The playback queue could not be saved. Your previous saved queue was kept.",
                    ));
                    banner.set_button_label(Some(&i18n("Retry Saving")));
                }
            }
        });
    }

    pub(super) fn status(&self) -> Status {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        Status {
            phase: if state.failed {
                Phase::Failed
            } else if state.writing {
                Phase::Saving
            } else if state.revision != state.saved {
                Phase::Pending
            } else {
                Phase::Saved
            },
            revision: state.revision,
            saved_revision: state.saved,
        }
    }

    pub(super) fn unsaved(&self) -> bool {
        let status = self.status();
        status.revision != status.saved_revision
    }

    /// The saved queue was read, and edits of it are saved.
    pub(super) fn is_loaded(&self) -> bool {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.loaded
    }

    /// `restored` says whether the saved queue was read; until it is, saves are
    /// refused so they cannot replace a queue the person has not seen.
    pub(super) fn loaded(&mut self, writer: DbHandle, restored: bool) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        // A second attempt that read nothing does not undo one that did.
        if state.loaded && !restored {
            return;
        }
        self.db = Some(writer);
        state.loaded = restored;
        state.failed = !restored;
        state.open_failure = None;
        drop(state);
        let _ = self.changes.try_send(());
        if restored {
            self.retry();
        }
    }

    /// Saves stay refused until a retry opens the library. Startup and Retry
    /// can both be opening it: once one has, the other's failure is stale.
    pub(super) fn open_failed(&self, cause: String) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.loaded {
            return;
        }
        state.failed = true;
        state.open_failure = Some(cause);
        drop(state);
        let _ = self.changes.try_send(());
    }

    pub(super) fn replace(&self, session: QueueSession) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.desired = Some(session);
        state.tracks_saved = false;
        state.revision += 1;
        drop(state);
        self.retry();
    }

    /// Save the current entries alone. False, with nothing done, until the
    /// tracks they number were given to [`Self::replace`].
    pub(super) fn reposition(&self, music: Option<usize>, podcasts: Option<usize>) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(session) = &mut state.desired {
            session.music.current = music;
            session.podcasts.current = podcasts;
        } else if state.tracks_saved {
            state.positions = (music, podcasts);
        } else {
            return false;
        }
        state.revision += 1;
        drop(state);
        self.retry();
        true
    }

    pub(super) fn retry(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.writing || !state.loaded || state.revision == state.saved {
            return;
        }
        let Some(db) = self.db.clone() else {
            state.failed = true;
            let _ = self.changes.try_send(());
            return;
        };
        state.writing = true;
        state.failed = false;
        drop(state);
        let _ = self.changes.try_send(());
        let owner = self.clone();
        let queued = big_media_data::background::submit(move || {
            loop {
                let (session, (music, podcasts), revision) = {
                    let state = owner.state.lock().unwrap_or_else(PoisonError::into_inner);
                    (state.desired.clone(), state.positions, state.revision)
                };
                let result = {
                    let conn = db.lock().unwrap_or_else(PoisonError::into_inner);
                    match &session {
                        Some(session) => save_queue_session(&conn, session),
                        None => save_queue_positions(&conn, music, podcasts),
                    }
                };
                let mut state = owner.state.lock().unwrap_or_else(PoisonError::into_inner);
                if result.is_ok() {
                    state.saved = revision;
                    if state.revision != revision {
                        continue;
                    }
                    state.desired = None;
                    state.tracks_saved = true;
                } else {
                    state.failed = true;
                }
                state.writing = false;
                let _ = owner.changes.try_send(());
                break;
            }
        });
        if queued.is_err() {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.writing = false;
            state.failed = true;
            let _ = self.changes.try_send(());
        }
    }

    pub(super) fn load(&self, sender: &ComponentSender<AudioShell>) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.loaded {
            drop(state);
            self.retry();
            return;
        }
        // The banner comes back with the result if this attempt fails too.
        state.failed = false;
        drop(state);
        let _ = self.changes.try_send(());
        let writer = self.db.clone();
        let input = sender.input_sender().clone();
        spawn_blocking_result(
            move || {
                let (writer, reader) = if let Some(writer) = writer {
                    (writer, None)
                } else {
                    let writer = db::open_database().map_err(|error| error.to_string())?;
                    let reader = db::open_read_connection()
                        .map_err(|error| {
                            log::warn!("library reads share the writer connection: {error}");
                        })
                        .ok();
                    (writer, reader)
                };
                let session =
                    load_queue_session(&writer.lock().unwrap_or_else(PoisonError::into_inner))
                        .map_err(|error| log::warn!("the saved queue could not be read: {error}"))
                        .ok();
                Ok(RestoredQueue {
                    writer,
                    reader,
                    session,
                })
            },
            move |result| {
                let _ = input.send(AudioShellInput::QueueRestored(result));
            },
        );
    }
}

/// The database connections and saved queue that [`QueuePersistence::load`]
/// opened and read off the GTK thread.
#[derive(Debug)]
pub struct RestoredQueue {
    pub(super) writer: DbHandle,
    /// Opened only with the writer; `None` when reads must share the writer.
    pub(super) reader: Option<DbHandle>,
    /// `None` when the saved queue could not be read.
    pub(super) session: Option<QueueSession>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use big_media_data::db::queries_advanced::SavedQueue;

    fn wait_for_result(owner: &QueuePersistence) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while matches!(owner.status().phase, Phase::Saving | Phase::Pending) {
            assert!(
                std::time::Instant::now() < deadline,
                "queue save never completed"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn session(path: &str) -> QueueSession {
        QueueSession {
            music: SavedQueue {
                tracks: vec![Track::new_external_path(path)],
                current: Some(0),
            },
            podcasts: SavedQueue::default(),
        }
    }

    #[test]
    fn late_open_failure_ignored() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        db::schema::run_migrations(&conn).unwrap();
        let (mut owner, _updates) = QueuePersistence::new();
        owner.loaded(Arc::new(Mutex::new(conn)), true);
        owner.open_failed("database is locked".into());
        assert_eq!(owner.status().phase, Phase::Saved);
        let unread = rusqlite::Connection::open_in_memory().unwrap();
        owner.loaded(Arc::new(Mutex::new(unread)), false);
        assert_eq!(owner.status().phase, Phase::Saved);
    }

    #[test]
    fn open_failure_holds_queue_saves() {
        let (mut owner, _updates) = QueuePersistence::new();
        owner.open_failed("database is locked".into());
        owner.replace(session("/held.flac"));
        assert_eq!(owner.status().phase, Phase::Failed);
        assert!(owner.unsaved());
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        db::schema::run_migrations(&conn).unwrap();
        let db = Arc::new(Mutex::new(conn));
        owner.loaded(db.clone(), true);
        wait_for_result(&owner);
        assert!(!owner.unsaved());
        assert!(owner.state.lock().unwrap().open_failure.is_none());
        assert_eq!(
            load_queue_session(&db.lock().unwrap())
                .unwrap()
                .music
                .tracks[0]
                .file_path,
            "/held.flac"
        );
    }

    /// Guards: recovery: an edit made while the saved queue is unread waits,
    /// and Retry reads that queue first.
    #[test]
    fn unread_queue_is_never_replaced() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        db::schema::run_migrations(&conn).unwrap();
        save_queue_session(&conn, &session("/saved.flac")).unwrap();
        let db = Arc::new(Mutex::new(conn));
        let (mut owner, _updates) = QueuePersistence::new();
        owner.loaded(db.clone(), false);
        owner.replace(session("/edit.flac"));
        assert_eq!(owner.status().phase, Phase::Failed);
        assert!(owner.unsaved());
        // A save queued by mistake would run before this job.
        big_media_data::background::submit(|| {}).unwrap();
        while big_media_data::background::pending() > 0 {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let kept = load_queue_session(&db.lock().unwrap()).unwrap();
        assert_eq!(kept.music.tracks[0].file_path, "/saved.flac");
    }

    #[test]
    fn position_is_saved_without_tracks() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        db::schema::run_migrations(&conn).unwrap();
        let db = Arc::new(Mutex::new(conn));
        let (mut owner, _updates) = QueuePersistence::new();
        owner.loaded(db.clone(), true);
        assert!(!owner.reposition(Some(0), None), "no tracks saved yet");
        assert!(!owner.unsaved());
        let mut queue = session("/a.flac");
        queue.music.tracks.push(Track::new_external_path("/b.flac"));
        let lock = db.lock().unwrap();
        owner.replace(queue);
        assert!(owner.reposition(Some(1), None), "joins the waiting save");
        drop(lock);
        wait_for_result(&owner);
        let saved = || load_queue_session(&db.lock().unwrap()).unwrap().music;
        assert_eq!(saved().current, Some(1));
        db.lock()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER tracks_stay BEFORE DELETE ON playback_queue_items
                 BEGIN SELECT RAISE(ABORT, 'tracks written again'); END;",
            )
            .unwrap();
        assert!(owner.reposition(Some(0), None));
        wait_for_result(&owner);
        assert_eq!(owner.status().phase, Phase::Saved);
        assert_eq!((saved().current, saved().tracks.len()), (Some(0), 2));
    }

    #[test]
    fn newest_edit_wins_and_retries() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        db::schema::run_migrations(&conn).unwrap();
        let db = Arc::new(Mutex::new(conn));
        let (mut owner, _updates) = QueuePersistence::new();
        owner.loaded(db.clone(), true);
        let lock = db.lock().unwrap();
        lock.execute_batch(
            "CREATE TEMP TABLE write_count (value INTEGER);
            CREATE TEMP TRIGGER count_queue_writes AFTER INSERT ON playback_queue_items
            WHEN NEW.queue_name='music' BEGIN INSERT INTO write_count VALUES(1); END;",
        )
        .unwrap();
        for index in 0..1000 {
            owner.replace(session(&format!("/{index}.flac")));
        }
        assert!(owner.unsaved());
        assert!(big_media_data::background::pending() > 0);
        drop(lock);
        wait_for_result(&owner);
        assert!(!owner.unsaved());
        let writes: i64 = db
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM write_count", [], |row| row.get(0))
            .unwrap();
        assert!(
            writes <= 2,
            "1000 edits should retain only the active and newest save, got {writes}"
        );
        assert_eq!(
            load_queue_session(&db.lock().unwrap())
                .unwrap()
                .music
                .tracks[0]
                .file_path,
            "/999.flac"
        );
        db.lock()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER fail_queue BEFORE INSERT ON playback_queue_items
            BEGIN SELECT RAISE(ABORT, 'write failed'); END;",
            )
            .unwrap();
        owner.replace(session("/new.flac"));
        wait_for_result(&owner);
        assert_eq!(owner.status().phase, Phase::Failed);
        assert!(owner.unsaved());
        assert_eq!(
            load_queue_session(&db.lock().unwrap())
                .unwrap()
                .music
                .tracks[0]
                .file_path,
            "/999.flac"
        );
        db.lock()
            .unwrap()
            .execute_batch("DROP TRIGGER fail_queue")
            .unwrap();
        owner.retry();
        wait_for_result(&owner);
        assert!(!owner.unsaved());
        assert_eq!(
            load_queue_session(&db.lock().unwrap())
                .unwrap()
                .music
                .tracks[0]
                .file_path,
            "/new.flac"
        );
    }
}
