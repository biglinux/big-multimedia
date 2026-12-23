//! Silence search: the pauses in the speech of one of a video's audio tracks,
//! found as Big Video Converter's Find Pauses finds them, and the speech
//! between them as the parts to keep.
//!
//! FFmpeg decodes the track to mono 48 kHz, dpdfnet-enhance cleans it at full
//! strength and silences what its voice detector does not hear as speech, and
//! a second FFmpeg prints the peak level of every 10 ms. The noise DPDFNet
//! leaves sits near -70 dBFS, under a threshold set from the speech level.

use std::cell::Cell;
use std::ffi::OsStr;
use std::fmt;
use std::io::{self, ErrorKind, PipeWriter, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, ExitStatus, Stdio};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use big_media_data::media_probe::LOCAL_INPUT_PROTOCOLS;
use big_os_kit::subprocess::{desktop_only_variables, find_program};
use big_player_ui::cut_list::cut_span;
use gtk::glib;

use crate::i18n::i18n;

/// Seconds per level: 480 samples at 48 kHz.
const STEP: f64 = 0.01;
/// Seconds of each pause kept beside speech, so words do not collide.
const KEEP: f64 = 0.15;
/// The voice sensitivity Find Pauses uses unless the person picks another (1 to 5).
pub(super) const DEFAULT_VOICE_SENSITIVITY: u8 = 3;
const FFMPEG: &str = "ffmpeg";
const DENOISER: &str = "dpdfnet-enhance";
const LEVEL: &[u8] = b"lavfi.astats.Overall.Peak_level=";
const MEASURE_FILTER: &str = "asetnsamples=n=480:p=0,\
    astats=metadata=1:reset=1:measure_perchannel=none:measure_overall=Peak_level,\
    ametadata=mode=print:key=lavfi.astats.Overall.Peak_level:file=-";
/// How a dpdfnet-enhance older than its voice detector or its sensitivity
/// refuses the option: with its usage or, in later builds, by name.
const OLD_DENOISER: [&str; 3] = [
    "dpdfnet-enhance: usage",
    "--speech-only",
    "--voice-sensitivity",
];
/// Bytes of the children's diagnostics an error message shows.
const DIAGNOSTICS_TAIL: usize = 4096;
const READ_CHUNK: usize = 64 * 1024;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
/// How often the end of a search looks for children that have not exited,
/// which only a downstream child dying first leaves behind.
const EXIT_POLL: Duration = Duration::from_millis(20);

/// A pause in seconds, rounded to the millisecond as the converter rounds it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Pause {
    pub(super) start: f64,
    pub(super) stop: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum SearchError {
    MissingDenoiser,
    /// The installed dpdfnet-enhance has no voice detector.
    OldDenoiser,
    BadLevel,
    /// What the children printed last, or how one of them ended.
    Failed(String),
}

impl fmt::Display for SearchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingDenoiser => {
                formatter.write_str(&i18n("Finding silences needs the dpdfnet-native package."))
            }
            Self::OldDenoiser => {
                formatter.write_str(&i18n("Update dpdfnet-native to find silences."))
            }
            Self::BadLevel | Self::Failed(_) => {
                formatter.write_str(&i18n("The sound of this video could not be analyzed."))
            }
        }
    }
}

/// Whether dpdfnet-enhance, which the search hears speech with, is installed.
pub(super) fn denoiser_installed() -> bool {
    find_program(DENOISER).is_some()
}

/// A silence search on a worker thread. Its callbacks run on the GTK main
/// loop, and never after [`Self::cancel`] or a drop, which also stop the
/// children and reap them.
pub(super) struct SilenceSearch {
    control: Sender<Control>,
    live: Rc<Cell<bool>>,
}

