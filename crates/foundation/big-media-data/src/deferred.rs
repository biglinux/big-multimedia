//! Observable, coalesced background saves for small private state documents.
//! Callers provide the exact bytes they loaded; comparison and publication occur
//! under one cooperating-writer lock. This is not a user-document overwrite API.
//! Saves are atomic but not fsynced: losing the last seconds of player state to
//! a power cut is acceptable, a sync per edit is not.
use big_os_kit::{file_io, storage};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// Per-document allocation/read limit. Larger user documents need their own policy.
pub const MAX_BYTES: usize = 1024 * 1024;
/// Acknowledged phase, never inferred from merely submitting a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// The latest local generation is written (the kernel flushes it later).
    Saved,
    /// An admitted or superseding save is pending.
    Pending,
    /// A transaction is running outside the UI thread.
    Saving,
    /// Save failed or the loaded document was invalid; edits remain in memory.
    Failed,
}
/// Snapshot for presentation. It contains no paths, document bytes or credentials.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// Current state of persistence.
    pub phase: Phase,
    /// Latest locally edited generation.
    pub revision: u64,
    /// Last generation written to the file.
    pub saved_revision: u64,
}
struct State {
    expected: Option<Vec<u8>>,
    desired: Option<Vec<u8>>,
    revision: u64,
    saved_revision: u64,
    queued: bool,
    blocked: bool,
    invalid_update: bool,
    phase: Phase,
}
/// Combines this process's change with another process's save, for a
/// document two windows may edit: `(base, ours, theirs)`, where `base` is what
/// this process's state derives from, `ours` the state to save and `theirs`
/// the file as the save finds it (`None`: no file). `None` refuses the save.
pub type Merge = fn(Option<&[u8]>, &[u8], Option<&[u8]>) -> Option<Vec<u8>>;

/// Shared persistence owner. Workers retain it until completion, independent of widgets.
#[derive(Clone)]
pub struct Document {
    path: Arc<Path>,
    state: Arc<Mutex<State>>,
    merge: Option<Merge>,
}
impl std::fmt::Debug for Document {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeferredDocument")
            .field("status", &self.status())
            .finish_non_exhaustive()
    }
}
static OBSERVED: std::sync::OnceLock<Mutex<Vec<std::sync::Weak<Mutex<State>>>>> =
    std::sync::OnceLock::new();
