//! Thumbnail generators backed by ffmpeg, in raw RGB24: the seek-bar hover
//! preview (within 240×240) and the filmstrip of the editor (within 160×90).

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use big_media_data::media_probe::input_protocols;
use big_os_kit::subprocess::{BigSubprocessOutputMode, BigSubprocessSpec};
use log::debug;

pub const THUMB_WIDTH: i32 = 240;
pub const THUMB_HEIGHT: i32 = 135;
/// The most of a preview, which may be shown turned to its side.
const PREVIEW: (usize, usize) = (THUMB_WIDTH as usize, THUMB_WIDTH as usize);
const STRIP: (usize, usize) = (160, 90);

pub struct ThumbnailResult {
    request: ThumbnailRequest,
    pixels: Pixels,
}

impl ThumbnailResult {
    #[must_use]
    pub fn into_texture(self) -> gtk::gdk::MemoryTexture {
        self.pixels.into_texture()
    }
}

/// One pending hover request; decoded pixels are shared by the cache and GTK.
pub struct ThumbnailGenerator {
    sender: async_channel::Sender<Option<(ThumbnailRequest, Arc<AtomicBool>)>>,
    state: Mutex<ThumbnailState>,
    cancelled: Arc<AtomicBool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ThumbnailRequest {
    generation: u64,
    file: String,
    milliseconds: i64,
    /// The frame there is wanted, once the key frame before it was given.
    is_exact: bool,
}

impl ThumbnailRequest {
    fn same_media(&self, other: &Self) -> bool {
        self.generation == other.generation && self.file == other.file
    }
}

#[derive(Default)]
struct ThumbnailState {
    generation: u64,
    /// With what tells the worker that another one took its place.
    requested: Option<(ThumbnailRequest, Arc<AtomicBool>)>,
}

impl ThumbnailState {
    fn give_up(&mut self) {
        if let Some((_, is_over)) = self.requested.take() {
            is_over.store(true, Ordering::Relaxed);
        }
    }
}

impl ThumbnailGenerator {
    /// Start the worker that decodes preview frames into `result_sender`.
    ///
    /// # Panics
    ///
    /// The worker thread cannot be started.
    pub fn new(result_sender: async_channel::Sender<ThumbnailResult>) -> Self {
        let (req_tx, req_rx) = async_channel::bounded(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = cancelled.clone();
        std::thread::Builder::new()
            .name("thumbnail-gen".into())
            .spawn(move || run_worker(&req_rx, &result_sender, &worker_cancelled))
            .expect("Failed to spawn thumbnail thread");

        Self {
            sender: req_tx,
            state: Mutex::new(ThumbnailState::default()),
            cancelled,
        }
    }

    /// Returns whether the preview must be cleared while a new position
    /// loads: only for another video, as a frame of this one stays useful
    /// until the new one comes. That is the key frame of its second or, with
    /// `is_exact`, then the very frame, which takes decoding all since it.
    pub fn request(&self, file: &str, time: f64, is_exact: bool) -> bool {
        if file.is_empty() || !time.is_finite() || time < 0.0 {
            return false;
        }
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let request = ThumbnailRequest {
            generation: state.generation,
            file: file.to_owned(),
            milliseconds: if is_exact {
                (time * 1000.0) as i64
            } else {
                time as i64 * 1000
            },
            is_exact,
        };
        let requested = state.requested.as_ref().map(|(requested, _)| requested);
        if requested == Some(&request) {
            return false;
        }
        let other_media = !requested.is_some_and(|requested| requested.same_media(&request));
        state.give_up();
        let is_over = Arc::new(AtomicBool::new(false));
        state.requested = Some((request.clone(), Arc::clone(&is_over)));
        let _ = self.sender.force_send(Some((request, is_over)));
        other_media
    }

    /// Whether `result` may be shown: a frame of the video being hovered. A
    /// frame for a point the pointer has since left still is: each takes an
    /// ffmpeg run, and holding out for the latest one showed nothing at all
    /// while the pointer moved.
    pub fn is_current(&self, result: &ThumbnailResult) -> bool {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .requested
            .as_ref()
            .is_some_and(|(requested, _)| requested.same_media(&result.request))
    }

    /// Invalidate even when the same path is reopened after editing the file.
    pub fn invalidate(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.generation = state.generation.wrapping_add(1);
        state.give_up();
        let _ = self.sender.force_send(None);
    }
}

impl Drop for ThumbnailGenerator {
    fn drop(&mut self) {
        self.state
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .give_up();
        self.cancelled.store(true, Ordering::Relaxed);
        self.sender.close();
    }
}

/// The preview's last frames, oldest first, of one video as it was opened.
#[derive(Default)]
struct PreviewCache {
    media: Option<(u64, String)>,
    /// By their milliseconds, and whether they are the very frame there.
    frames: VecDeque<((i64, bool), Pixels)>,
}

impl PreviewCache {
    const MOST: usize = 8 * 1024 * 1024 / (PREVIEW.0 * PREVIEW.1 * 3);