impl SilenceSearch {
    /// Search audio stream `stream` of `path` (FFmpeg's `0:a:{stream}`) for
    /// pauses of at least `min_pause` seconds at voice `sensitivity`.
    /// `on_progress` takes the fraction of `duration` (seconds; 0 when
    /// unknown, then never called) measured, at most ten times a second.
    pub(super) fn start(
        path: &Path,
        stream: usize,
        min_pause: f64,
        sensitivity: u8,
        duration: f64,
        on_progress: impl Fn(f64) + 'static,
        on_done: impl FnOnce(Result<Vec<Pause>, SearchError>) + 'static,
    ) -> Self {
        let (control, commands) = mpsc::channel();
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
        let job = Job {
            path: path.to_owned(),
            stream,
            min_pause,
            sensitivity,
            duration,
        };
        let reply = control.clone();
        let failed = deliveries.clone();
        let worker = thread::Builder::new()
            .name("silence-search".into())
            .spawn(move || search(&job, &reply, &commands, &deliveries));
        if let Err(error) = worker {
            deliver(
                &failed,
                Delivery::Done(Err(SearchError::Failed(error.to_string()))),
            );
        }
        Self { control, live }
    }

    pub(super) fn cancel(&self) {
        self.live.set(false);
        // The worker has ended when it cannot take the message: nothing to stop.
        let _ = self.control.send(Control::Cancel);
    }
}

