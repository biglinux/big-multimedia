//! Cut Silences off the main loop: the parts of a video's sound with speech.

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use big_media_convert::{Cancel, Cut, Error, Speech, between, find_speech};
use big_player_ui::cut_list::cut_span;
use gtk::glib;

/// The voice sensitivity Cut Silences uses unless the person picks another (1 to 5).
pub(super) const DEFAULT_VOICE_SENSITIVITY: u8 = 3;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// What a search found: how many silences, and the speech between them as
/// `(start, end)` parts.
pub(super) type Found = (usize, Vec<(f64, f64)>);

/// A silence search on a worker thread. Its callbacks run on the GTK main
/// loop, and never after [`Self::cancel`] or a drop, which also stop it.
pub(super) struct SilenceSearch {
    cancel: Arc<Cancel>,
    live: Rc<Cell<bool>>,
}

impl SilenceSearch {
    /// Search audio stream `stream` of `path` (FFmpeg's `0:a:{stream}`) for
    /// silences of at least `min_pause` seconds at voice `sensitivity`.
    /// `on_progress` takes the fraction of `duration` (seconds; 0 when
    /// unknown, then never called) heard, at most ten times a second.
    pub(super) fn start(
        path: &Path,
        stream: usize,
        min_pause: f64,
        sensitivity: u8,
        duration: f64,
        on_progress: impl Fn(f64) + 'static,
        on_done: impl FnOnce(Result<Found, Error>) + 'static,
    ) -> Self {
        let (deliveries, delivered) = async_channel::unbounded();
        let live = Rc::new(Cell::new(true));
        glib::spawn_future_local({
            let live = Rc::clone(&live);
            async move {
                while let Ok(delivery) = delivered.recv().await {
                    if !live.get() {
                        break;
                    }
                    match delivery {
                        Delivery::Progress(fraction) => on_progress(fraction),
                        Delivery::Done(result) => {
                            live.set(false);
                            if let Err(error) = &result {
                                // FFmpeg's own text names the video by its whole path.
                                log::warn!("silence search failed");
                                log::debug!("silence search: {error:?}");
                            }
                            on_done(result);
                            break;
                        }
                    }
                }
            }
        });
        let cancel = Arc::new(Cancel::default());
        let stopped = Arc::clone(&cancel);
        let path = path.to_owned();
        thread::spawn(move || {
            // Closed only once the main loop stopped listening after a cancel.
            let deliver = |delivery| _ = deliveries.try_send(delivery);
            let mut reported: Option<Instant> = None;
            let on_heard = |seconds: f64| {
                if duration > 0.0 && reported.is_none_or(|at| at.elapsed() >= PROGRESS_INTERVAL) {
                    reported = Some(Instant::now());
                    deliver(Delivery::Progress((seconds / duration).min(1.0)));
                }
            };
            let stream = format!("a:{stream}");
            let speech = find_speech(&path, &stream, sensitivity, &stopped, on_heard);
            let found = speech.map(|speech| cuts(&speech, min_pause, duration));
            deliver(Delivery::Done(found));
        });
        Self { cancel, live }
    }

    pub(super) fn cancel(&self) {
        self.live.set(false);
        self.cancel.cancel();
    }
}

impl Drop for SilenceSearch {
    fn drop(&mut self) {
        self.cancel();
    }
}

enum Delivery {
    Progress(f64),
    Done(Result<Found, Error>),
}

fn cuts(speech: &Speech, min_pause: f64, duration: f64) -> Found {
    let pauses = speech.pauses(min_pause);
    let speech = between(&pauses, speech.seconds());
    (pauses.len(), parts_within(&speech, duration))
}

/// `speech` within `0..duration`, without pieces too short to be a cut.
fn parts_within(speech: &[Cut], duration: f64) -> Vec<(f64, f64)> {
    speech
        .iter()
        .filter(|part| part.start < duration)
        .filter_map(|part| cut_span(part.start, part.stop.min(duration)))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::process::Command;

    use super::*;

    #[test]
    fn speech_becomes_cuts_of_the_video() {
        let part = |start, stop| Cut { start, stop };
        let speech = [part(0.0, 1.0), part(2.0, 2.05), part(3.0, 10.4)];
        // 50 ms of speech is shorter than a cut can be, and the sound
        // outlasts the video.
        assert_eq!(parts_within(&speech, 10.0), [(0.0, 1.0), (3.0, 10.0)]);
        assert_eq!(parts_within(&speech, 0.5), [(0.0, 0.5)]);
        assert_eq!(parts_within(&speech, 0.0), []);
    }

    /// A FIFO nobody writes: FFmpeg blocks opening it, so the search stalls.
    fn stalled_input() -> (tempfile::TempDir, PathBuf) {
        let directory = tempfile::tempdir().expect("temporary directory");
        let fifo = directory.path().join("stalled.mkv");
        let made = Command::new("mkfifo").arg(&fifo).status().expect("mkfifo");
        assert!(made.success());
        (directory, fifo)
    }

    /// One search ends before the cancel, its result waiting on the main loop;
    /// the other is cancelled while it stalls. The callbacks hold `fired`, whose
    /// count falls back to one once the delivery loop ended.
    #[test]
    fn callbacks_quiet_after_cancel() {
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                let (directory, fifo) = stalled_input();
                for path in [directory.path().join("absent.mkv"), fifo] {
                    let fired = Rc::new(Cell::new(false));
                    let search = SilenceSearch::start(
                        &path,
                        0,
                        0.5,
                        DEFAULT_VOICE_SENSITIVITY,
                        10.0,
                        {
                            let fired = Rc::clone(&fired);
                            move |_| fired.set(true)
                        },
                        {
                            let fired = Rc::clone(&fired);
                            move |_| fired.set(true)
                        },
                    );
                    // Long enough for the search of the missing file to end.
                    thread::sleep(Duration::from_millis(500));
                    search.cancel();
                    let deadline = Instant::now() + Duration::from_secs(5);
                    while Rc::strong_count(&fired) > 1 {
                        assert!(
                            Instant::now() < deadline,
                            "the search of {path:?} did not end"
                        );
                        context.iteration(false);
                        thread::sleep(Duration::from_millis(10));
                    }
                    assert!(!fired.get(), "{path:?}");
                }
            })
            .expect("own context");
    }
}