    /// The frame of `request` at `key`, decoded unless it is kept.
    fn frame(
        &mut self,
        request: &ThumbnailRequest,
        key: (i64, bool),
        cancelled: &AtomicBool,
    ) -> Option<Pixels> {
        let media = (request.generation, request.file.clone());
        if self.media.as_ref() != Some(&media) {
            self.frames.clear();
            self.media = Some(media);
        }
        let kept = self.frames.iter().position(|(kept, _)| *kept == key);
        let kept = kept.and_then(|index| self.frames.remove(index));
        let frame = if let Some((_, frame)) = kept {
            frame
        } else {
            let spec = frame_spec(&request.file, key.0 as f64 / 1000.0, PREVIEW, key.1);
            Pixels::read(decode_frame(&spec, cancelled)?, PREVIEW)?
        };
        if self.frames.len() >= Self::MOST {
            self.frames.pop_front();
        }
        self.frames.push_back((key, frame.clone()));
        Some(frame)
    }
}

/// Serve requests until the generator is dropped. `None` drops the cache.
fn run_worker(
    requests: &async_channel::Receiver<Option<(ThumbnailRequest, Arc<AtomicBool>)>>,
    results: &async_channel::Sender<ThumbnailResult>,
    cancelled: &AtomicBool,
) {
    /// How long the pointer rests before the very frame under it is decoded.
    const REST: Duration = Duration::from_millis(80);
    let mut cache = PreviewCache::default();
    while let Ok(request) = requests.recv_blocking() {
        if cancelled.load(Ordering::Relaxed) {
            break;
        }
        let Some((request, is_over)) = request else {
            cache = PreviewCache::default();
            continue;
        };
        let second = request.milliseconds / 1000 * 1000;
        let mut frame = cache.frame(&request, (second, false), cancelled);
        for is_last in [!request.is_exact, true] {
            if let Some(pixels) = frame.take() {
                let request = request.clone();
                if (results.force_send(ThumbnailResult { request, pixels })).is_err() {
                    return;
                }
            }
            if is_last {
                break;
            }
            std::thread::sleep(REST);
            if is_over.load(Ordering::Relaxed) {
                break;
            }
            frame = cache.frame(&request, (request.milliseconds, true), &is_over);
        }
    }
}

/// One frame of a strip, of `file` at `time` seconds.
pub struct StripFrame {
    pub file: String,
    pub time: f64,
    /// It is the frame at `time`, not the key frame before it.
    pub exact: bool,
    pixels: Pixels,
}

/// A frame no larger than asked for, in its own shape.
#[derive(Clone)]
struct Pixels {
    width: usize,
    height: usize,
    rgb: Arc<[u8]>,
}

impl Pixels {
    /// Read what FFmpeg writes as a binary PPM: its size and depth, each ended
    /// by white space, before the pixels. `None` too for one over the size
    /// `most`.
    fn read(mut ppm: Vec<u8>, most: (usize, usize)) -> Option<Self> {
        let mut fields = ppm.splitn(5, u8::is_ascii_whitespace);
        if fields.next()? != b"P6" {
            return None;
        }
        let mut number = || str::from_utf8(fields.next()?).ok()?.parse::<usize>().ok();
        let (width, height) = (number()?, number()?);
        let depth = number()?;
        let size = fields.next()?.len();
        let fits = (1..=most.0).contains(&width)
            && (1..=most.1).contains(&height)
            && size == width * height * 3;
        (fits && depth == 255).then(|| Self {
            width,
            height,
            rgb: ppm.split_off(ppm.len() - size).into(),
        })
    }