impl Drop for SilenceSearch {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// The speech between `pauses` within `0..duration`, as `(start, end)` parts,
/// without pieces too short to be a cut.
pub(super) fn speech_ranges(pauses: &[Pause], duration: f64) -> Vec<(f64, f64)> {
    let mut speech = Vec::with_capacity(pauses.len() + 1);
    let mut from = 0.0_f64;
    for pause in pauses {
        let start = pause.start.min(duration);
        if start > from
            && let Some(range) = cut_span(from, start)
        {
            speech.push(range);
        }
        from = from.max(pause.stop.min(duration));
    }
    if duration > from
        && let Some(range) = cut_span(from, duration)
    {
        speech.push(range);
    }
    speech
}

struct Job {
    path: PathBuf,
    stream: usize,
    min_pause: f64,
    sensitivity: u8,
    duration: f64,
}

/// What the worker thread hears while it measures.
enum Control {
    /// The levels to the end of the measuring FFmpeg's output, or why reading stopped.
    Measured(Result<Vec<f32>, SearchError>),
    Cancel,
}

enum Delivery {
    Progress(f64),
    Done(Result<Vec<Pause>, SearchError>),
}

/// Why a measure ended without levels.
#[derive(Debug, PartialEq)]
enum Stopped {
    Cancelled,
    Failed(SearchError),
}

fn deliver(deliveries: &async_channel::Sender<Delivery>, delivery: Delivery) {
    // Closed only once the main loop stopped listening after a cancel.
    let _ = deliveries.try_send(delivery);
}

fn search(
    job: &Job,
    control: &Sender<Control>,
    commands: &Receiver<Control>,
    deliveries: &async_channel::Sender<Delivery>,
) {
    let result = match find_program(DENOISER) {
        None => Err(SearchError::MissingDenoiser),
        Some(denoiser) => {
            let progress = {
                let deliveries = deliveries.clone();
                move |fraction| deliver(&deliveries, Delivery::Progress(fraction))
            };
            let measured = measure_levels(
                &job.path,
                job.stream,
                &denoiser,
                job.sensitivity,
                job.duration,
                control,
                commands,
                progress,
            );
            match measured {
                Ok(levels) => Ok(find_pauses(&levels, job.min_pause)),
                Err(Stopped::Failed(error)) => Err(error),
                Err(Stopped::Cancelled) => return,
            }
        }
    };
    deliver(deliveries, Delivery::Done(result));
}

/// The level of every [`STEP`] of the speech in audio stream `stream` of
/// `path`, heard by `denoiser` at voice `sensitivity`, unless a
/// [`Control::Cancel`] arrives on `commands`. The reader of the levels
/// reports on `control`, the sender of `commands`.
fn measure_levels(
    path: &Path,
    stream: usize,
    denoiser: &Path,
    sensitivity: u8,
    duration: f64,
    control: &Sender<Control>,
    commands: &Receiver<Control>,
    progress: impl Fn(f64) + Send + 'static,
) -> Result<Vec<f32>, Stopped> {
    let failed = |error: io::Error| Stopped::Failed(SearchError::Failed(error.to_string()));
    let (diagnostics, diagnostics_writer) = io::pipe().map_err(failed)?;
    let mut children = Vec::with_capacity(3);
    let started = spawn_pipeline(
        path,
        stream,
        denoiser,
        sensitivity,
        &diagnostics_writer,
        &mut children,
    );
    // The children hold the only write ends left, so the drain ends with them.
    drop(diagnostics_writer);
    let threads = started.and_then(|output| {
        let drain = spawn_thread("silence-diagnostics", move || keep_tail(diagnostics))?;
        let control = control.clone();
        let reader = spawn_thread("silence-levels", move || {
            let measured = read_levels(output, duration, progress);
            let _ = control.send(Control::Measured(measured));
        })?;
        Ok((drain, reader))
    });
    let (drain, reader) = match threads {
        Ok(threads) => threads,
        Err(error) => {
            stop(&mut children);
            return Err(Stopped::Failed(error));
        }
    };
    let ended = levels_and_exits(&mut children, commands);
    let _ = reader.join();
    let diagnostics = drain.join().unwrap_or_default();
    let (levels, statuses) = ended?;
    match statuses.into_iter().rev().find(|status| !status.success()) {
        None => Ok(levels),
        Some(status) => Err(Stopped::Failed(failure(&diagnostics, status))),
    }
}

/// The levels once the reader reached their end, and how the children
/// exited; a cancel or a reading error first stops the children.
fn levels_and_exits(
    children: &mut [Child],
    commands: &Receiver<Control>,
) -> Result<(Vec<f32>, Vec<ExitStatus>), Stopped> {
    match commands.recv() {
        Ok(Control::Measured(Ok(levels))) => {
            wait_all(children, commands).map(|statuses| (levels, statuses))
        }
        Ok(Control::Measured(Err(error))) => {
            stop(children);
            Err(Stopped::Failed(error))
        }
        Ok(Control::Cancel) | Err(mpsc::RecvError) => {
            stop(children);
            Err(Stopped::Cancelled)
        }
    }
}

/// Start the decoder, the denoiser and the measure, each one's output the
/// next one's input and every diagnostic into `diagnostics`; the measure's
/// output is returned. The children started are in `children` even on error.
fn spawn_pipeline(
    path: &Path,
    stream: usize,
    denoiser: &Path,
    sensitivity: u8,
    diagnostics: &PipeWriter,
    children: &mut Vec<Child>,
) -> Result<ChildStdout, SearchError> {
    let mut decode = stage(FFMPEG, diagnostics)?;
    decode
        .args(["-hide_banner", "-nostdin", "-v", "error"])
        .args(LOCAL_INPUT_PROTOCOLS)
        .arg("-i")
        .arg(path)
        .arg("-map")
        .arg(format!("0:a:{stream}"))
        .args(["-vn", "-sn", "-dn", "-ac", "1", "-ar", "48000"])
        // Raw samples carry no timestamps: silence fills the time before a
        // track that starts late and any gap in it, so sample n is the
        // player's time n / 48000, which starts at the file's start.
        .args(["-af", "aresample=async=1:first_pts=0"])
        .args(["-c:a", "pcm_f32le", "-f", "f32le", "pipe:1"])
        .stdin(Stdio::null());
    let decoded = start(decode, children)?;
    let mut clean = stage(denoiser, diagnostics)?;
    clean
        .args(["--channels", "1", "--attenuation", "48", "--speech-only"])
        .arg("--voice-sensitivity")
        .arg(sensitivity.to_string())
        .stdin(decoded);
    let cleaned = start(clean, children)?;
    let mut measure = stage(FFMPEG, diagnostics)?;
    measure
        .args(["-hide_banner", "-nostdin", "-v", "error"])
        .args(["-f", "f32le", "-ar", "48000", "-ac", "1", "-i", "pipe:0"])
        .args(["-af", MEASURE_FILTER, "-f", "null", "-"])
        .stdin(cleaned);
    start(measure, children)
}

fn stage(program: impl AsRef<OsStr>, diagnostics: &PipeWriter) -> Result<Command, SearchError> {
    let diagnostics = diagnostics
        .try_clone()
        .map_err(|error| SearchError::Failed(error.to_string()))?;
    let mut command = Command::new(program);
    for variable in desktop_only_variables() {
        command.env_remove(variable);
    }
    command.stdout(Stdio::piped()).stderr(diagnostics);
    Ok(command)
}

fn start(mut command: Command, children: &mut Vec<Child>) -> Result<ChildStdout, SearchError> {
    let program = command.get_program().to_string_lossy().into_owned();
    let mut child = command
        .spawn()
        .map_err(|error| SearchError::Failed(format!("{program}: {error}")))?;
    let output = child.stdout.take();
    children.push(child);
    output.ok_or_else(|| SearchError::Failed(format!("{program}: no output pipe")))
}

fn spawn_thread<T: Send + 'static>(
    name: &str,
    body: impl FnOnce() -> T + Send + 'static,
) -> Result<JoinHandle<T>, SearchError> {
    thread::Builder::new()
        .name(name.into())
        .spawn(body)
        .map_err(|error| SearchError::Failed(error.to_string()))
}