/// Whether any live independent document has an unsaved/rejected update. Weak
/// owners do not retain private bytes after the document and its worker are gone.
pub fn any_unsaved() -> bool {
    let refs = OBSERVED
        .get()
        .map_or_default(|items| items.lock().unwrap_or_else(PoisonError::into_inner).clone());
    refs.iter()
        .filter_map(std::sync::Weak::upgrade)
        .any(|owner| {
            let s = owner.lock().unwrap_or_else(PoisonError::into_inner);
            s.invalid_update || s.revision != s.saved_revision
        })
}
impl Document {
    /// Construct with a validated, exact disk snapshot; None means confirmed missing.
    /// Does not access the filesystem or create directories.
    pub fn reviewed(path: PathBuf, expected: Option<Vec<u8>>) -> Self {
        let blocked = !path.is_absolute() || expected.as_ref().is_some_and(|v| v.len() > MAX_BYTES);
        let document = Self {
            merge: None,
            path: Arc::from(path),
            state: Arc::new(Mutex::new(State {
                desired: expected.clone(),
                expected,
                revision: 0,
                saved_revision: 0,
                queued: false,
                blocked,
                invalid_update: false,
                phase: if blocked { Phase::Failed } else { Phase::Saved },
            })),
        };
        let mut items = OBSERVED
            .get_or_init(|| Mutex::new(Vec::new()))
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        items.retain(|item| item.strong_count() > 0);
        items.push(Arc::downgrade(&document.state));
        document
    }
    /// Read the document at `path` with `decode`, which refuses bytes by returning
    /// `None`. A missing file starts from `T::default()`; an unreadable or refused
    /// one does too, with a blocked writer, so a corrupt file is never replaced by
    /// an empty document.
    pub fn load<T: Default>(path: PathBuf, decode: impl FnOnce(&[u8]) -> Option<T>) -> (T, Self) {
        match file_io::read_bounded_if_exists(&path, MAX_BYTES as u64) {
            Ok(None) => (T::default(), Self::reviewed(path, None)),
            Ok(Some(bytes)) => match decode(&bytes) {
                Some(value) => (value, Self::reviewed(path, Some(bytes))),
                None => (T::default(), Self::blocked(path)),
            },
            Err(_) => (T::default(), Self::blocked(path)),
        }
    }
    /// Combine a save with another process's change to the file through
    /// `merge`, instead of refusing it.
    #[must_use]
    pub fn merging(mut self, merge: Merge) -> Self {
        self.merge = Some(merge);
        self
    }
    /// Invalid/unreadable source: edits are session-only until the application reloads
    /// and explicitly resolves the conflict. Never silently overwrite malformed state.
    fn blocked(path: PathBuf) -> Self {
        let value = Self::reviewed(path, None);
        {
            let mut s = value.state.lock().unwrap_or_else(PoisonError::into_inner);
            s.blocked = true;
            s.phase = Phase::Failed;
        }
        value
    }
    /// Current acknowledged state, with no blocking disk work.
    pub fn status(&self) -> Status {
        let s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        Status {
            phase: s.phase,
            revision: s.revision,
            saved_revision: s.saved_revision,
        }
    }
    /// Record validated bytes and admit an asynchronous save. Newer edits replace
    /// only the pending bytes, never the currently running transaction's snapshot.
    ///
    /// # Errors
    ///
    /// `bytes` exceed the limit, the revision counter is exhausted, or
    /// [`Self::retry`] fails.
    pub fn replace(&self, bytes: Vec<u8>) -> io::Result<()> {
        if bytes.len() > MAX_BYTES {
            self.reject_update();
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "private state exceeds its limit",
            ));
        }
        {
            let mut s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            s.invalid_update = false;
            if s.desired.as_ref() != Some(&bytes) {
                s.revision = s
                    .revision
                    .checked_add(1)
                    .ok_or_else(|| io::Error::other("state generation exhausted"))?;
                s.desired = Some(bytes);
                // A running save may already have published `Saved` for the
                // previous generation; its worker requeues this one.
                s.phase = Phase::Pending;
            }
        }
        self.retry()
    }
    /// Record a rejected serialization/validation attempt without claiming that
    /// the rejected in-memory content was saved. A new valid replace clears it.
    pub fn reject_update(&self) {
        {
            let mut s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            s.invalid_update = true;
            s.phase = Phase::Failed;
        }
        crate::background::changed();
    }

    /// Retry a failed save. Never rebases onto an external writer's content
    /// without a [`Merge`]: a conflict then needs an explicit reload.
    ///
    /// # Errors
    ///
    /// The last update was rejected, the state on disk is blocked until a
    /// reload, or the save cannot be queued.
    pub fn retry(&self) -> io::Result<()> {
        let settled = {
            let mut s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if s.invalid_update {
                s.phase = Phase::Failed;
                Some(Err(io::Error::other(
                    "invalid local state; correct it before saving",
                )))
            } else if s.blocked {
                s.phase = Phase::Failed;
                Some(Err(io::Error::other(
                    "saved state is invalid or unavailable; reload before saving",
                )))
            } else if s.queued {
                return Ok(());
            } else if s.revision == s.saved_revision {
                s.phase = Phase::Saved;
                Some(Ok(()))
            } else {
                s.queued = true;
                s.phase = Phase::Pending;
                None
            }
        };
        if let Some(result) = settled {
            crate::background::changed();
            return result;
        }
        let owner = self.clone();
        let admitted = crate::background::submit(move || {
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| owner.transaction()));
            let success = matches!(result, Ok(Ok(())));
            let again = {
                let mut s = owner.state.lock().unwrap_or_else(PoisonError::into_inner);
                s.queued = false;
                if !success {
                    s.phase = Phase::Failed;
                }
                if s.invalid_update {
                    s.phase = Phase::Failed;
                }
                success && !s.invalid_update && s.revision != s.saved_revision
            };
            if again {
                let _ = owner.retry();
            }
        });
        if admitted.is_err() {
            {
                let mut s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                s.queued = false;
                s.phase = Phase::Failed;
            }
            crate::background::changed();
        }
        admitted
    }
    fn transaction(&self) -> io::Result<()> {
        let (expected, desired, revision) = {
            let mut s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            s.phase = Phase::Saving;
            (s.expected.clone(), s.desired.clone(), s.revision)
        };
        let parent = self
            .path
            .parent()
            .ok_or_else(|| io::Error::other("missing private directory"))?;
        std::fs::create_dir_all(parent)?;
        let _lock = storage::BigStorageFileLock::try_acquire(&self.path)?;
        if desired != expected {
            let ours = desired.ok_or_else(|| io::Error::other("no state submitted"))?;
            let theirs = file_io::read_bounded_if_exists(&self.path, MAX_BYTES as u64)?;
            let bytes = if theirs == expected {
                ours.clone()
            } else {
                let merge = self.merge.ok_or_else(|| {
                    io::Error::other("state changed in another instance; reload before saving")
                })?;
                merge(expected.as_deref(), &ours, theirs.as_deref()).ok_or_else(|| {
                    io::Error::other("state changed in another instance and could not be combined")
                })?
            };
            if bytes.len() > MAX_BYTES {
                return Err(io::Error::other(
                    "state changed in another instance and the combination exceeds its limit",
                ));
            }
            storage::atomic_write_private(&self.path, &bytes)?;
            // `expected` is what this process's state derives from: after a
            // merge the file also holds the other process's change, and the
            // next save merges again. Publication state only, not desired
            // values that may have changed during I/O; never held around a syscall.
            self.state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .expected = Some(ours);
        }
        let mut s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        s.saved_revision = revision;
        s.phase = if s.revision == revision {
            Phase::Saved
        } else {
            Phase::Pending
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn path(name: &str) -> PathBuf {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "deferred-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir(&p).unwrap();
        p.join(name)
    }
    fn drain(doc: &Document) {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while matches!(doc.status().phase, Phase::Pending | Phase::Saving)
            && std::time::Instant::now() < until
        {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(!matches!(
            doc.status().phase,
            Phase::Pending | Phase::Saving
        ));
    }
    #[test]
    fn newer_generations_survive_an_inflight_save() {
        let p = path("prefs.json");
        let doc = Document::reviewed(p.clone(), None);
        for n in 0..100 {
            doc.replace(n.to_string().into_bytes()).unwrap();
            // The saver may already have written this generation; Saved never
            // stands for an older one.
            let status = doc.status();
            assert!(
                status.phase != Phase::Saved || status.saved_revision == status.revision,
                "{status:?}"
            );
        }
        drain(&doc);
        assert_eq!(doc.status().phase, Phase::Saved);
        assert_eq!(std::fs::read(&p).unwrap(), b"99");
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }
    #[test]
    fn conflict_never_rebases_implicitly() {
        let p = path("prefs.json");
        std::fs::write(&p, b"before").unwrap();
        let doc = Document::reviewed(p.clone(), Some(b"before".to_vec()));
        std::fs::write(&p, b"external").unwrap();
        doc.replace(b"ours".to_vec()).unwrap();
        drain(&doc);
        assert_eq!(doc.status().phase, Phase::Failed);
        assert_eq!(std::fs::read(&p).unwrap(), b"external");
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }
    /// A merge that keeps every line of both sides, enough to see what reaches it.
    fn union(base: Option<&[u8]>, ours: &[u8], theirs: Option<&[u8]>) -> Option<Vec<u8>> {
        let lines = |bytes: Option<&[u8]>| {
            std::str::from_utf8(bytes.unwrap_or_default())
                .ok()
                .map(|text| {
                    text.lines()
                        .map(str::to_owned)
                        .collect::<std::collections::BTreeSet<_>>()
                })
        };
        let (base, ours, mut merged) = (lines(base)?, lines(Some(ours))?, lines(theirs)?);
        merged.extend(ours.difference(&base).cloned());
        merged.retain(|line| ours.contains(line) || !base.contains(line));
        Some(
            merged
                .into_iter()
                .collect::<Vec<_>>()
                .join("\n")
                .into_bytes(),
        )
    }
    #[test]
    fn merge_combines_another_instance_save() {
        let p = path("prefs.txt");
        std::fs::write(&p, b"a").unwrap();
        let doc = Document::reviewed(p.clone(), Some(b"a".to_vec())).merging(union);
        std::fs::write(&p, b"a\nb").unwrap();
        doc.replace(b"a\nc".to_vec()).unwrap();
        drain(&doc);
        assert_eq!(doc.status().phase, Phase::Saved);
        assert_eq!(std::fs::read(&p).unwrap(), b"a\nb\nc");
        // The next save starts from this process's own state, so the other
        // instance's line stays and this one's removal reaches the file.
        doc.replace(b"c".to_vec()).unwrap();
        drain(&doc);
        assert_eq!(std::fs::read(&p).unwrap(), b"b\nc");
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }
    #[test]
    fn oversized_merge_leaves_file() {
        let p = path("prefs.txt");
        std::fs::write(&p, b"a").unwrap();
        let doc = Document::reviewed(p.clone(), Some(b"a".to_vec())).merging(union);
        let theirs = format!("a\n{}", "t".repeat(MAX_BYTES / 2 + 1));
        std::fs::write(&p, &theirs).unwrap();
        doc.replace(format!("a\n{}", "o".repeat(MAX_BYTES / 2 + 1)).into_bytes())
            .unwrap();
        drain(&doc);
        assert_eq!(doc.status().phase, Phase::Failed);
        assert_eq!(std::fs::read(&p).unwrap(), theirs.as_bytes());
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }
    #[test]
    fn status_changes_without_a_job_wake_watchers() {
        let p = path("prefs.json");
        let doc = Document::reviewed(p.clone(), Some(b"same".to_vec()));
        let (heard, phases) = std::sync::mpsc::channel();
        let observed = doc.clone();
        let _watch = crate::background::watch(move || {
            let _ = heard.send(observed.status().phase);
        });
        let saw = |phase| phases.try_iter().any(|seen| seen == phase);
        doc.reject_update();
        assert!(saw(Phase::Failed));
        doc.replace(b"same".to_vec()).unwrap();
        assert!(saw(Phase::Saved));
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }
    #[test]
    fn load_blocks_refused_files() {
        let decode = |bytes: &[u8]| (bytes != b"corrupt").then(|| bytes.to_vec());
        let p = path("prefs.json");
        let (missing, doc) = Document::load(p.clone(), decode);
        assert!(missing.is_empty());
        assert_eq!(doc.status().phase, Phase::Saved);

        std::fs::write(&p, b"valid").unwrap();
        let (valid, doc) = Document::load(p.clone(), decode);
        assert_eq!(valid, b"valid");
        assert_eq!(doc.status().phase, Phase::Saved);

        std::fs::write(&p, b"corrupt").unwrap();
        let (refused, doc) = Document::load(p.clone(), decode);
        assert!(refused.is_empty());
        assert_eq!(doc.status().phase, Phase::Failed);
        assert!(doc.replace(Vec::new()).is_err());
        drain(&doc);
        assert_eq!(std::fs::read(&p).unwrap(), b"corrupt");

        std::fs::write(&p, vec![b'x'; MAX_BYTES + 1]).unwrap();
        let (oversized, doc) = Document::load(p.clone(), decode);
        assert!(oversized.is_empty());
        assert_eq!(doc.status().phase, Phase::Failed);
        assert!(doc.replace(b"new".to_vec()).is_err());

        std::fs::remove_file(&p).unwrap();
        std::fs::create_dir(&p).unwrap();
        let (unreadable, doc) = Document::load(p.clone(), decode);
        assert!(unreadable.is_empty());
        assert_eq!(doc.status().phase, Phase::Failed);
        assert!(doc.replace(b"new".to_vec()).is_err());
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }
    #[test]
    fn oversized_document_is_refused() {
        let p = path("prefs.json");
        let doc = Document::reviewed(p.clone(), Some(vec![b'x'; MAX_BYTES + 1]));
        assert_eq!(doc.status().phase, Phase::Failed);

        let doc = Document::reviewed(p.clone(), None);
        assert!(doc.replace(vec![b'x'; MAX_BYTES + 1]).is_err());
        assert_eq!(doc.status().phase, Phase::Failed);
        assert!(!p.exists());
        doc.replace(vec![b'x'; MAX_BYTES]).unwrap();
        drain(&doc);
        assert_eq!(doc.status().phase, Phase::Saved);
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }
    #[test]
    fn rejected_update_blocks_retry() {
        let p = path("prefs.json");
        let doc = Document::reviewed(p.clone(), None);
        doc.reject_update();
        assert!(any_unsaved());
        assert!(doc.retry().is_err());
        assert_eq!(doc.status().phase, Phase::Failed);
        doc.replace(b"valid".to_vec()).unwrap();
        drain(&doc);
        assert_eq!(std::fs::read(&p).unwrap(), b"valid");
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }
    #[test]
    fn refused_merge_leaves_file() {
        let p = path("prefs.txt");
        let doc = Document::reviewed(p.clone(), None).merging(|_, _, _| None);
        std::fs::write(&p, b"theirs").unwrap();
        doc.replace(b"ours".to_vec()).unwrap();
        drain(&doc);
        assert_eq!(doc.status().phase, Phase::Failed);
        assert!(any_unsaved());
        assert_eq!(std::fs::read(&p).unwrap(), b"theirs");
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }
    /// Guards: concurrency: a save never runs beside another process's.
    #[test]
    fn locked_document_is_left_alone() {
        let p = path("prefs.json");
        let doc = Document::reviewed(p.clone(), None);
        let other = storage::BigStorageFileLock::try_acquire(&p).unwrap();
        doc.replace(b"ours".to_vec()).unwrap();
        drain(&doc);
        assert_eq!(doc.status().phase, Phase::Failed);
        assert!(!p.exists());
        drop(other);
        doc.retry().unwrap();
        drain(&doc);
        assert_eq!(std::fs::read(&p).unwrap(), b"ours");
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }
    #[test]
    fn invalid_source_and_relative_path_never_publish() {
        let doc = Document::blocked(PathBuf::from("relative"));
        assert!(doc.replace(b"new".to_vec()).is_err());
        assert_eq!(doc.status().phase, Phase::Failed);
    }
}