    fn into_texture(self) -> gtk::gdk::MemoryTexture {
        gtk::gdk::MemoryTexture::new(
            self.width as i32,
            self.height as i32,
            gtk::gdk::MemoryFormat::R8g8b8,
            &gtk::glib::Bytes::from_owned(self.rgb),
            self.width * 3,
        )
    }
}

impl StripFrame {
    #[must_use]
    pub fn into_texture(self) -> gtk::gdk::MemoryTexture {
        self.pixels.into_texture()
    }
}

struct StripRequest {
    /// Files and the seconds asked of them.
    wanted: Vec<(String, f64)>,
    exact: bool,
}

/// Decodes the frames of a strip on a worker thread, one batch at
/// a time: a new batch replaces the frames of the last one still to come.
pub struct StripFrames {
    sender: async_channel::Sender<StripRequest>,
    cancelled: Arc<AtomicBool>,
}

impl StripFrames {
    /// Start the worker that decodes strip frames into `results`.
    ///
    /// # Panics
    ///
    /// The worker thread cannot be started.
    pub fn new(results: async_channel::Sender<StripFrame>) -> Self {
        let (sender, requests) = async_channel::bounded::<StripRequest>(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = cancelled.clone();
        std::thread::Builder::new()
            .name("strip-frames".into())
            .spawn(move || run_strip_worker(&requests, &results, &worker_cancelled))
            .expect("Failed to spawn strip thread");
        Self { sender, cancelled }
    }

    /// Decode the key frame of `file` before each of `times`, in order.
    pub fn request(&self, file: &str, times: Vec<f64>) {
        self.request_of_several(of_one(file, times), false);
    }

    /// As [`Self::request`], then each of `times` again at its own frame,
    /// which takes decoding every frame since the key frame.
    pub fn request_exact(&self, file: &str, times: Vec<f64>) {
        self.request_of_several(of_one(file, times), true);
    }

    /// As [`Self::request`], or as [`Self::request_exact`] where `exact`, of
    /// files named one by one with the time.
    pub fn request_of_several(&self, wanted: Vec<(String, f64)>, exact: bool) {
        let _ = self.sender.force_send(StripRequest { wanted, exact });
    }
}

fn of_one(file: &str, times: Vec<f64>) -> Vec<(String, f64)> {
    let times = times.into_iter();
    times.map(|time| (file.to_owned(), time)).collect()
}

impl Drop for StripFrames {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.sender.close();
    }
}

fn run_strip_worker(
    requests: &async_channel::Receiver<StripRequest>,
    results: &async_channel::Sender<StripFrame>,
    cancelled: &AtomicBool,
) {
    // About 4 MB of frames: a few windows of the strip to scroll back to.
    const MAX_CACHE: usize = 4 * 1024 * 1024 / (STRIP.0 * STRIP.1 * 3);
    let mut cache: HashMap<(String, u64, i64, bool), Pixels> = HashMap::new();
    let mut oldest_first: VecDeque<(String, u64, i64, bool)> = VecDeque::new();
    let mut pending = None;
    loop {
        let request = match pending.take() {
            Some(request) => request,
            None => match requests.recv_blocking() {
                Ok(request) => request,
                Err(_) => break,
            },
        };
        let passes: &[bool] = if request.exact {
            &[false, true]
        } else {
            &[false]
        };
        let wanted = passes
            .iter()
            .flat_map(|&exact| request.wanted.iter().map(move |wanted| (wanted, exact)));
        for (&(ref file, time), exact) in wanted {
            if cancelled.load(Ordering::Relaxed) {
                return;
            }
            if let Ok(newer) = requests.try_recv() {
                pending = Some(newer);
                break;
            }
            let path = big_media_engines::url::media_path(file);
            let modified = big_os_kit::file_io::modified_secs(&path).unwrap_or(0);
            let key = (
                file.clone(),
                modified,
                (time * 1000.0).round() as i64,
                exact,
            );
            let pixels = if let Some(pixels) = cache.get(&key) {
                pixels.clone()
            } else {
                let spec = frame_spec(file, time, STRIP, exact);
                let ppm = decode_frame(&spec, cancelled);
                let Some(pixels) = ppm.and_then(|ppm| Pixels::read(ppm, STRIP)) else {
                    continue;
                };
                if cache.len() >= MAX_CACHE
                    && let Some(oldest) = oldest_first.pop_front()
                {
                    cache.remove(&oldest);
                }
                cache.insert(key.clone(), pixels.clone());
                oldest_first.push_back(key);
                pixels
            };
            let frame = StripFrame {
                file: file.clone(),
                time,
                exact,
                pixels,
            };
            if results.force_send(frame).is_err() {
                return;
            }
        }
    }
}

/// One frame of `file` at `time` within the size given, for [`Pixels::read`].
fn frame_spec(
    file: &str,
    time: f64,
    (width, height): (usize, usize),
    exact: bool,
) -> BigSubprocessSpec {
    // The keyframe at or before `time`, decoded alone on one thread: quicker
    // than decoding up to the exact frame, which a preview does not need.
    let key_frame_only: &[&str] = if exact {
        &[]
    } else {
        &["-noaccurate_seek", "-skip_frame", "nokey", "-threads", "1"]
    };
    BigSubprocessSpec::builder()
        .program("ffmpeg")
        .args(key_frame_only)
        .args(["-ss", &format!("{time:.3}")])
        .args(input_protocols(file))
        .arg("-i")
        .arg(big_media_engines::url::media_path(file).as_os_str())
        .args([
            // That keyframe's timestamp lies before `-ss`; constant-rate
            // output would drop it and emit nothing.
            "-fps_mode",
            "passthrough",
            "-frames:v",
            "1",
            "-an",
            "-sn",
            "-vf",
            &format!(
                "scale={width}:{height}:force_original_aspect_ratio=decrease:reset_sar=1:flags=fast_bilinear"
            ),
        ])
        // Its depth would follow that of the video.
        .args(["-f", "image2pipe", "-c:v", "ppm", "-pix_fmt", "rgb24"])
        .arg("-")
        .stdout(BigSubprocessOutputMode::Capture)
        .stderr(BigSubprocessOutputMode::Null)
        .timeout(Duration::from_secs(5))
        .build()
}

fn decode_frame(spec: &BigSubprocessSpec, cancelled: &AtomicBool) -> Option<Vec<u8>> {
    // run() drains stdout while waiting, so a frame larger than the pipe
    // buffer cannot deadlock it.
    let output = spec.run_cancellable(cancelled).ok()?;

    if output.status.success() && !output.stdout.is_empty() {
        Some(output.stdout)
    } else {
        debug!(
            "ffmpeg gave no frame: status={:?} size={}",
            output.status,
            output.stdout.len()
        );
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receive(rx: &async_channel::Receiver<ThumbnailResult>) -> ThumbnailResult {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(result) = rx.try_recv() {
                return result;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "thumbnail worker produced no result"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn preview_input_keeps_its_protocols() {
        for (input, opened, protocols) in [
            (
                "/videos/concat:a|b.mp4",
                "/videos/concat:a|b.mp4",
                "file,pipe",
            ),
            (
                "file:///videos/B%E4.mp4",
                "/videos/B\u{fffd}.mp4",
                "file,pipe",
            ),
            (
                "https://h/live.m3u8",
                "https://h/live.m3u8",
                input_protocols("https://h")[1],
            ),
        ] {
            let argv = frame_spec(input, 1.0, PREVIEW, false)
                .try_resolved()
                .unwrap()
                .argv;
            let input_at = argv.iter().position(|arg| arg == opened).unwrap();
            assert_eq!(
                argv[input_at - 3..input_at],
                ["-protocol_whitelist", protocols, "-i"],
                "{argv:?}"
            );
        }
    }

    /// Each requested time comes back as a frame of the strip's size, in order.
    #[test]
    fn strip_frames_arrive_in_order() {
        let dir = tempfile::tempdir().expect("strip fixtures");
        let red = dir.path().join("red.ppm");
        // Deeper than the strip's own 8 bits, as an HDR video is.
        std::fs::write(&red, b"P6\n1 1\n65535\n\xff\xff\0\0\0\0").unwrap();
        let red = red.to_str().unwrap();
        let (tx, rx) = async_channel::bounded(4);
        let frames = StripFrames::new(tx);
        frames.request(red, vec![0.0, 0.0]);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut received = Vec::new();
        while received.len() < 2 {
            if let Ok(frame) = rx.try_recv() {
                received.push(frame);
            }
            assert!(std::time::Instant::now() < deadline, "no strip frames");
            std::thread::sleep(Duration::from_millis(10));
        }
        for frame in received {
            assert_eq!((frame.file.as_str(), frame.time), (red, 0.0));
            // A square one is as high as the strip, with nothing beside it.
            assert_eq!((frame.pixels.width, frame.pixels.height), (90, 90));
            let mut pixels = frame.pixels.rgb.as_chunks::<3>().0.iter();
            assert!(pixels.all(|pixel| pixel[0] > 200), "red pixels");
        }
    }

    /// Guards: regression: a time past a video's last keyframe has a frame.
    #[test]
    fn strip_frame_past_last_keyframe() {
        let dir = tempfile::tempdir().expect("strip fixtures");
        let clip = dir.path().join("red.mkv");
        let made = std::process::Command::new("ffmpeg")
            .args(["-loglevel", "error", "-f", "lavfi", "-i"])
            .arg("color=c=red:s=64x36:r=25:d=2")
            .args(["-c:v", "mpeg4", "-g", "1000"])
            .arg(&clip)
            .status()
            .expect("run ffmpeg");
        assert!(made.success(), "make a clip with one keyframe");
        let clip = clip.to_str().unwrap();
        let (tx, rx) = async_channel::bounded(4);
        let frames = StripFrames::new(tx);
        frames.request(clip, vec![1.5]);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let frame = loop {
            if let Ok(frame) = rx.try_recv() {
                break frame;
            }
            assert!(std::time::Instant::now() < deadline, "no strip frame");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(frame.pixels.rgb[0] > 200, "red pixels");
    }

    #[test]
    fn pixels_match_their_size() {
        let read = |ppm: &[u8]| Pixels::read(ppm.to_vec(), STRIP).map(|it| (it.width, it.rgb));
        // A pixel may have the value of a line's end.
        let two = read(b"P6\n2 1\n255\n\n\x02\x03\x04 \n");
        assert_eq!(two, Some((2, Arc::from(*b"\n\x02\x03\x04 \n"))));
        for refused in [
            &b""[..],
            b"P6\n1 1\n255\n",
            b"P6\n1 1\n255\n\x01\x02",
            b"P6\n1 1\n255\n\x01\x02\x03\x04",
            b"P6\n1 1\n65535\n\x01\x02\x03",
            b"P6\n0 1\n255\n",
            b"P6\n-1 1\n255\n\x01\x02\x03",
            b"P6\n161 1\n255\n",
            b"P6\n18446744073709551615 18446744073709551615\n255\n",
            b"P5\n1 1\n255\n\x01\x02\x03",
        ] {
            assert_eq!(read(refused), None, "{refused:?}");
        }
    }

    /// Red for a second, then blue for one, with a key frame at the start only.
    fn red_then_blue(dir: &std::path::Path) -> String {
        let clip = dir.join("red-then-blue.mkv");
        let made = std::process::Command::new("ffmpeg")
            .args(["-loglevel", "error", "-f", "lavfi", "-i"])
            .arg("color=c=red:s=64x36:r=25:d=1[a];color=c=blue:s=64x36:r=25:d=1[b];[a][b]concat")
            .args(["-c:v", "mpeg4", "-g", "1000", "-sc_threshold", "1000000000"])
            .arg(&clip)
            .status()
            .expect("run ffmpeg");
        assert!(made.success(), "make a clip with one keyframe");
        clip.to_str().unwrap().to_owned()
    }

    #[test]
    fn exact_preview_follows_its_key_frame() {
        let dir = tempfile::tempdir().expect("preview fixtures");
        let clip = red_then_blue(dir.path());
        let (tx, rx) = async_channel::bounded(4);
        let generator = ThumbnailGenerator::new(tx);
        let is_blue = || {
            let pixels = receive(&rx).pixels;
            assert_eq!((pixels.width, pixels.height), (240, 135), "no bars");
            pixels.rgb[2] > 200
        };
        generator.request(&clip, 1.5, true);
        assert_eq!([is_blue(), is_blue()], [false, true]);
        generator.request(&clip, 1.7, false);
        assert!(!is_blue(), "a key frame is enough");
        std::thread::sleep(Duration::from_millis(300));
        assert!(rx.is_empty(), "nothing follows it");
    }

    /// The key frame comes at once, the frame asked for after it.
    #[test]
    fn exact_strip_frame_follows_its_key_frame() {
        let dir = tempfile::tempdir().expect("strip fixtures");
        let clip = red_then_blue(dir.path());
        let (tx, rx) = async_channel::bounded(4);
        let frames = StripFrames::new(tx);
        frames.request_exact(&clip, vec![1.5]);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut seen = Vec::new();
        while seen.len() < 2 {
            if let Ok(frame) = rx.try_recv() {
                let is_blue = frame.pixels.rgb[2] > 200;
                seen.push((frame.time, frame.exact, is_blue));
            }
            assert!(std::time::Instant::now() < deadline, "no strip frame");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(seen, [(1.5, false, false), (1.5, true, true)]);
    }

    #[test]
    fn media_change_discards_stale_thumbnail() {
        let dir = tempfile::tempdir().expect("thumbnail fixtures");
        let red = dir.path().join("red.ppm");
        let blue = dir.path().join("blue.ppm");
        std::fs::write(&red, b"P6\n1 1\n255\n\xff\x00\x00").unwrap();
        std::fs::write(&blue, b"P6\n1 1\n255\n\x00\x00\xff").unwrap();
        let (tx, rx) = async_channel::bounded(4);
        let generator = ThumbnailGenerator::new(tx);
        generator.request(red.to_str().unwrap(), 0.0, false);
        let first = receive(&rx);
        generator.request(blue.to_str().unwrap(), 0.0, false);
        assert!(
            !generator.is_current(&first),
            "reject a result from the previous file"
        );
        let second = receive(&rx);
        assert!(
            first.pixels.rgb[0] > 200,
            "red media must produce red pixels"
        );
        assert!(
            second.pixels.rgb[2] > 200,
            "changing to blue media at the same timestamp must produce blue pixels"
        );
        assert!(generator.is_current(&second));
        generator.invalidate();
        assert!(
            !generator.is_current(&second),
            "reject results after reopening media"
        );
        std::fs::write(&blue, b"P6\n1 1\n255\n\xff\x00\x00").unwrap();
        generator.request(blue.to_str().unwrap(), 0.0, false);
        let edited = receive(&rx);
        assert!(
            edited.pixels.rgb[0] > 200,
            "reopening an edited path must invalidate cached pixels"
        );
    }
}