/// Reap the children once all have exited; a cancel meanwhile stops them.
fn wait_all(
    children: &mut [Child],
    commands: &Receiver<Control>,
) -> Result<Vec<ExitStatus>, Stopped> {
    let mut statuses = vec![None; children.len()];
    loop {
        for (child, status) in children.iter_mut().zip(&mut statuses) {
            if status.is_none() {
                match child.try_wait() {
                    Ok(exited) => *status = exited,
                    Err(error) => {
                        stop(children);
                        return Err(Stopped::Failed(SearchError::Failed(error.to_string())));
                    }
                }
            }
        }
        if let Some(statuses) = statuses.iter().copied().collect::<Option<Vec<_>>>() {
            return Ok(statuses);
        }
        match commands.recv_timeout(EXIT_POLL) {
            Ok(Control::Measured(_)) | Err(RecvTimeoutError::Timeout) => {}
            Ok(Control::Cancel) | Err(RecvTimeoutError::Disconnected) => {
                stop(children);
                return Err(Stopped::Cancelled);
            }
        }
    }
}

/// Kill the children and reap them.
fn stop(children: &mut [Child]) {
    for child in children.iter_mut() {
        if let Err(error) = child.kill() {
            log::warn!("silence search: cannot stop {}: {error}", child.id());
        }
    }
    for child in children {
        if let Err(error) = child.wait() {
            log::warn!("silence search: cannot reap {}: {error}", child.id());
        }
    }
}

/// The last [`DIAGNOSTICS_TAIL`] bytes of `diagnostics` before it ends.
fn keep_tail(mut diagnostics: impl Read) -> Vec<u8> {
    let mut tail = Vec::with_capacity(2 * DIAGNOSTICS_TAIL);
    let mut chunk = [0; DIAGNOSTICS_TAIL];
    loop {
        match diagnostics.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                tail.extend_from_slice(&chunk[..read]);
                if tail.len() > 2 * DIAGNOSTICS_TAIL {
                    tail.drain(..tail.len() - DIAGNOSTICS_TAIL);
                }
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => {
                log::warn!("silence search: cannot read the diagnostics: {error}");
                break;
            }
        }
    }
    tail.drain(..tail.len().saturating_sub(DIAGNOSTICS_TAIL));
    tail
}

/// The error of a pipeline that failed although its levels were read.
fn failure(diagnostics: &[u8], status: ExitStatus) -> SearchError {
    let message = String::from_utf8_lossy(diagnostics);
    let message = message.trim();
    if OLD_DENOISER.iter().any(|text| message.contains(text)) {
        SearchError::OldDenoiser
    } else if message.is_empty() {
        SearchError::Failed(status.to_string())
    } else {
        SearchError::Failed(message.to_owned())
    }
}

