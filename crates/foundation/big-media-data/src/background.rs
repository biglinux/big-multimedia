//! Bounded, serial executor for short persistence transactions. No GUI objects
//! cross this boundary. Admission is non-blocking; a full queue is an error, not
//! permission to silently drop a save. Jobs finish even if a widget disappears.
use std::io;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError, mpsc};
static ACTIVE: AtomicUsize = AtomicUsize::new(0);
/// Number of admitted persistence jobs (including queued jobs).
pub fn pending() -> usize {
    ACTIVE.load(Ordering::Acquire)
}

type OnChange = Box<dyn Fn() + Send + Sync>;
static WATCHERS: Mutex<Vec<(u64, OnChange)>> = Mutex::new(Vec::new());
static NEXT_WATCH: AtomicU64 = AtomicU64::new(0);

/// Registration returned by [`watch`]; dropping it removes the callback.
#[must_use = "dropping the watch stops its notifications"]
pub struct Watch {
    id: u64,
}

impl Drop for Watch {
    fn drop(&mut self) {
        WATCHERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(id, _)| *id != self.id);
    }
}

/// Call `on_change` after a job is admitted or finishes and after [`changed`],
/// on the thread that did it, until the returned [`Watch`] drops. It runs under
/// the watcher lock, so it must neither block nor call into this module.
pub fn watch(on_change: impl Fn() + Send + Sync + 'static) -> Watch {
    let id = NEXT_WATCH.fetch_add(1, Ordering::Relaxed);
    WATCHERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((id, Box::new(on_change)));
    Watch { id }
}

/// Wake every [`watch`] after a save owner changed its status outside a job.
pub fn changed() {
    for (_, on_change) in WATCHERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
    {
        on_change();
    }
}
/// Keeps normal application shutdown draining while an already bounded,
/// externally scheduled operation owns durable work. This does not spawn work;
/// callers must enforce their own admission limit before obtaining this guard.
pub struct OperationGuard {
    download: Option<u64>,
    _ticket: Ticket,
}

impl Drop for OperationGuard {
    fn drop(&mut self) {
        if let Some(id) = self.download {
            downloads().retain(|(known, _)| *known != id);
        }
    }
}

type OnCancel = Box<dyn Fn() + Send + Sync>;
static DOWNLOADS: Mutex<Vec<(u64, OnCancel)>> = Mutex::new(Vec::new());
static NEXT_DOWNLOAD: AtomicU64 = AtomicU64::new(0);

fn downloads() -> MutexGuard<'static, Vec<(u64, OnCancel)>> {
    DOWNLOADS.lock().unwrap_or_else(PoisonError::into_inner)
}
/// Track an admitted scan/export running on another executor until its RAII
/// guard is dropped. Forced process termination remains outside this contract.
pub fn track_operation() -> OperationGuard {
    ACTIVE.fetch_add(1, Ordering::Release);
    OperationGuard {
        download: None,
        _ticket: Ticket,
    }
}

/// Track a download, waiting or running, as [`track_operation`] does. Unlike
/// a save it can take hours, so a close may end it: `cancel` asks it to stop,
/// and must neither block nor call into this module.
pub fn track_download(cancel: impl Fn() + Send + Sync + 'static) -> OperationGuard {
    ACTIVE.fetch_add(1, Ordering::Release);
    let id = NEXT_DOWNLOAD.fetch_add(1, Ordering::Relaxed);
    downloads().push((id, Box::new(cancel)));
    OperationGuard {
        download: Some(id),
        _ticket: Ticket,
    }
}

/// Whether a download nobody asked to stop through [`cancel_downloads`] is
/// still tracked.
pub fn downloading() -> bool {
    !downloads().is_empty()
}

/// Ask every tracked download to stop. Each stays [`pending`] until it has.
pub fn cancel_downloads() {
    for (_, cancel) in downloads().drain(..) {
        cancel();
    }
}

struct Ticket;
impl Drop for Ticket {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::Release);
        changed();
    }
}

type Job = Box<dyn FnOnce() + Send + 'static>;
type Lane = OnceLock<io::Result<mpsc::SyncSender<Job>>>;
static WRITES: Lane = OnceLock::new();
// A keyring unlock prompt or a library check can wait long; never let one
// occupy the short disk-write lane. Both lanes participate in close draining.
static SERVICES: Lane = OnceLock::new();

/// Admit a short disk transaction without blocking the caller.
///
/// # Errors
///
/// The lane's worker could not start, its queue is full (`WouldBlock`), or
/// it stopped.
pub fn submit(job: impl FnOnce() + Send + 'static) -> io::Result<()> {
    admit(&WRITES, "media-persistence", 64, Box::new(job))
}

/// Admit a bounded operation that may wait long, such as keyring access or a
/// library check, on a separate serial lane. Not for continuous playback or
/// HTTP polling.
///
/// # Errors
///
/// The lane's worker could not start, its queue is full (`WouldBlock`), or
/// it stopped.
pub fn submit_service(job: impl FnOnce() + Send + 'static) -> io::Result<()> {
    admit(&SERVICES, "media-long-tasks", 8, Box::new(job))
}

/// Queue `job` on the serial worker `name`, started on first use.
fn admit(lane: &'static Lane, name: &'static str, capacity: usize, job: Job) -> io::Result<()> {
    let queue = lane
        .get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel::<Job>(capacity);
            std::thread::Builder::new()
                .name(name.into())
                .spawn(move || {
                    while let Ok(job) = rx.recv() {
                        job();
                    }
                })?;
            Ok(tx)
        })
        .as_ref()
        .map_err(|error| io::Error::new(error.kind(), format!("{name} worker unavailable")))?;
    ACTIVE.fetch_add(1, Ordering::Release);
    let ticket = Ticket;
    queue
        .try_send(Box::new(move || {
            let _ticket = ticket;
            job();
        }))
        .inspect(|()| changed())
        .map_err(|error| match error {
            mpsc::TrySendError::Full(_) => io::Error::new(
                io::ErrorKind::WouldBlock,
                format!("{name} queue is full; retry"),
            ),
            mpsc::TrySendError::Disconnected(_) => {
                io::Error::new(io::ErrorKind::BrokenPipe, format!("{name} worker stopped"))
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn canceled_download_stays_pending() {
        let asked = std::sync::Arc::new(AtomicUsize::new(0));
        let counted = asked.clone();
        let track = move || {
            let counted = counted.clone();
            track_download(move || {
                counted.fetch_add(1, Ordering::Relaxed);
            })
        };
        drop(track());
        assert!(!downloading(), "a finished download is forgotten");
        let running = track();
        assert!(downloading());
        cancel_downloads();
        assert_eq!(asked.load(Ordering::Relaxed), 1);
        assert!(!downloading() && pending() > 0);
        drop(running);
    }

    #[test]
    fn watch_hears_admission_and_completion_until_dropped() {
        let (heard, events) = mpsc::channel();
        let watch = watch(move || {
            let _ = heard.send(());
        });
        let (release, blocked) = mpsc::channel::<()>();
        submit(move || {
            let _ = blocked.recv();
        })
        .unwrap();
        let wait = Duration::from_secs(5);
        events.recv_timeout(wait).expect("admission");
        release.send(()).unwrap();
        events.recv_timeout(wait).expect("completion");
        drop(watch);
        while events.try_recv().is_ok() {}
        assert_eq!(
            events.try_recv(),
            Err(mpsc::TryRecvError::Disconnected),
            "the callback is released with its watch"
        );
    }
}