/// The levels in `output` to its end, with the fraction of `duration` they
/// cover given to `progress` at most every [`PROGRESS_INTERVAL`].
fn read_levels(
    mut output: impl Read,
    duration: f64,
    progress: impl Fn(f64),
) -> Result<Vec<f32>, SearchError> {
    let mut reader = LevelReader::default();
    let mut chunk = vec![0; READ_CHUNK];
    let mut reported: Option<Instant> = None;
    loop {
        let read = match output.read(&mut chunk) {
            Ok(0) => return Ok(reader.levels),
            Ok(read) => read,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(SearchError::Failed(error.to_string())),
        };
        reader.consume(&chunk[..read])?;
        if duration > 0.0 && reported.is_none_or(|at| at.elapsed() >= PROGRESS_INTERVAL) {
            reported = Some(Instant::now());
            progress((reader.levels.len() as f64 * STEP / duration).min(1.0));
        }
    }
}

/// The levels of FFmpeg's metadata lines, which its output may split
/// anywhere. Kept as `f32`, as the converter keeps them.
#[derive(Default)]
struct LevelReader {
    levels: Vec<f32>,
    rest: Vec<u8>,
}

impl LevelReader {
    fn consume(&mut self, data: &[u8]) -> Result<(), SearchError> {
        self.rest.extend_from_slice(data);
        let Some(last_newline) = self.rest.iter().rposition(|&byte| byte == b'\n') else {
            return Ok(());
        };
        for line in self.rest[..last_newline].split(|&byte| byte == b'\n') {
            let Some(value) = line.strip_prefix(LEVEL) else {
                continue;
            };
            // Read as a double and narrowed, as the converter's float() and array("f") do.
            let level = std::str::from_utf8(value)
                .ok()
                .and_then(|text| text.trim_ascii().parse::<f64>().ok())
                .filter(|level| !level.is_nan())
                .ok_or(SearchError::BadLevel)?;
            self.levels.push(level as f32);
        }
        self.rest.drain(..=last_newline);
        Ok(())
    }
}

/// The pauses of at least `min_pause` seconds in `levels` (dBFS per [`STEP`]),
/// less [`KEEP`] beside speech. Silence lies 35 dB under the speech's 95th
/// percentile, held within -65..=-40 dBFS for quiet and loud recordings.
fn find_pauses(levels: &[f32], min_pause: f64) -> Vec<Pause> {
    if levels.is_empty() {
        return Vec::new();
    }
    let mut ordered = levels.to_vec();
    let loud_index = (0.95 * (levels.len() - 1) as f64) as usize;
    let (_, loud, _) = ordered.select_nth_unstable_by(loud_index, f32::total_cmp);
    let threshold = (f64::from(*loud) - 35.0).clamp(-65.0, -40.0);
    let end = levels.len();
    // Never a half millisecond here, so rounding half away from zero agrees
    // with Python's round(x, 3).
    let milliseconds = |seconds: f64| (seconds * 1000.0).round() / 1000.0;
    let mut pauses = Vec::new();
    let mut add = |first: usize, last: usize| {
        if (last - first) as f64 * STEP < min_pause {
            return;
        }
        let start = first as f64 * STEP + if first > 0 { KEEP } else { 0.0 };
        let stop = last as f64 * STEP - if last < end { KEEP } else { 0.0 };
        pauses.push(Pause {
            start: milliseconds(start),
            stop: milliseconds(stop),
        });
    };
    let mut first = None;
    for (index, &level) in levels.iter().enumerate() {
        if f64::from(level) < threshold {
            first.get_or_insert(index);
        } else if let Some(silent_from) = first.take() {
            add(silent_from, index);
        }
    }
    if let Some(silent_from) = first {
        add(silent_from, end);
    }
    pauses
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::rc::Rc;

    use super::*;

    fn runs(runs: &[(f32, usize)]) -> Vec<f32> {
        runs.iter()
            .flat_map(|&(level, count)| std::iter::repeat_n(level, count))
            .collect()
    }

    /// A name, the levels, the least pause and the pauses expected.
    type PauseCase = (&'static str, Vec<f32>, f64, Vec<(f64, f64)>);

    fn assert_pauses(cases: &[PauseCase]) {
        for (name, levels, min_pause, expected) in cases {
            let found: Vec<(f64, f64)> = find_pauses(levels, *min_pause)
                .iter()
                .map(|pause| (pause.start, pause.stop))
                .collect();
            assert_eq!(&found, expected, "{name}");
        }
    }

    /// The expected pauses are what the converter's `engine.pauses.find_pauses`
    /// returned for the same levels in an `array("f")`.
    #[test]
    fn pauses_match_converter() {
        let edges = [
            (-80.0, 100),
            (-6.0, 200),
            (-70.0, 150),
            (-6.0, 200),
            (-80.0, 100),
        ];
        let two_pauses = [
            (-6.0, 100),
            (-70.0, 150),
            (-6.0, 100),
            (-70.0, 250),
            (-6.0, 100),
        ];
        let around = |pause: usize| runs(&[(-6.0, 100), (-70.0, pause), (-6.0, 100)]);
        assert_pauses(&[
            ("empty", Vec::new(), 0.5, vec![]),
            ("all silence", runs(&[(-80.0, 300)]), 0.5, vec![(0.0, 3.0)]),
            ("all speech", runs(&[(-6.0, 300)]), 0.5, vec![]),
            (
                "edges",
                runs(&edges),
                0.5,
                vec![(0.0, 0.85), (3.15, 4.35), (6.65, 7.5)],
            ),
            ("short", around(40), 0.5, vec![]),
            ("at min pause", around(50), 0.5, vec![(1.15, 1.35)]),
            ("long min pause", runs(&two_pauses), 2.0, vec![(3.65, 5.85)]),
        ]);
    }

    /// As [`pauses_match_converter`], for the bounds of the threshold.
    #[test]
    fn threshold_matches_converter() {
        let around = |speech: f32, pause: f32| runs(&[(speech, 200), (pause, 100), (speech, 200)]);
        assert_pauses(&[
            ("quiet murmur", around(-40.0, -60.0), 0.5, vec![]),
            (
                "quiet residue",
                around(-40.0, -70.0),
                0.5,
                vec![(2.15, 2.85)],
            ),
            ("loud soft word", around(0.0, -38.0), 0.5, vec![]),
            ("loud pause", around(0.0, -41.0), 0.5, vec![(2.15, 2.85)]),
            ("f32 at threshold", around(-6.3, -41.3), 0.5, vec![]),
            (
                "minus inf",
                runs(&[(f32::NEG_INFINITY, 200)]),
                0.5,
                vec![(0.0, 2.0)],
            ),
        ]);
    }

    /// The converter's `LevelReader` read [-inf, -12.5, -3.25] from these chunks.
    #[test]
    fn levels_split_across_chunks() {
        let mut reader = LevelReader::default();
        for chunk in [
            &b"frame:0 pts:0\nlavfi.astats.Overall.Peak_level=-in"[..],
            b"f\nframe:1\nlavfi.astats.Overall.Peak_level=-12.5\nlavfi.astats.Overall.Peak_lev",
            b"el=-3.25\n",
        ] {
            reader.consume(chunk).expect("levels");
        }
        assert_eq!(reader.levels, [f32::NEG_INFINITY, -12.5, -3.25]);
    }

    #[test]
    fn unreadable_level_refused() {
        for line in [
            &b"lavfi.astats.Overall.Peak_level=nan\n"[..],
            b"lavfi.astats.Overall.Peak_level=loud\n",
            b"lavfi.astats.Overall.Peak_level=\xff\n",
        ] {
            let refused = LevelReader::default().consume(line);
            assert_eq!(
                refused,
                Err(SearchError::BadLevel),
                "{}",
                line.escape_ascii()
            );
        }
    }

    #[test]
    fn speech_between_pauses() {
        let pause = |start, stop| Pause { start, stop };
        let cases = [
            (vec![], 10.0, vec![(0.0, 10.0)]),
            (
                vec![pause(0.0, 0.85), pause(3.15, 4.35), pause(6.65, 7.5)],
                7.5,
                vec![(0.85, 3.15), (4.35, 6.65)],
            ),
            // 50 ms of speech is shorter than a cut can be.
            (
                vec![pause(1.0, 2.0), pause(2.05, 3.0)],
                4.0,
                vec![(0.0, 1.0), (3.0, 4.0)],
            ),
            // Levels measured past the container's duration.
            (vec![pause(9.0, 10.4)], 10.0, vec![(0.0, 9.0)]),
            (vec![pause(0.0, 3.0)], 0.0, vec![]),
        ];
        for (pauses, duration, expected) in cases {
            assert_eq!(
                speech_ranges(&pauses, duration),
                expected,
                "{pauses:?} in {duration}"
            );
        }
    }

    #[test]
    fn failure_names_old_denoiser() {
        use std::os::unix::process::ExitStatusExt;
        let status = ExitStatus::from_raw(1 << 8);
        let usage = b"dpdfnet-enhance: usage: dpdfnet-enhance [--channels N]\n";
        assert_eq!(failure(usage, status), SearchError::OldDenoiser);
        let unknown = b"dpdfnet-enhance: unknown option --voice-sensitivity\n";
        assert_eq!(failure(unknown, status), SearchError::OldDenoiser);
        let missing = b"/x/a.mkv: No such file or directory\n";
        assert_eq!(
            failure(missing, status),
            SearchError::Failed("/x/a.mkv: No such file or directory".into())
        );
        assert_eq!(
            failure(b" \n", status),
            SearchError::Failed(status.to_string())
        );
    }

    #[test]
    fn tool_output_stays_off_screen() {
        let raw = "Stream map '' matches no streams.";
        let shown = SearchError::Failed(raw.into()).to_string();
        assert!(!shown.is_empty() && !shown.contains(raw), "{shown}");
    }

    #[test]
    fn diagnostics_keep_their_end() {
        let text: Vec<u8> = (0..3 * DIAGNOSTICS_TAIL + 7)
            .map(|i| (i % 251) as u8)
            .collect();
        assert_eq!(keep_tail(&text[..]), &text[text.len() - DIAGNOSTICS_TAIL..]);
        assert_eq!(keep_tail(&b"short"[..]), b"short");
    }

    /// A FIFO nobody writes: FFmpeg blocks opening it, so the pipeline stalls.
    fn stalled_input() -> (tempfile::TempDir, PathBuf) {
        let directory = tempfile::tempdir().expect("temporary directory");
        let fifo = directory.path().join("stalled.mkv");
        let made = Command::new("mkfifo").arg(&fifo).status().expect("mkfifo");
        assert!(made.success());
        (directory, fifo)
    }

    /// Children of this process whose command line names `path`.
    fn children_reading(path: &Path) -> Vec<u32> {
        let mut found = Vec::new();
        for task in fs::read_dir("/proc/self/task").expect("tasks").flatten() {
            let children = fs::read_to_string(task.path().join("children")).unwrap_or_default();
            for pid in children.split_whitespace() {
                let cmdline = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
                if cmdline
                    .split(|&byte| byte == 0)
                    .any(|arg| arg == path.as_os_str().as_encoded_bytes())
                {
                    found.push(pid.parse().expect("pid"));
                }
            }
        }
        found
    }

    fn is_child(pid: u32) -> bool {
        fs::read_dir("/proc/self/task")
            .expect("tasks")
            .flatten()
            .any(|task| {
                fs::read_to_string(task.path().join("children"))
                    .unwrap_or_default()
                    .split_whitespace()
                    .any(|child| child == pid.to_string())
            })
    }

    fn assert_cancel_reaps(denoiser: &Path) {
        let (_directory, fifo) = stalled_input();
        let (control, commands) = mpsc::channel();
        let measure = thread::spawn({
            let (fifo, denoiser, control) = (fifo.clone(), denoiser.to_owned(), control.clone());
            move || measure_levels(&fifo, 0, &denoiser, 3, 10.0, &control, &commands, |_| {})
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        let decoders = loop {
            let found = children_reading(&fifo);
            if !found.is_empty() {
                break found;
            }
            assert!(Instant::now() < deadline, "the decoder did not start");
            thread::sleep(Duration::from_millis(20));
        };
        // Long enough for the stages after the decoder to start, or to end.
        thread::sleep(Duration::from_millis(300));
        let cancelled = Instant::now();
        control.send(Control::Cancel).expect("worker listening");
        let result = measure.join().expect("measure");
        assert_eq!(result, Err(Stopped::Cancelled));
        assert!(
            cancelled.elapsed() < Duration::from_secs(2),
            "{:?}",
            cancelled.elapsed()
        );
        for pid in decoders {
            assert!(!is_child(pid), "decoder {pid} left unreaped");
        }
    }

    /// A denoiser that ends at once leaves the decoder blocked after the
    /// levels ended: the cancel must still reach it.
    #[test]
    fn cancel_reaps_stalled_decoder() {
        assert_cancel_reaps(&find_program("true").expect("true on PATH"));
    }

    #[test]
    #[ignore = "needs dpdfnet-enhance from dpdfnet-native"]
    fn cancel_reaps_stalled_denoiser() {
        assert_cancel_reaps(&find_program(DENOISER).expect("dpdfnet-enhance on PATH"));
    }

    fn search_thread_running() -> bool {
        fs::read_dir("/proc/self/task")
            .expect("tasks")
            .flatten()
            .any(|task| {
                fs::read_to_string(task.path().join("comm"))
                    .is_ok_and(|comm| comm.trim() == "silence-search")
            })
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
                for (path, finished_first) in
                    [(directory.path().join("absent.mkv"), true), (fifo, false)]
                {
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
                    let deadline = Instant::now() + Duration::from_secs(5);
                    if finished_first {
                        // The worker names its thread within microseconds of starting.
                        thread::sleep(Duration::from_millis(50));
                    }
                    while finished_first && search_thread_running() {
                        assert!(
                            Instant::now() < deadline,
                            "the search of a missing file did not end"
                        );
                        thread::sleep(Duration::from_millis(10));
                    }
                    search.cancel();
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

    /// Takes the clip from `BIG_SILENCES_CLIP` and, optionally, the pauses the
    /// converter's `pauses_in` found on it from `BIG_SILENCES_EXPECTED`, as
    /// `start-stop` pairs separated by commas.
    #[test]
    #[ignore = "needs dpdfnet-enhance and a clip in BIG_SILENCES_CLIP"]
    fn clip_matches_converter() {
        let clip = PathBuf::from(std::env::var_os("BIG_SILENCES_CLIP").expect("BIG_SILENCES_CLIP"));
        let min_pause: f64 = std::env::var("BIG_SILENCES_MIN_PAUSE")
            .map_or(1.0, |value| value.parse().expect("seconds"));
        let duration: f64 = std::env::var("BIG_SILENCES_DURATION")
            .map_or(0.0, |value| value.parse().expect("seconds"));
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                let reports = Rc::new(Cell::new(0_u32));
                let done = Rc::new(Cell::new(None));
                let started = Instant::now();
                let _search = SilenceSearch::start(
                    &clip,
                    0,
                    min_pause,
                    DEFAULT_VOICE_SENSITIVITY,
                    duration,
                    {
                        let reports = Rc::clone(&reports);
                        move |_| reports.set(reports.get() + 1)
                    },
                    {
                        let done = Rc::clone(&done);
                        move |result| done.set(Some(result))
                    },
                );
                let pauses = loop {
                    if let Some(result) = done.take() {
                        break result.expect("pauses");
                    }
                    context.iteration(true);
                };
                let elapsed = started.elapsed();
                let found: Vec<String> = pauses
                    .iter()
                    .map(|pause| format!("{}-{}", pause.start, pause.stop))
                    .collect();
                assert!(f64::from(reports.get()) <= elapsed.as_secs_f64() * 10.0 + 1.0);
                if let Ok(expected) = std::env::var("BIG_SILENCES_EXPECTED") {
                    assert_eq!(found.join(","), expected);
                }
            })
            .expect("own context");
    }
}
